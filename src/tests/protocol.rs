//! A real Wayland client roundtrip over a private Unix socket pair.
//! No compositor, GPU, display server or user application is opened.
use crate::server::Server;
use std::{
    collections::BTreeMap,
    os::{fd::AsFd, unix::net::UnixStream},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    protocol::{wl_buffer, wl_compositor, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface},
};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1 as foreign_handle, ext_foreign_toplevel_list_v1 as foreign_list,
};
use wayland_protocols::xdg::shell::client::{
    xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base,
};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

#[derive(Default)]
struct Client {
    globals: BTreeMap<String, (u32, u32)>,
    xdg_configured: bool,
    popup_done: bool,
    foreign_title: Option<String>,
    foreign_app_id: Option<String>,
    foreign_closed: bool,
    foreign_opened: usize,
    foreign_closed_count: usize,
    top_configured: Option<(i32, i32, Vec<u32>)>,
    layer_configured: Option<(u32, u32)>,
}
impl Dispatch<wl_registry::WlRegistry, ()> for Client {
    fn event(
        state: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            state.globals.insert(interface, (name, version));
        }
    }
}
delegate_noop!(Client:ignore wl_compositor::WlCompositor);
delegate_noop!(Client:ignore wl_surface::WlSurface);
delegate_noop!(Client:ignore wl_shm::WlShm);
delegate_noop!(Client:ignore wl_shm_pool::WlShmPool);
delegate_noop!(Client:ignore wl_buffer::WlBuffer);
impl Dispatch<foreign_list::ExtForeignToplevelListV1, ()> for Client {
    fn event(
        state: &mut Self,
        _: &foreign_list::ExtForeignToplevelListV1,
        event: foreign_list::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, foreign_list::Event::Toplevel { .. }) {
            state.foreign_opened += 1;
        }
    }
    wayland_client::event_created_child!(Client, foreign_list::ExtForeignToplevelListV1, [0 => (foreign_handle::ExtForeignToplevelHandleV1, ())]);
}
impl Dispatch<foreign_handle::ExtForeignToplevelHandleV1, ()> for Client {
    fn event(
        state: &mut Self,
        handle: &foreign_handle::ExtForeignToplevelHandleV1,
        event: foreign_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            foreign_handle::Event::Title { title } => state.foreign_title = Some(title),
            foreign_handle::Event::AppId { app_id } => state.foreign_app_id = Some(app_id),
            foreign_handle::Event::Closed => {
                state.foreign_closed = true;
                state.foreign_closed_count += 1;
                handle.destroy();
            }
            _ => {}
        }
    }
}
delegate_noop!(Client:ignore wl_seat::WlSeat);
delegate_noop!(Client:ignore xdg_positioner::XdgPositioner);
impl Dispatch<xdg_popup::XdgPopup, ()> for Client {
    fn event(
        state: &mut Self,
        _: &xdg_popup::XdgPopup,
        event: xdg_popup::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_popup::Event::PopupDone = event {
            state.popup_done = true;
        }
    }
}
impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Client {
    fn event(
        state: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Configure {
            width,
            height,
            states,
        } = event
        {
            state.top_configured = Some((
                width,
                height,
                states
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| u32::from_ne_bytes(*b))
                    .collect(),
            ));
        }
    }
}
delegate_noop!(Client:ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Client {
    fn event(
        _: &mut Self,
        base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, ()> for Client {
    fn event(
        state: &mut Self,
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            state.xdg_configured = true;
        }
    }
}
impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for Client {
    fn event(
        state: &mut Self,
        surface: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_layer_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            surface.ack_configure(serial);
            state.layer_configured = Some((width, height));
        }
    }
}

#[test]
fn announces_globals_and_configures_toplevel_and_panel() {
    let (mut display, mut server) = Server::new(1280, 800).unwrap();
    let (a, b) = UnixStream::pair().unwrap();
    server.insert_client(a).unwrap();
    let (exercise_tx, exercise_rx) = std::sync::mpsc::channel();
    let (result_tx, result_rx) = std::sync::mpsc::channel();
    let (fullscreen_tx, fullscreen_rx) = std::sync::mpsc::channel();
    let (revealed_tx, revealed_rx) = std::sync::mpsc::channel();
    let child = std::thread::spawn(move || {
        let connection = Connection::from_socket(b).unwrap();
        let mut queue = connection.new_event_queue::<Client>();
        let qh = queue.handle();
        let registry = connection.display().get_registry(&qh, ());
        let mut state = Client::default();
        queue.roundtrip(&mut state).unwrap();
        assert!(!state.globals.contains_key("zwlr_screencopy_manager_v1"));
        assert!(!state.globals.contains_key("zwp_pointer_constraints_v1"));
        assert!(
            !state
                .globals
                .contains_key("zwp_relative_pointer_manager_v1")
        );
        assert!(state.globals.contains_key("xdg_activation_v1"));
        assert!(!state.globals.contains_key("ext_session_lock_manager_v1"));
        for global in [
            "wl_compositor",
            "wl_shm",
            "wl_seat",
            "wl_output",
            "xdg_wm_base",
            "zwlr_layer_shell_v1",
            "ext_foreign_toplevel_list_v1",
        ] {
            assert!(state.globals.contains_key(global), "missing {global}");
        }
        let (name, version) = state.globals["wl_compositor"];
        let compositor: wl_compositor::WlCompositor = registry.bind(name, version.min(4), &qh, ());
        let (name, version) = state.globals["xdg_wm_base"];
        let shell: xdg_wm_base::XdgWmBase = registry.bind(name, version.min(3), &qh, ());
        let (name, version) = state.globals["ext_foreign_toplevel_list_v1"];
        let _list: foreign_list::ExtForeignToplevelListV1 =
            registry.bind(name, version.min(1), &qh, ());
        let (name, version) = state.globals["wl_shm"];
        let shm: wl_shm::WlShm = registry.bind(name, version.min(1), &qh, ());
        let base = compositor.create_surface(&qh, ());
        let xdg = shell.get_xdg_surface(&base, &qh, ());
        let top = xdg.get_toplevel(&qh, ());
        top.set_title("Synthetic window".into());
        top.set_app_id("org.babydragon.fixture".into());
        base.commit();
        queue.roundtrip(&mut state).unwrap();
        assert!(state.xdg_configured);
        assert!(
            state.foreign_title.is_none(),
            "unmapped windows must not be listed"
        );
        let path = std::env::temp_dir().join(format!(
            "bd-fixture-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        file.set_len(400 * 300 * 4).unwrap();
        let pool = shm.create_pool(file.as_fd(), 400 * 300 * 4, &qh, ());
        let buffer = pool.create_buffer(0, 400, 300, 400 * 4, wl_shm::Format::Argb8888, &qh, ());
        base.attach(Some(&buffer), 0, 0);
        base.commit();
        queue.roundtrip(&mut state).unwrap();
        assert_eq!(state.foreign_title.as_deref(), Some("Synthetic window"));
        assert_eq!(
            state.foreign_app_id.as_deref(),
            Some("org.babydragon.fixture")
        );
        exercise_tx.send(()).unwrap();
        let authorized_serial = result_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        top.set_title("Renamed fixture".into());
        queue.roundtrip(&mut state).unwrap();
        assert_eq!(state.foreign_title.as_deref(), Some("Renamed fixture"));
        let (name, version) = state.globals["zwlr_layer_shell_v1"];
        let layers: zwlr_layer_shell_v1::ZwlrLayerShellV1 =
            registry.bind(name, version.min(4), &qh, ());
        let panel = compositor.create_surface(&qh, ());
        let layer = layers.get_layer_surface(
            &panel,
            None,
            zwlr_layer_shell_v1::Layer::Top,
            "org.babydragon.information".into(),
            &qh,
            (),
        );
        layer.set_size(0, 44);
        layer.set_anchor(
            zwlr_layer_surface_v1::Anchor::Top
                | zwlr_layer_surface_v1::Anchor::Left
                | zwlr_layer_surface_v1::Anchor::Right,
        );
        layer.set_exclusive_zone(44);
        panel.commit();
        queue.roundtrip(&mut state).unwrap();
        assert_eq!(state.layer_configured, Some((1280, 44)));
        let panel_buffer =
            pool.create_buffer(0, 1280, 44, 1280 * 4, wl_shm::Format::Argb8888, &qh, ());
        panel.attach(Some(&panel_buffer), 0, 0);
        panel.commit();
        queue.roundtrip(&mut state).unwrap();
        top.set_maximized();
        queue.roundtrip(&mut state).unwrap();
        let (w, h, flags) = state.top_configured.clone().unwrap();
        assert_eq!((w, h), (1280, 756));
        assert!(flags.contains(&(xdg_toplevel::State::Maximized as u32)));
        top.set_fullscreen(None);
        queue.roundtrip(&mut state).unwrap();
        let (w, h, flags) = state.top_configured.clone().unwrap();
        assert_eq!((w, h), (1280, 800));
        assert!(flags.contains(&(xdg_toplevel::State::Fullscreen as u32)));
        assert!(!flags.contains(&(xdg_toplevel::State::Maximized as u32)));
        fullscreen_tx.send(()).unwrap();
        revealed_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        top.unset_fullscreen();
        queue.roundtrip(&mut state).unwrap();
        let (w, h, flags) = state.top_configured.clone().unwrap();
        assert_eq!((w, h), (1280, 756));
        assert!(flags.contains(&(xdg_toplevel::State::Maximized as u32)));
        top.unset_maximized();
        queue.roundtrip(&mut state).unwrap();
        let (w, h, flags) = state.top_configured.clone().unwrap();
        assert_eq!((w, h), (400, 300));
        assert!(!flags.contains(&(xdg_toplevel::State::Maximized as u32)));
        let (name, version) = state.globals["wl_seat"];
        let seat: wl_seat::WlSeat = registry.bind(name, version.min(7), &qh, ());
        let popup_base = compositor.create_surface(&qh, ());
        let popup_xdg = shell.get_xdg_surface(&popup_base, &qh, ());
        let position = shell.create_positioner(&qh, ());
        position.set_size(120, 80);
        position.set_anchor_rect(0, 0, 100, 30);
        let popup = popup_xdg.get_popup(Some(&xdg), &position, &qh, ());
        popup.grab(&seat, 777);
        queue.roundtrip(&mut state).unwrap();
        assert!(state.popup_done, "unissued serial must not acquire grab");
        popup.destroy();
        popup_xdg.destroy();
        popup_base.destroy();
        position.destroy();
        // A fresh popup for a recent seat event is accepted. The previous
        // invalid serial cannot consume the real event.
        state.popup_done = false;
        let popup_base = compositor.create_surface(&qh, ());
        let popup_xdg = shell.get_xdg_surface(&popup_base, &qh, ());
        let position = shell.create_positioner(&qh, ());
        position.set_size(120, 80);
        position.set_anchor_rect(0, 0, 100, 30);
        let popup = popup_xdg.get_popup(Some(&xdg), &position, &qh, ());
        popup.grab(&seat, authorized_serial);
        popup_base.commit();
        queue.roundtrip(&mut state).unwrap();
        assert!(
            !state.popup_done,
            "authorized seat serial should acquire popup grab"
        );
        popup.destroy();
        popup_xdg.destroy();
        popup_base.destroy();
        position.destroy();
        layer.destroy();
        panel.destroy();
        panel_buffer.destroy();
        base.attach(None, 0, 0);
        base.commit();
        queue.roundtrip(&mut state).unwrap();
        assert!(state.foreign_closed);
        buffer.destroy();
        pool.destroy();
        top.destroy();
        xdg.destroy();
        base.destroy();
        queue.roundtrip(&mut state).unwrap();
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !child.is_finished() && Instant::now() < deadline {
        display.dispatch_clients(&mut server).unwrap();
        if exercise_rx.try_recv().is_ok() {
            let window = server.space.elements().next().cloned().unwrap();
            let rect = server.space.element_geometry(&window).unwrap();
            server.focus_window(&window);
            crate::control::verify_mapped_window_control(&mut server, &window);
            server.minimize(&window);
            assert!(server.space.elements().next().is_none());
            server.cycle_windows();
            assert_eq!(server.space.element_geometry(&window), Some(rect));
            server.move_focused_to_workspace(1);
            assert!(server.space.elements().next().is_none());
            server.switch_workspace(1);
            assert_eq!(server.space.element_geometry(&window), Some(rect));
            server.switch_workspace(0);
            assert!(server.space.elements().next().is_none());
            server.switch_workspace(1);
            assert_eq!(server.focused_window(), Some(window.clone()));
            // Model a delivered key event from this seat; the production backend
            // records only forwarded input events. The actual popup request
            // travels over the client socket.
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            server.note_input(
                serial,
                window.toplevel().map(|top| top.wl_surface().clone()),
            );
            result_tx.send(u32::from(serial)).unwrap();
        }
        if fullscreen_rx.try_recv().is_ok() {
            use crate::scene_layout::{SceneRoot, roots};
            use smithay::desktop::layer_map_for_output;
            assert!(server.fullscreen_window().is_some());
            let before = layer_map_for_output(&server.output).non_exclusive_zone();
            let shell_layer_visible = |server: &Server| {
                roots(server).iter().any(|root|
                matches!(&root.root, SceneRoot::Layer(layer) if layer.namespace() == "org.babydragon.information")
            )
            };
            assert!(!shell_layer_visible(&server));
            server.motion((80., 25.).into(), 10);
            assert!(
                !shell_layer_visible(&server),
                "hover in hidden bar geometry must not reveal"
            );
            assert!(
                server
                    .hit((80., 25.).into())
                    .is_some_and(|hit| hit.window.is_some())
            );
            server.motion((80., 1.).into(), 11);
            assert!(shell_layer_visible(&server), "screen edge reveals the bar");
            server.motion((80., 25.).into(), 12);
            assert!(
                shell_layer_visible(&server),
                "bar remains visible while pointer enters"
            );
            assert!(
                server
                    .hit((80., 25.).into())
                    .is_some_and(|hit| hit.window.is_none())
            );
            // Visibility can change while the pointer is stationary.
            // A subsequent click must enter the app instead of the stale
            // mapped shell surface, without magically revealing the edge.
            server.shell_edges = Default::default();
            let pointer = server.seat.get_pointer().unwrap();
            let app_hit = server.hit((80., 25.).into()).unwrap().surface;
            assert_ne!(pointer.current_focus().as_ref(), Some(&app_hit));
            let earlier_authority = server.input_authority.take();
            server.button(0x110, smithay::backend::input::ButtonState::Pressed, 13);
            assert_eq!(pointer.current_focus().as_ref(), Some(&app_hit));
            server.button(0x110, smithay::backend::input::ButtonState::Released, 14);
            // Preserve the separately simulated event whose serial the
            // client fixture will later validate against the popup protocol.
            server.input_authority = earlier_authority;
            server.motion((80., 100.).into(), 15);
            assert!(!shell_layer_visible(&server), "leaving the anchor hides it");
            assert_eq!(
                before,
                layer_map_for_output(&server.output).non_exclusive_zone(),
                "temporary overlay must not alter the reserved work area"
            );
            revealed_tx.send(()).unwrap();
        }
        server.refresh();
        display.flush_clients().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(child.is_finished(), "protocol client did not complete");
    child.join().unwrap();
}

/// A separate taskbar observer holds its own live foreign handle. The owner
/// never null-attaches a buffer before closing. Both explicit destruction and
/// abrupt socket loss must report Closed, once, and never reannounce the task.
fn foreign_observer_removes_closed_window(abrupt: bool) {
    use std::sync::mpsc;
    let (mut display, mut server) = Server::new(640, 480).unwrap();
    let (server_owner, owner) = UnixStream::pair().unwrap();
    let (server_observer, observer) = UnixStream::pair().unwrap();
    let (server_late, late) = UnixStream::pair().unwrap();
    for socket in [server_owner, server_observer, server_late] {
        server.insert_client(socket).unwrap();
    }
    let (mapped_tx, mapped_rx) = mpsc::channel();
    let (focused_tx, focused_rx) = mpsc::channel();
    let child = std::thread::spawn(move || {
        let observer_conn = Connection::from_socket(observer).unwrap();
        let mut oq = observer_conn.new_event_queue::<Client>();
        let oh = oq.handle();
        let oreg = observer_conn.display().get_registry(&oh, ());
        let mut observed = Client::default();
        oq.roundtrip(&mut observed).unwrap();
        let (name, version) = observed.globals["ext_foreign_toplevel_list_v1"];
        let _list: foreign_list::ExtForeignToplevelListV1 =
            oreg.bind(name, version.min(1), &oh, ());
        oq.roundtrip(&mut observed).unwrap();
        assert_eq!(observed.foreign_opened, 0);

        let abrupt_socket = owner.try_clone().unwrap();
        let conn = Connection::from_socket(owner).unwrap();
        let mut queue = conn.new_event_queue::<Client>();
        let qh = queue.handle();
        let registry = conn.display().get_registry(&qh, ());
        let mut state = Client::default();
        queue.roundtrip(&mut state).unwrap();
        let (name, version) = state.globals["wl_compositor"];
        let compositor: wl_compositor::WlCompositor = registry.bind(name, version.min(4), &qh, ());
        let (name, version) = state.globals["xdg_wm_base"];
        let shell: xdg_wm_base::XdgWmBase = registry.bind(name, version.min(3), &qh, ());
        let (name, version) = state.globals["wl_shm"];
        let shm: wl_shm::WlShm = registry.bind(name, version.min(1), &qh, ());
        let base = compositor.create_surface(&qh, ());
        let xdg = shell.get_xdg_surface(&base, &qh, ());
        let top = xdg.get_toplevel(&qh, ());
        top.set_title("Closing fixture".into());
        top.set_app_id("org.babydragon.closed-fixture".into());
        base.commit();
        queue.roundtrip(&mut state).unwrap();
        assert!(state.xdg_configured);
        let path = std::env::temp_dir().join(format!(
            "bd-close-fixture-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(path).unwrap();
        file.set_len(64 * 64 * 4).unwrap();
        let pool = shm.create_pool(file.as_fd(), 64 * 64 * 4, &qh, ());
        let buffer = pool.create_buffer(0, 64, 64, 64 * 4, wl_shm::Format::Argb8888, &qh, ());
        base.attach(Some(&buffer), 0, 0);
        base.commit();
        queue.roundtrip(&mut state).unwrap();
        oq.roundtrip(&mut observed).unwrap();
        assert_eq!(observed.foreign_opened, 1);
        assert_eq!(
            observed.foreign_app_id.as_deref(),
            Some("org.babydragon.closed-fixture")
        );
        assert!(!observed.foreign_closed);
        mapped_tx.send(()).unwrap();
        focused_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        if abrupt {
            abrupt_socket.shutdown(std::net::Shutdown::Both).unwrap();
        } else {
            // No null attach: destroy the still-mapped role.
            top.destroy();
            xdg.destroy();
            base.destroy();
            queue.roundtrip(&mut state).unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while !observed.foreign_closed && Instant::now() < deadline {
            oq.roundtrip(&mut observed).unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            observed.foreign_closed,
            "independent taskbar observer never received Closed"
        );
        oq.roundtrip(&mut observed).unwrap();
        assert_eq!(observed.foreign_closed_count, 1);
        // A late observer must not rediscover the closed task even while the
        // original taskbar connection remains alive.
        let conn = Connection::from_socket(late).unwrap();
        let mut queue = conn.new_event_queue::<Client>();
        let h = queue.handle();
        let reg = conn.display().get_registry(&h, ());
        let mut late_observed = Client::default();
        queue.roundtrip(&mut late_observed).unwrap();
        let (name, version) = late_observed.globals["ext_foreign_toplevel_list_v1"];
        let _: foreign_list::ExtForeignToplevelListV1 = reg.bind(name, version.min(1), &h, ());
        queue.roundtrip(&mut late_observed).unwrap();
        assert_eq!(late_observed.foreign_opened, 0);
        assert_eq!(late_observed.foreign_closed_count, 0);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !child.is_finished() && Instant::now() < deadline {
        display.dispatch_clients(&mut server).unwrap();
        if mapped_rx.try_recv().is_ok() {
            let window = server.space.elements().next().cloned().unwrap();
            server.focus_window(&window);
            assert_eq!(server.focused_window(), Some(window.clone()));
            // Verify removal clears a previously remembered workspace reference.
            server.workspace_focus[2] = Some(window.clone());
            if abrupt {
                server.minimize(&window);
            }
            focused_tx.send(()).unwrap();
        }
        server.refresh();
        display.flush_clients().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(child.is_finished(), "close regression fixture timed out");
    child.join().unwrap();
    assert!(server.windows.is_empty());
    assert!(server.space.elements().next().is_none());
    assert!(server.workspace_focus.iter().all(Option::is_none));
    assert!(server.focused_window().is_none());
}

#[test]
fn sends_closed_to_independent_observer_on_mapped_xdg_destroy() {
    foreign_observer_removes_closed_window(false);
}
#[test]
fn sends_closed_to_independent_observer_on_minimized_owner_disconnect() {
    foreign_observer_removes_closed_window(true);
}
