//! Real private Wayland clients verify 1× preferred scale and viewport geometry.
use crate::server::Server;
use smithay::backend::renderer::utils::with_renderer_surface_state;
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    protocol::{wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface},
};
use wayland_protocols::{
    wp::{
        fractional_scale::v1::client::{
            wp_fractional_scale_manager_v1 as manager, wp_fractional_scale_v1 as scale,
        },
        viewporter::client::{wp_viewport, wp_viewporter},
    },
    xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base},
};
#[derive(Default)]
struct Client {
    globals: BTreeMap<String, (u32, u32)>,
    scales: Vec<u32>,
}
impl Dispatch<wl_registry::WlRegistry, ()> for Client {
    fn event(
        state: &mut Self,
        _: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = e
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
delegate_noop!(Client:ignore wp_viewporter::WpViewporter);
delegate_noop!(Client:ignore wp_viewport::WpViewport);
delegate_noop!(Client:ignore manager::WpFractionalScaleManagerV1);
delegate_noop!(Client:ignore xdg_toplevel::XdgToplevel);
impl Dispatch<scale::WpFractionalScaleV1, ()> for Client {
    fn event(
        state: &mut Self,
        _: &scale::WpFractionalScaleV1,
        event: scale::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let scale::Event::PreferredScale { scale } = event {
            state.scales.push(scale);
        }
    }
}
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
        _: &mut Self,
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
        }
    }
}
fn exercise(scale_text: &str, expected: u32, logical: (i32, i32)) {
    let (mut display, mut server) = Server::new(320, 200).unwrap();
    server.set_nested_scale(crate::nested_scale::NestedScale::parse(scale_text).unwrap());
    let (a, b) = UnixStream::pair().unwrap();
    server.insert_client(a).unwrap();
    let (mapped_tx, mapped_rx) = mpsc::channel();
    let (resized_tx, resized_rx) = mpsc::channel();
    let child = std::thread::spawn(move || {
        let connection = Connection::from_socket(b).unwrap();
        let mut queue = connection.new_event_queue::<Client>();
        let qh = queue.handle();
        let mut state = Client::default();
        let registry = connection.display().get_registry(&qh, ());
        queue.roundtrip(&mut state).unwrap();
        macro_rules! bind {
            ($name:literal, $max:expr) => {{
                let (id, v) = state.globals[$name];
                registry.bind(id, v.min($max), &qh, ())
            }};
        }
        let compositor: wl_compositor::WlCompositor = bind!("wl_compositor", 4);
        let shm: wl_shm::WlShm = bind!("wl_shm", 1);
        let shell: xdg_wm_base::XdgWmBase = bind!("xdg_wm_base", 3);
        let viewporter: wp_viewporter::WpViewporter = bind!("wp_viewporter", 1);
        let manager: manager::WpFractionalScaleManagerV1 =
            bind!("wp_fractional_scale_manager_v1", 1);
        let root = compositor.create_surface(&qh, ());
        let _scale = manager.get_fractional_scale(&root, &qh, ());
        let viewport = viewporter.get_viewport(&root, &qh, ());
        let xdg = shell.get_xdg_surface(&root, &qh, ());
        let _top = xdg.get_toplevel(&qh, ());
        root.commit();
        queue.roundtrip(&mut state).unwrap();
        assert_eq!(state.scales, [expected]);
        let path = std::env::temp_dir().join(format!(
            "bd-scale-fixture-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(path).unwrap();
        file.set_len(240 * 160 * 4).unwrap();
        let pool = shm.create_pool(file.as_fd(), 240 * 160 * 4, &qh, ());
        let buffer = pool.create_buffer(0, 240, 160, 240 * 4, wl_shm::Format::Xrgb8888, &qh, ());
        pool.destroy();
        viewport.set_destination(120, 80);
        root.attach(Some(&buffer), 0, 0);
        root.commit();
        queue.roundtrip(&mut state).unwrap();
        mapped_tx.send(()).unwrap();
        resized_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        queue.roundtrip(&mut state).unwrap();
        assert_eq!(
            state.scales,
            [expected],
            "resize must not fabricate scale changes"
        );
    });
    let end = Instant::now() + Duration::from_secs(5);
    while !child.is_finished() && Instant::now() < end {
        display.dispatch_clients(&mut server).unwrap();
        server.refresh();
        if mapped_rx.try_recv().is_ok() {
            assert_eq!(
                server.output.current_scale().fractional_scale(),
                f64::from(expected) / 120.
            );
            assert_eq!(
                server.space.output_geometry(&server.output).unwrap().size,
                logical.into()
            );
            let window = server.space.elements().next().unwrap();
            let root = window.toplevel().unwrap().wl_surface();
            let view = with_renderer_surface_state(root, |state| {
                (state.buffer_size(), state.surface_size())
            })
            .unwrap();
            assert_eq!(view.0, Some((240, 160).into()));
            assert_eq!(view.1, Some((120, 80).into()));
            assert_eq!(
                server.space.element_geometry(window).unwrap().size,
                (120, 80).into()
            );
            server.resize((640, 480).into());
            assert_eq!(
                server.output.current_scale().fractional_scale(),
                f64::from(expected) / 120.
            );
            assert_eq!(
                server.space.output_geometry(&server.output).unwrap().size.w,
                logical.0 * 2
            );
            resized_tx.send(()).unwrap();
        }
        display.flush_clients().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(child.is_finished());
    child.join().unwrap();
}

#[test]
fn preferred_scale_is_real_one_and_viewport_controls_logical_size() {
    exercise("1", 120, (320, 200));
}
#[test]
fn nested_fractional_scale_and_viewport_preserve_geometry_across_resize() {
    exercise("1.25", 150, (256, 160));
}
