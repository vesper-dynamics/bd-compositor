//! Private opt-in shell control channel. The bearer is passed only to the
//! explicitly configured shell child. No control global is offered to ordinary
//! Wayland clients. This is cooperative same-user isolation, not an OS sandbox.
use crate::server::Server;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_REQUEST: usize = 4096;
const MAX_CONNECTIONS: usize = 16;
const MAX_WINDOWS: usize = 128;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u8,
    token: String,
    action: Action,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Snapshot,
    PollMedia,
    PollShell,
    SetTiling { workspace: usize, enabled: bool },
    MoveWindow { id: String, workspace: usize },
    Activate { id: String },
    LaunchFocus { pid: u32, workspace: usize },
    Minimize { id: String },
    Close { id: String },
    ShowDesktop,
    Logout,
    CancelLogout,
    Lock,
    Workspace { index: usize },
}
#[derive(Serialize)]
pub(crate) struct WindowState {
    pub(crate) id: String,
    pub(crate) workspace: usize,
    pub(crate) minimized: bool,
    pub(crate) active: bool,
    pub(crate) tiled: bool,
    pub(crate) placement: &'static str,
    pub(crate) geometry: Option<Geometry>,
    committed_geometry: Option<Geometry>,
}
#[derive(Serialize)]
pub(crate) struct Geometry {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}
impl From<smithay::utils::Rectangle<i32, smithay::utils::Logical>> for Geometry {
    fn from(r: smithay::utils::Rectangle<i32, smithay::utils::Logical>) -> Self {
        Self {
            x: r.loc.x,
            y: r.loc.y,
            width: r.size.w,
            height: r.size.h,
        }
    }
}
#[derive(Serialize)]
pub(crate) struct OutputInfo {
    name: String,
    width: i32,
    height: i32,
    primary: bool,
}
#[derive(Serialize)]
pub(crate) struct Response {
    ok: bool,
    native_session: bool,
    logout_pending: bool,
    lock_available: bool,
    lock_starting: bool,
    lock_notice: Option<&'static str>,
    pub(crate) workspace: usize,
    pub(crate) windows: Vec<WindowState>,
    pub(crate) tiling: [bool; 4],
    toggle_overview: bool,
    toggle_launcher: bool,
    exclusive_layer_focused: bool,
    show_desktop_active: bool,
    pub(crate) fullscreen_active: bool,
    pointer_on_panel: bool,
    pointer_on_task_menu: bool,
    output_width: i32,
    output_height: i32,
    pub(crate) outputs: Vec<OutputInfo>,
    work_height: i32,
    pub(crate) work_area: Option<Geometry>,
    mapped_layers: usize,
    mapped_panels: usize,
    pub(crate) panel_rects: Vec<Geometry>,
    error: Option<&'static str>,
    media_keys: Vec<crate::media_keys::MediaKey>,
}
impl Response {
    fn error(message: &'static str) -> Self {
        Self {
            ok: false,
            native_session: false,
            logout_pending: false,
            lock_available: false,
            lock_starting: false,
            lock_notice: None,
            workspace: 0,
            windows: vec![],
            tiling: [false; 4],
            toggle_overview: false,
            toggle_launcher: false,
            exclusive_layer_focused: false,
            show_desktop_active: false,
            fullscreen_active: false,
            pointer_on_panel: false,
            pointer_on_task_menu: false,
            output_width: 0,
            output_height: 0,
            outputs: vec![],
            work_height: 0,
            work_area: None,
            mapped_layers: 0,
            mapped_panels: 0,
            panel_rects: vec![],
            error: Some(message),
            media_keys: vec![],
        }
    }
}
fn request(server: &mut Server, expected: &str, data: &[u8]) -> Response {
    let Ok(request) = serde_json::from_slice::<Request>(data) else {
        return Response::error("invalid request");
    };
    if request.version != 1 || request.token != expected {
        return Response::error("unauthorized");
    }
    if server.lock.active() {
        return Response::error("Session locked");
    }
    if !matches!(
        request.action,
        Action::Snapshot | Action::PollMedia | Action::PollShell
    ) && (server
        .seat
        .get_keyboard()
        .is_some_and(|keyboard| keyboard.is_grabbed())
        || server.drag.is_some()
        || server.data_drag.is_some())
    {
        return Response::error("finish current popup first");
    }
    use smithay::utils::IsAlive;
    let minimize = matches!(&request.action, Action::Minimize { .. });
    let polling = matches!(request.action, Action::PollMedia | Action::PollShell);
    let toggle_overview = polling && std::mem::take(&mut server.overview_requested);
    let toggle_launcher = polling && std::mem::take(&mut server.launcher_requested);
    let media_keys = if polling {
        server.media_keys.drain()
    } else {
        vec![]
    };
    match request.action {
        Action::Snapshot | Action::PollMedia | Action::PollShell => {}
        Action::SetTiling { workspace, enabled } if workspace < 4 => {
            server.set_tiling(workspace, enabled)
        }
        Action::SetTiling { .. } => return Response::error("unknown workspace"),
        Action::MoveWindow { id, workspace } => {
            if workspace >= 4 {
                return Response::error("unknown workspace");
            }
            let Some(window) = server
                .windows
                .iter()
                .find(|entry| {
                    entry.window.alive()
                        && entry.handle.as_ref().is_some_and(|h| h.identifier() == id)
                })
                .map(|entry| entry.window.clone())
            else {
                return Response::error("unknown window");
            };
            server.move_window_to_workspace(&window, workspace);
        }
        Action::Workspace { index } if index < 4 => server.switch_workspace(index),
        Action::Workspace { .. } => return Response::error("unknown workspace"),
        Action::Lock => {
            if !server.native_session() || !server.locker_available || server.logout_pending {
                return Response::error("secure lock unavailable");
            }
            if !server.lock_requested && !server.lock_starting {
                server.lock_notice = None;
                server.lock_requested = true;
            }
        }
        Action::Logout => {
            if !server.request_logout() {
                return Response::error("logout unavailable");
            }
        }
        Action::CancelLogout => {
            if !server.native_session() {
                return Response::error("logout unavailable");
            }
            server.logout_pending = false;
        }
        Action::ShowDesktop => {
            server.launch_focus = None;
            server.toggle_show_desktop();
        }
        Action::LaunchFocus { pid, workspace } => {
            if !server.grant_launch_focus(pid, workspace) {
                return Response::error("launch focus expired or unavailable");
            }
        }
        Action::Close { id } => {
            let Some(window) = server
                .windows
                .iter()
                .find(|entry| {
                    entry.window.alive()
                        && entry
                            .handle
                            .as_ref()
                            .is_some_and(|handle| handle.identifier() == id)
                })
                .map(|entry| entry.window.clone())
            else {
                return Response::error("unknown window");
            };
            server.close_window(&window);
        }
        Action::Activate { id } | Action::Minimize { id } => {
            server.launch_focus = None;
            let Some((window, workspace)) = server
                .windows
                .iter()
                .find(|entry| {
                    entry
                        .handle
                        .as_ref()
                        .is_some_and(|handle| handle.identifier() == id)
                })
                .map(|entry| (entry.window.clone(), entry.workspace))
            else {
                return Response::error("unknown window");
            };
            if minimize {
                server.minimize(&window);
            } else {
                server.switch_workspace(workspace);
                server.focus_window(&window);
            }
        }
    }
    Response {
        toggle_overview,
        toggle_launcher,
        media_keys,
        ..snapshot(server)
    }
}
/// Everything about the desktop now, without taking or changing anything.
pub(crate) fn snapshot(server: &Server) -> Response {
    let focused = server.focused_window().or_else(|| {
        server.workspace_focus[server.workspace]
            .clone()
            .filter(|window| server.space.element_location(window).is_some())
    });
    let windows = server
        .windows
        .iter()
        .filter_map(|entry| {
            let handle = entry.handle.as_ref()?;
            let tiled = entry.tile.is_some()
                && server.workspace_layout[entry.workspace].enabled()
                && !entry.minimized
                && entry.placement != crate::window_state::Placement::Fullscreen;
            let rect = if tiled {
                entry.tile
            } else {
                server
                    .space
                    .element_geometry(&entry.window)
                    .map(|r| crate::x11_frame::outer(r, server.frame_height(&entry.window)))
                    .or(Some(crate::x11_frame::outer(
                        entry.floating,
                        server.frame_height(&entry.window),
                    )))
            };
            Some(WindowState {
                id: handle.identifier(),
                workspace: entry.workspace,
                minimized: entry.minimized,
                tiled,
                placement: match entry.placement {
                    crate::window_state::Placement::Floating => "floating",
                    crate::window_state::Placement::Maximized => "maximized",
                    crate::window_state::Placement::Fullscreen => "fullscreen",
                    crate::window_state::Placement::Left => "left",
                    crate::window_state::Placement::Right => "right",
                    crate::window_state::Placement::TopLeft => "top-left",
                    crate::window_state::Placement::TopRight => "top-right",
                    crate::window_state::Placement::BottomLeft => "bottom-left",
                    crate::window_state::Placement::BottomRight => "bottom-right",
                },
                committed_geometry: server
                    .space
                    .element_geometry(&entry.window)
                    .map(|r| crate::x11_frame::outer(r, server.frame_height(&entry.window)))
                    .filter(|r| r.size.w > 0 && r.size.h > 0)
                    .map(Into::into),
                geometry: rect
                    .filter(|r| r.size.w > 0 && r.size.h > 0)
                    .map(Into::into),
                active: focused.as_ref() == Some(&entry.window)
                    && !entry.minimized
                    && entry.workspace == server.workspace,
            })
        })
        .take(MAX_WINDOWS)
        .collect();
    let map = smithay::desktop::layer_map_for_output(&server.output);
    let (output_width, output_height) = server
        .logical_output_geometry()
        .map_or((0, 0), |rect| (rect.size.w, rect.size.h));
    let work_area = map.non_exclusive_zone();
    let mut mapped_layers = 0;
    let mut mapped_panels = 0;
    let mut panel_rects = Vec::new();
    for layer in map.layers() {
        if smithay::backend::renderer::utils::with_renderer_surface_state(
            layer.wl_surface(),
            |state| state.buffer().is_some(),
        )
        .unwrap_or(false)
        {
            mapped_layers += 1;
            // A cooperating shell's layer namespace is a presentation hint,
            // not a permission or authentication credential.
            if crate::fullscreen::shell_dock(layer.namespace()) {
                mapped_panels += 1;
                if panel_rects.len() < 16
                    && let Some(rect) = map.layer_geometry(layer)
                {
                    panel_rects.push(rect.into());
                }
            }
        }
    }
    let outputs = if output_width > 0 && output_height > 0 {
        vec![OutputInfo {
            name: server.output.name(),
            width: output_width,
            height: output_height,
            primary: true,
        }]
    } else {
        vec![]
    };
    let pointer_on_panel = server.seat.get_pointer().is_some_and(|pointer| {
        let loc = pointer.current_location();
        panel_rects.iter().any(|r: &Geometry| {
            let pad = if r.height <= 6 { 4.0 } else { 0.0 };
            loc.x >= f64::from(r.x)
                && loc.x < f64::from(r.x + r.width)
                && loc.y >= f64::from(r.y) - pad
                && loc.y <= f64::from(r.y + r.height) + pad
        })
    });
    // Private cooperating-shell hover reconciliation: a GPUI layer may
    // not receive a final hover-leave event when the pointer crosses to
    // another surface. Use the actual mapped menu bounds, never capture.
    let pointer_on_task_menu = server.seat.get_pointer().is_some_and(|pointer| {
        let location = pointer.current_location();
        map.layers().any(|layer| {
            layer.namespace() == "org.babydragon.task-menu"
                && smithay::backend::renderer::utils::with_renderer_surface_state(
                    layer.wl_surface(),
                    |state| state.buffer().is_some(),
                )
                .unwrap_or(false)
                && map
                    .layer_geometry(layer)
                    .is_some_and(|rect| rect.to_f64().contains(location))
        })
    });
    Response {
        ok: true,
        native_session: server.native_session(),
        logout_pending: server.logout_pending && !server.logout_ready(),
        lock_available: server.native_session() && server.locker_available,
        lock_starting: server.lock_requested || server.lock_starting,
        lock_notice: server.lock_notice,
        workspace: server.workspace,
        windows,
        tiling: server.workspace_layout.map(|p| p.enabled()),
        toggle_overview: false,
        toggle_launcher: false,
        exclusive_layer_focused: server.exclusive_layer_is_focused(),
        show_desktop_active: server.show_desktop_active(),
        fullscreen_active: server.fullscreen_window().is_some(),
        pointer_on_panel,
        pointer_on_task_menu,
        output_width,
        output_height,
        outputs,
        work_height: work_area.size.h,
        work_area: Some(work_area.into()),
        mapped_layers,
        mapped_panels,
        panel_rects,
        error: None,
        media_keys: vec![],
    }
}
struct Pending {
    stream: UnixStream,
    input: Vec<u8>,
    output: Vec<u8>,
    sent: usize,
    started: Instant,
}
impl Pending {
    fn pump(&mut self, server: &mut Server, token: &str) -> bool {
        if self.started.elapsed() > Duration::from_secs(2) {
            return false;
        }
        if self.output.is_empty() {
            let mut buf = [0u8; 1024];
            match self.stream.read(&mut buf) {
                Ok(0) => return false,
                Ok(n) => self.input.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return true,
                Err(_) => return false,
            }
            if self.input.len() > MAX_REQUEST {
                return false;
            }
            if let Some(end) = self.input.iter().position(|byte| *byte == b'\n') {
                let response = request(server, token, &self.input[..end]);
                let Ok(bytes) = serde_json::to_vec(&response) else {
                    return false;
                };
                self.output = bytes;
                self.output.push(b'\n');
            } else {
                return true;
            }
        }
        match self.stream.write(&self.output[self.sent..]) {
            Ok(0) => false,
            Ok(n) => {
                self.sent += n;
                self.sent < self.output.len()
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => true,
            Err(_) => false,
        }
    }
}

pub(crate) struct Control {
    listener: UnixListener,
    path: PathBuf,
    token: String,
    pending: Vec<Pending>,
}
impl Control {
    pub(crate) fn new() -> io::Result<Self> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing runtime directory"))?;
        let mut random = [0u8; 32];
        fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
        let hex = |bytes: &[u8]| {
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        let path = PathBuf::from(runtime).join(format!("bd-control-{}", hex(&random[..8])));
        let token = hex(&random[8..]);
        let listener = UnixListener::bind(&path)?;
        if let Err(error) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .and_then(|_| listener.set_nonblocking(true))
        {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        Ok(Self {
            listener,
            path,
            token,
            pending: vec![],
        })
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn token(&self) -> &str {
        &self.token
    }
    pub(crate) fn pump(&mut self, server: &mut Server) {
        for _ in 0..MAX_CONNECTIONS {
            match self.listener.accept() {
                Ok((stream, _)) if self.pending.len() < MAX_CONNECTIONS => {
                    if stream.set_nonblocking(true).is_ok() {
                        self.pending.push(Pending {
                            stream,
                            input: vec![],
                            output: vec![],
                            sent: 0,
                            started: Instant::now(),
                        });
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        self.pending
            .retain_mut(|pending| pending.pump(server, &self.token));
    }
}
impl Drop for Control {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[test]
fn control_requires_token_and_explicit_effect() {
    let (_, mut server) = Server::new(1280, 800).unwrap();
    assert!(
        !request(
            &mut server,
            "secret",
            br#"{"version":1,"token":"bad","action":{"kind":"workspace","index":2}}"#
        )
        .ok
    );
    assert_eq!(server.workspace, 0);
    assert!(
        request(
            &mut server,
            "secret",
            br#"{"version":1,"token":"secret","action":{"kind":"snapshot"}}"#
        )
        .ok
    );
    assert_eq!(server.workspace, 0);
    assert!(
        request(
            &mut server,
            "secret",
            br#"{"version":1,"token":"secret","action":{"kind":"workspace","index":2}}"#
        )
        .ok
    );
    assert_eq!(server.workspace, 2);
    assert!(
        !request(
            &mut server,
            "secret",
            br#"{"version":1,"token":"secret","action":{"kind":"workspace","index":99}}"#
        )
        .ok
    );
    assert_eq!(server.workspace, 2);
}

#[cfg(test)]
pub(crate) fn verify_mapped_window_control(server: &mut Server, window: &smithay::desktop::Window) {
    let id = server
        .windows
        .iter()
        .find(|entry| &entry.window == window)
        .unwrap()
        .handle
        .as_ref()
        .unwrap()
        .identifier();
    let before = server.space.element_geometry(window).unwrap();
    let action = |kind: &str, token: &str| {
        serde_json::to_vec(
            &serde_json::json!({"version":1,"token":token,"action":{"kind":kind,"id":id}}),
        )
        .unwrap()
    };
    assert!(!request(server, "fixture", &action("minimize", "incorrect")).ok);
    assert_eq!(server.space.element_geometry(window), Some(before));
    assert!(request(server, "fixture", &action("minimize", "fixture")).ok);
    assert!(server.space.element_geometry(window).is_none());
    assert!(request(server, "fixture", &action("activate", "fixture")).ok);
    assert_eq!(server.space.element_geometry(window), Some(before));
    assert_eq!(server.focused_window().as_ref(), Some(window));
    // Show Desktop minimizes the active window and restores it on a second toggle.
    let show = serde_json::to_vec(
        &serde_json::json!({"version":1,"token":"fixture","action":{"kind":"show_desktop"}}),
    )
    .unwrap();
    let hidden = request(server, "fixture", &show);
    assert!(hidden.ok && hidden.show_desktop_active);
    assert!(server.space.element_geometry(window).is_none());
    let restored = request(server, "fixture", &show);
    assert!(restored.ok && !restored.show_desktop_active);
    assert_eq!(server.space.element_geometry(window), Some(before));
    // Close rejects unknown IDs and accepts the mapped window ID.
    let bad_close = serde_json::to_vec(
        &serde_json::json!({"version":1,"token":"fixture","action":{"kind":"close","id":"missing"}}),
    )
    .unwrap();
    assert!(!request(server, "fixture", &bad_close).ok);
    assert!(request(server, "fixture", &action("close", "fixture")).ok);
}

#[test]
fn media_delivered_only_to_authorized_poll_once() {
    let (_, mut server) = Server::new(640, 480).unwrap();
    server.media_keys.push(crate::media_keys::MediaKey::Next);
    assert!(
        !request(
            &mut server,
            "secret",
            br#"{"version":1,"token":"bad","action":{"kind":"poll_media"}}"#
        )
        .ok
    );
    let snapshot = request(
        &mut server,
        "secret",
        br#"{"version":1,"token":"secret","action":{"kind":"snapshot"}}"#,
    );
    assert!(snapshot.ok && snapshot.media_keys.is_empty());
    let poll = request(
        &mut server,
        "secret",
        br#"{"version":1,"token":"secret","action":{"kind":"poll_media"}}"#,
    );
    assert_eq!(poll.media_keys, vec![crate::media_keys::MediaKey::Next]);
    assert!(
        request(
            &mut server,
            "secret",
            br#"{"version":1,"token":"secret","action":{"kind":"poll_media"}}"#
        )
        .media_keys
        .is_empty()
    );
}

#[test]
fn workspace_tiling_and_overview_poll_are_authorized_and_one_shot() {
    let (_, mut server) = Server::new(800, 600).unwrap();
    let action = |token: &str, action: serde_json::Value| {
        serde_json::to_vec(&serde_json::json!({"version":1,"token":token,"action":action})).unwrap()
    };
    let mut call = |token: &str, action_json: serde_json::Value| {
        request(&mut server, "fixture", &action(token, action_json))
    };
    let before = call("fixture", serde_json::json!({"kind":"snapshot"}));
    assert_eq!(before.tiling, [false; 4]);
    assert_eq!((before.output_width, before.output_height), (800, 600));
    assert!(
        !call(
            "wrong",
            serde_json::json!({"kind":"set_tiling","workspace":1,"enabled":true})
        )
        .ok
    );
    assert_eq!(
        call(
            "fixture",
            serde_json::json!({"kind":"set_tiling","workspace":1,"enabled":true})
        )
        .tiling,
        [false, true, false, false]
    );
    assert!(
        !call(
            "fixture",
            serde_json::json!({"kind":"set_tiling","workspace":4,"enabled":true})
        )
        .ok
    );
    assert!(
        !call(
            "fixture",
            serde_json::json!({"kind":"move_window","workspace":1,"id":"stale"})
        )
        .ok
    );
    server.launcher_requested = true;
    assert!(
        !request(
            &mut server,
            "fixture",
            &action("fixture", serde_json::json!({"kind":"snapshot"}))
        )
        .toggle_launcher
    );
    assert!(
        !request(
            &mut server,
            "fixture",
            &action("wrong", serde_json::json!({"kind":"poll_shell"}))
        )
        .ok
    );
    assert!(
        request(
            &mut server,
            "fixture",
            &action("fixture", serde_json::json!({"kind":"poll_shell"}))
        )
        .toggle_launcher
    );
    assert!(
        !request(
            &mut server,
            "fixture",
            &action("fixture", serde_json::json!({"kind":"poll_media"}))
        )
        .toggle_launcher
    );
    server.overview_requested = true;
    assert!(
        !request(
            &mut server,
            "fixture",
            &action("fixture", serde_json::json!({"kind":"snapshot"}))
        )
        .toggle_overview
    );
    assert!(
        !request(
            &mut server,
            "fixture",
            &action("wrong", serde_json::json!({"kind":"poll_shell"}))
        )
        .ok
    );
    assert!(
        request(
            &mut server,
            "fixture",
            &action("fixture", serde_json::json!({"kind":"poll_shell"}))
        )
        .toggle_overview
    );
    assert!(
        !request(
            &mut server,
            "fixture",
            &action("fixture", serde_json::json!({"kind":"poll_media"}))
        )
        .toggle_overview
    );
}

#[test]
fn session_logout_requires_native_and_can_be_cancelled() {
    let (_display, mut server) = Server::new(640, 480).unwrap();
    let req =
        |kind: &str| format!(r#"{{"version":1,"token":"fixture","action":{{"kind":"{kind}"}}}}"#);
    assert!(!request(&mut server, "fixture", req("logout").as_bytes()).ok);
    assert!(!server.logout_ready());
    #[cfg(feature = "drm")]
    {
        // Synthetic server flag only: no DRM, logind, actual session or exit.
        server.native = true;
        let result = request(&mut server, "fixture", req("logout").as_bytes());
        assert!(result.ok && result.native_session);
        assert!(server.logout_ready());
        assert!(request(&mut server, "fixture", req("cancel_logout").as_bytes()).ok);
        assert!(!server.logout_ready());
    }
}
