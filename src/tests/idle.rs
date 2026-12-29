//! Real idle/inhibit clients on private Unix socket pairs. Time advances in
//! the harness, not the host; no actual input or display is accessed.
use crate::server::Server;
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, delegate_noop,
    protocol::{wl_buffer, wl_compositor, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface},
};
use wayland_protocols::{
    ext::idle_notify::v1::client::{
        ext_idle_notification_v1 as notification, ext_idle_notifier_v1 as notifier,
    },
    wp::idle_inhibit::zv1::client::{
        zwp_idle_inhibit_manager_v1 as manager, zwp_idle_inhibitor_v1 as inhibitor,
    },
    xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base},
};
#[derive(Default)]
struct Client {
    globals: BTreeMap<String, (u32, u32)>,
    normal: Vec<bool>,
    raw: Vec<bool>,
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
delegate_noop!(Client:ignore wl_seat::WlSeat);
delegate_noop!(Client:ignore wl_shm::WlShm);
delegate_noop!(Client:ignore wl_shm_pool::WlShmPool);
delegate_noop!(Client:ignore wl_buffer::WlBuffer);
delegate_noop!(Client:ignore xdg_toplevel::XdgToplevel);
delegate_noop!(Client:ignore manager::ZwpIdleInhibitManagerV1);
delegate_noop!(Client:ignore inhibitor::ZwpIdleInhibitorV1);
delegate_noop!(Client:ignore notifier::ExtIdleNotifierV1);
impl Dispatch<notification::ExtIdleNotificationV1, bool> for Client {
    fn event(
        state: &mut Self,
        _: &notification::ExtIdleNotificationV1,
        event: notification::Event,
        raw: &bool,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let events = if *raw {
            &mut state.raw
        } else {
            &mut state.normal
        };
        match event {
            notification::Event::Idled => events.push(true),
            notification::Event::Resumed => events.push(false),
            _ => {}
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
struct Fixture {
    queue: EventQueue<Client>,
    state: Client,
    compositor: wl_compositor::WlCompositor,
    shell: xdg_wm_base::XdgWmBase,
    shm: wl_shm::WlShm,
    seat: wl_seat::WlSeat,
    notifier: notifier::ExtIdleNotifierV1,
    manager: manager::ZwpIdleInhibitManagerV1,
}
impl Fixture {
    fn connect(stream: UnixStream) -> Self {
        let connection = Connection::from_socket(stream).unwrap();
        let mut queue = connection.new_event_queue::<Client>();
        let qh = queue.handle();
        let registry = connection.display().get_registry(&qh, ());
        let mut state = Client::default();
        queue.roundtrip(&mut state).unwrap();
        macro_rules! bind {
            ($name:literal, $version:expr) => {{
                let (id, version) = state.globals[$name];
                registry.bind(id, version.min($version), &qh, ())
            }};
        }
        assert_eq!(state.globals["ext_idle_notifier_v1"].1, 2);
        let compositor = bind!("wl_compositor", 4);
        let shell = bind!("xdg_wm_base", 3);
        let shm = bind!("wl_shm", 1);
        let seat = bind!("wl_seat", 5);
        let notifier = bind!("ext_idle_notifier_v1", 2);
        let manager = bind!("zwp_idle_inhibit_manager_v1", 1);
        Self {
            queue,
            state,
            compositor,
            shell,
            shm,
            seat,
            notifier,
            manager,
        }
    }
    fn sync(&mut self) {
        self.queue.roundtrip(&mut self.state).unwrap();
    }
    fn events(&mut self, normal: &[bool], raw: &[bool]) {
        self.sync();
        assert_eq!(self.state.normal, normal, "normal");
        assert_eq!(self.state.raw, raw, "input-only");
    }
    fn map(
        &mut self,
        surface: &wl_surface::WlSurface,
        width: i32,
        height: i32,
    ) -> (
        xdg_surface::XdgSurface,
        xdg_toplevel::XdgToplevel,
        wl_buffer::WlBuffer,
    ) {
        let qh = self.queue.handle();
        let xdg = self.shell.get_xdg_surface(surface, &qh, ());
        let top = xdg.get_toplevel(&qh, ());
        surface.commit();
        self.sync();
        let path = std::env::temp_dir().join(format!(
            "bd-idle-fixture-{}-{}",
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
        let length = width * height * 4;
        file.set_len(length as u64).unwrap();
        let pool = self.shm.create_pool(file.as_fd(), length, &qh, ());
        let buffer = pool.create_buffer(
            0,
            width,
            height,
            width * 4,
            wl_shm::Format::Xrgb8888,
            &qh,
            (),
        );
        pool.destroy();
        surface.attach(Some(&buffer), 0, 0);
        surface.damage(0, 0, width, height);
        surface.commit();
        self.sync();
        (xdg, top, buffer)
    }
}

#[test]
fn idle_notification_visibility_and_lifecycle() {
    let (mut display, mut server) = Server::new(320, 200).unwrap();
    let (left, right) = UnixStream::pair().unwrap();
    server.insert_client(left).unwrap();
    let (step_tx, step_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let client = std::thread::spawn(move || {
        let mut fixture = Fixture::connect(right);
        let qh = fixture.queue.handle();
        let ordinary = fixture
            .notifier
            .get_idle_notification(1000, &fixture.seat, &qh, false);
        let raw = fixture
            .notifier
            .get_input_idle_notification(1000, &fixture.seat, &qh, true);
        let surface = fixture.compositor.create_surface(&qh, ());
        // A valid resource on an unmapped surface must not inhibit.
        let first = fixture.manager.create_inhibitor(&surface, &qh, ());
        fixture.sync();
        let step = |step| {
            step_tx.send(step).unwrap();
            done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        };
        step(0);
        fixture.events(&[true], &[true]);
        step(1);
        fixture.events(&[true, false], &[true, false]);
        let (_xdg, _top, _buffer) = fixture.map(&surface, 320, 200);
        step(2);
        fixture.events(&[true, false], &[true, false, true]);
        let second = fixture.manager.create_inhibitor(&surface, &qh, ());
        first.destroy();
        fixture.sync();
        step(3);
        fixture.events(&[true, false], &[true, false, true]);
        step(4);
        fixture.events(&[true, false, true], &[true, false, true]);
        step(5);
        fixture.events(
            &[true, false, true, false],
            &[true, false, true, false, true],
        );
        // A fully opaque second window covers every pixel of the inhibitor.
        let cover = fixture.compositor.create_surface(&qh, ());
        let (_cover_xdg, _cover_top, _cover_buffer) = fixture.map(&cover, 320, 200);
        step(6);
        fixture.events(
            &[true, false, true, false, true],
            &[true, false, true, false, true],
        );
        // Unmap the cover; an already-idled object does not spontaneously resume.
        cover.attach(None, 0, 0);
        cover.commit();
        fixture.sync();
        step(7);
        fixture.events(
            &[true, false, true, false, true, false],
            &[true, false, true, false, true, false, true],
        );
        second.destroy();
        fixture.sync();
        step(8);
        fixture.events(
            &[true, false, true, false, true, false, true],
            &[true, false, true, false, true, false, true],
        );
        let third = fixture.manager.create_inhibitor(&surface, &qh, ());
        fixture.sync();
        step(9);
        // Native-seat pause is not new input and the hidden output cannot
        // keep the session awake through a mapped inhibitor.
        fixture.events(
            &[true, false, true, false, true, false, true, false, true],
            &[true, false, true, false, true, false, true, false, true],
        );
        third.destroy();
        ordinary.destroy();
        raw.destroy();
        fixture.sync();
    });
    let base = Instant::now();
    let at = |seconds| base + Duration::from_secs(seconds);
    let end = Instant::now() + Duration::from_secs(5);
    let mut first_window = None;
    while !client.is_finished() && Instant::now() < end {
        display.dispatch_clients(&mut server).unwrap();
        server.refresh();
        if let Ok(step) = step_rx.try_recv() {
            match step {
                0 => server.refresh_idle(at(2)),
                1 => server.idle.activity(at(3)),
                2 => {
                    first_window = server.space.elements().next().cloned();
                    assert!(first_window.is_some());
                    server.refresh_idle(at(5));
                }
                3 => server.refresh_idle(at(6)),
                4 => {
                    server.minimize(first_window.as_ref().unwrap());
                    server.refresh_idle(at(7));
                    server.refresh_idle(at(9));
                }
                5 => {
                    server.focus_window(first_window.as_ref().unwrap());
                    server.refresh_idle(at(10));
                    server.idle.activity(at(11));
                    server.refresh_idle(at(13));
                }
                6 => {
                    let cover = server
                        .space
                        .elements()
                        .find(|window| Some(*window) != first_window.as_ref())
                        .unwrap()
                        .clone();
                    server.space.map_element(cover, (0, 0), true);
                    server.refresh_idle(at(14));
                    server.refresh_idle(at(16));
                }
                7 => {
                    server.refresh_idle(at(17));
                    server.idle.activity(at(18));
                    server.refresh_idle(at(20));
                }
                8 => {
                    server.refresh_idle(at(21));
                    server.refresh_idle(at(23));
                }
                9 => {
                    server.idle.activity(at(24));
                    server.idle.set_output_active(false);
                    server.refresh_idle(at(26));
                    server.refresh_idle(at(28));
                    server.idle.set_output_active(true);
                    server.refresh_idle(at(30));
                }
                _ => panic!("unknown test step"),
            }
            display.flush_clients().unwrap();
            done_tx.send(()).unwrap();
        }
        display.flush_clients().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(client.is_finished(), "idle protocol client stalled");
    client.join().unwrap();
    for _ in 0..5 {
        display.dispatch_clients(&mut server).unwrap();
        server.refresh();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(server.idle.counts(), (0, 0));
}

fn bounded_registrations(inhibitors: bool) {
    let (mut display, mut server) = Server::new(320, 200).unwrap();
    let (left, right) = UnixStream::pair().unwrap();
    server.insert_client(left).unwrap();
    let client = std::thread::spawn(move || {
        let mut fixture = Fixture::connect(right);
        let qh = fixture.queue.handle();
        let surface = fixture.compositor.create_surface(&qh, ());
        if inhibitors {
            let _handles: Vec<_> = (0..33)
                .map(|_| fixture.manager.create_inhibitor(&surface, &qh, ()))
                .collect();
            assert!(fixture.queue.roundtrip(&mut fixture.state).is_err());
        } else {
            let _handles: Vec<_> = (0..33)
                .map(|_| {
                    fixture
                        .notifier
                        .get_idle_notification(u32::MAX, &fixture.seat, &qh, false)
                })
                .collect();
            assert!(fixture.queue.roundtrip(&mut fixture.state).is_err());
        }
    });
    let end = Instant::now() + Duration::from_secs(5);
    while !client.is_finished() && Instant::now() < end {
        display.dispatch_clients(&mut server).unwrap();
        server.refresh();
        let _ = display.flush_clients();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(client.is_finished());
    client.join().unwrap();
    for _ in 0..5 {
        display.dispatch_clients(&mut server).unwrap();
        server.refresh();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(server.idle.counts(), (0, 0));
}
#[test]
fn per_client_registration_limits_and_disconnect_cleanup() {
    bounded_registrations(false);
    bounded_registrations(true);
}
