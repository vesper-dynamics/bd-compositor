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
    Activate { id: String },
    Minimize { id: String },
    Workspace { index: usize },
}
#[derive(Serialize)]
struct WindowState {
    id: String,
    workspace: usize,
    minimized: bool,
    active: bool,
}
#[derive(Serialize)]
struct Response {
    ok: bool,
    workspace: usize,
    windows: Vec<WindowState>,
    output_height: i32,
    work_height: i32,
    mapped_layers: usize,
    error: Option<&'static str>,
    media_keys: Vec<crate::media_keys::MediaKey>,
}
impl Response {
    fn error(message: &'static str) -> Self {
        Self {
            ok: false,
            workspace: 0,
            windows: vec![],
            output_height: 0,
            work_height: 0,
            mapped_layers: 0,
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
    if !matches!(request.action, Action::Snapshot | Action::PollMedia)
        && (server
            .seat
            .get_keyboard()
            .is_some_and(|keyboard| keyboard.is_grabbed())
            || server.drag.is_some())
    {
        return Response::error("finish current popup first");
    }
    let minimize = matches!(&request.action, Action::Minimize { .. });
    let media_keys = if matches!(request.action, Action::PollMedia) {
        server.media_keys.drain()
    } else {
        vec![]
    };
    match request.action {
        Action::Snapshot | Action::PollMedia => {}
        Action::Workspace { index } if index < 4 => server.switch_workspace(index),
        Action::Workspace { .. } => return Response::error("unknown workspace"),
        Action::Activate { id } | Action::Minimize { id } => {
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
            Some(WindowState {
                id: handle.identifier(),
                workspace: entry.workspace,
                minimized: entry.minimized,
                active: focused.as_ref() == Some(&entry.window)
                    && !entry.minimized
                    && entry.workspace == server.workspace,
            })
        })
        .take(MAX_WINDOWS)
        .collect();
    let map = smithay::desktop::layer_map_for_output(&server.output);
    let output_height = server
        .space
        .output_geometry(&server.output)
        .map_or(0, |rect| rect.size.h);
    let work_height = map.non_exclusive_zone().size.h;
    let mapped_layers = map
        .layers()
        .filter(|layer| {
            smithay::backend::renderer::utils::with_renderer_surface_state(
                layer.wl_surface(),
                |state| state.buffer().is_some(),
            )
            .unwrap_or(false)
        })
        .count();
    Response {
        ok: true,
        workspace: server.workspace,
        windows,
        output_height,
        work_height,
        mapped_layers,
        error: None,
        media_keys,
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
