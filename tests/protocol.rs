//! A real Wayland client roundtrip over a private Unix socket pair.
//! No compositor, GPU, display server or user application is opened.
use bd_compositor::server::Server;
use std::{
    collections::BTreeMap,
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    protocol::{wl_compositor, wl_registry, wl_surface},
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

#[derive(Default)]
struct Client {
    globals: BTreeMap<String, (u32, u32)>,
    xdg_configured: bool,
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
delegate_noop!(Client:ignore xdg_toplevel::XdgToplevel);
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
    let child = std::thread::spawn(move || {
        let connection = Connection::from_socket(b).unwrap();
        let mut queue = connection.new_event_queue::<Client>();
        let qh = queue.handle();
        let registry = connection.display().get_registry(&qh, ());
        let mut state = Client::default();
        queue.roundtrip(&mut state).unwrap();
        for global in [
            "wl_compositor",
            "wl_shm",
            "wl_seat",
            "wl_output",
            "xdg_wm_base",
            "zwlr_layer_shell_v1",
        ] {
            assert!(state.globals.contains_key(global), "missing {global}");
        }
        let (name, version) = state.globals["wl_compositor"];
        let compositor: wl_compositor::WlCompositor = registry.bind(name, version.min(4), &qh, ());
        let (name, version) = state.globals["xdg_wm_base"];
        let shell: xdg_wm_base::XdgWmBase = registry.bind(name, version.min(3), &qh, ());
        let base = compositor.create_surface(&qh, ());
        let xdg = shell.get_xdg_surface(&base, &qh, ());
        let top = xdg.get_toplevel(&qh, ());
        top.set_title("Synthetic window".into());
        base.commit();
        queue.roundtrip(&mut state).unwrap();
        assert!(state.xdg_configured);
        let (name, version) = state.globals["zwlr_layer_shell_v1"];
        let layers: zwlr_layer_shell_v1::ZwlrLayerShellV1 =
            registry.bind(name, version.min(4), &qh, ());
        let panel = compositor.create_surface(&qh, ());
        let layer = layers.get_layer_surface(
            &panel,
            None,
            zwlr_layer_shell_v1::Layer::Top,
            "bd-fixture".into(),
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
        layer.destroy();
        panel.destroy();
        top.destroy();
        xdg.destroy();
        base.destroy();
        queue.roundtrip(&mut state).unwrap();
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !child.is_finished() && Instant::now() < deadline {
        display.dispatch_clients(&mut server).unwrap();
        display.flush_clients().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(child.is_finished(), "protocol client did not complete");
    child.join().unwrap();
}
