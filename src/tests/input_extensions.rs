//! Independent real Wayland protocol clients on socketpairs, with synthetic
//! compositor-delivered seat events. No host display, GPU or input devices.
use crate::server::Server;
use std::{
    collections::BTreeMap,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::mpsc,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, delegate_noop,
    protocol::{
        wl_buffer, wl_compositor, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm, wl_shm_pool,
        wl_surface,
    },
};
use wayland_protocols::{
    wp::{
        pointer_constraints::zv1::client::{
            zwp_confined_pointer_v1 as confined, zwp_locked_pointer_v1 as locked,
            zwp_pointer_constraints_v1 as constraints,
        },
        relative_pointer::zv1::client::{
            zwp_relative_pointer_manager_v1 as relative_manager,
            zwp_relative_pointer_v1 as relative,
        },
    },
    xdg::{
        activation::v1::client::{
            xdg_activation_token_v1 as token, xdg_activation_v1 as activation,
        },
        shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base},
    },
};
#[derive(Default)]
struct Client {
    globals: BTreeMap<String, (u32, u32)>,
    configured: bool,
    location: Option<(f64, f64)>,
    motions: usize,
    locked: usize,
    unlocked: usize,
    confined: usize,
    unconfined: usize,
    relative: Vec<(u64, f64, f64, f64, f64)>,
    token: Option<String>,
}
impl Dispatch<wl_registry::WlRegistry, ()> for Client {
    fn event(
        s: &mut Self,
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
            s.globals.insert(interface, (name, version));
        }
    }
}
delegate_noop!(Client:ignore wl_compositor::WlCompositor);
delegate_noop!(Client:ignore wl_region::WlRegion);
delegate_noop!(Client:ignore wl_surface::WlSurface);
delegate_noop!(Client:ignore wl_shm::WlShm);
delegate_noop!(Client:ignore wl_shm_pool::WlShmPool);
delegate_noop!(Client:ignore wl_buffer::WlBuffer);
delegate_noop!(Client:ignore wl_seat::WlSeat);
delegate_noop!(Client:ignore xdg_toplevel::XdgToplevel);
delegate_noop!(Client:ignore constraints::ZwpPointerConstraintsV1);
delegate_noop!(Client:ignore relative_manager::ZwpRelativePointerManagerV1);
delegate_noop!(Client:ignore activation::XdgActivationV1);
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Client {
    fn event(
        _: &mut Self,
        base: &xdg_wm_base::XdgWmBase,
        e: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = e {
            base.pong(serial);
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, ()> for Client {
    fn event(
        s: &mut Self,
        x: &xdg_surface::XdgSurface,
        e: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = e {
            x.ack_configure(serial);
            s.configured = true;
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for Client {
    fn event(
        s: &mut Self,
        _: &wl_pointer::WlPointer,
        e: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            wl_pointer::Event::Enter {
                surface_x,
                surface_y,
                ..
            } => s.location = Some((surface_x, surface_y)),
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                s.location = Some((surface_x, surface_y));
                s.motions += 1;
            }
            wl_pointer::Event::Leave { .. } => s.location = None,
            _ => {}
        }
    }
}
impl Dispatch<locked::ZwpLockedPointerV1, ()> for Client {
    fn event(
        s: &mut Self,
        _: &locked::ZwpLockedPointerV1,
        e: locked::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            locked::Event::Locked => s.locked += 1,
            locked::Event::Unlocked => s.unlocked += 1,
            _ => {}
        }
    }
}
impl Dispatch<confined::ZwpConfinedPointerV1, ()> for Client {
    fn event(
        s: &mut Self,
        _: &confined::ZwpConfinedPointerV1,
        e: confined::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            confined::Event::Confined => s.confined += 1,
            confined::Event::Unconfined => s.unconfined += 1,
            _ => {}
        }
    }
}
impl Dispatch<relative::ZwpRelativePointerV1, ()> for Client {
    fn event(
        s: &mut Self,
        _: &relative::ZwpRelativePointerV1,
        e: relative::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let relative::Event::RelativeMotion {
            utime_hi,
            utime_lo,
            dx,
            dy,
            dx_unaccel,
            dy_unaccel,
        } = e
        {
            s.relative.push((
                (u64::from(utime_hi) << 32) | u64::from(utime_lo),
                dx,
                dy,
                dx_unaccel,
                dy_unaccel,
            ));
        }
    }
}
impl Dispatch<token::XdgActivationTokenV1, ()> for Client {
    fn event(
        s: &mut Self,
        _: &token::XdgActivationTokenV1,
        e: token::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let token::Event::Done { token } = e {
            s.token = Some(token);
        }
    }
}
struct Fixture {
    _conn: Connection,
    queue: EventQueue<Client>,
    state: Client,
    registry: wl_registry::WlRegistry,
    base: wl_surface::WlSurface,
    compositor: wl_compositor::WlCompositor,
    seat: wl_seat::WlSeat,
    _xdg: xdg_surface::XdgSurface,
    _top: xdg_toplevel::XdgToplevel,
    _pool: wl_shm_pool::WlShmPool,
    _buffer: wl_buffer::WlBuffer,
}
impl Fixture {
    fn open(socket: UnixStream, id: &str) -> Self {
        Self::create(socket, id, true)
    }
    fn create(socket: UnixStream, id: &str, mapped: bool) -> Self {
        let conn = Connection::from_socket(socket).unwrap();
        let mut queue = conn.new_event_queue::<Client>();
        let h = queue.handle();
        let registry = conn.display().get_registry(&h, ());
        let mut state = Client::default();
        queue.roundtrip(&mut state).unwrap();
        macro_rules! bind {
            ($name:literal,$v:literal) => {{
                let (name, v) = state.globals[$name];
                registry.bind(name, v.min($v), &h, ())
            }};
        }
        let compositor: wl_compositor::WlCompositor = bind!("wl_compositor", 4);
        let shell: xdg_wm_base::XdgWmBase = bind!("xdg_wm_base", 3);
        let seat: wl_seat::WlSeat = bind!("wl_seat", 7);
        let shm: wl_shm::WlShm = bind!("wl_shm", 1);
        let base = compositor.create_surface(&h, ());
        let xdg = shell.get_xdg_surface(&base, &h, ());
        let top = xdg.get_toplevel(&h, ());
        top.set_app_id(id.into());
        base.commit();
        queue.roundtrip(&mut state).unwrap();
        assert!(state.configured);
        let path = std::env::temp_dir().join(format!(
            "bd-input-ext-{}-{:?}-{id}",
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
        file.set_len(100 * 100 * 4).unwrap();
        let pool = shm.create_pool(file.as_fd(), 100 * 100 * 4, &h, ());
        let buffer = pool.create_buffer(0, 100, 100, 400, wl_shm::Format::Argb8888, &h, ());
        if mapped {
            base.attach(Some(&buffer), 0, 0);
            base.commit();
            queue.roundtrip(&mut state).unwrap();
        }
        Self {
            _conn: conn,
            queue,
            state,
            registry,
            base,
            compositor,
            seat,
            _xdg: xdg,
            _top: top,
            _pool: pool,
            _buffer: buffer,
        }
    }
    fn map(&mut self) {
        self.base.attach(Some(&self._buffer), 0, 0);
        self.base.commit();
        self.sync();
    }
    fn sync(&mut self) {
        self.queue.roundtrip(&mut self.state).unwrap();
    }
    fn activation(&self) -> activation::XdgActivationV1 {
        let (name, v) = self.state.globals["xdg_activation_v1"];
        self.registry.bind(name, v.min(1), &self.queue.handle(), ())
    }
    fn make_token(&mut self, a: &activation::XdgActivationV1, serial: u32, app: &str) -> String {
        let handle = a.get_activation_token(&self.queue.handle(), ());
        handle.set_serial(serial, &self.seat);
        handle.set_surface(&self.base);
        handle.set_app_id(app.into());
        handle.commit();
        self.sync();
        let token = self.state.token.take().unwrap();
        handle.destroy();
        token
    }
}
type Step = (Box<dyn FnOnce(&mut Server) + Send>, mpsc::Sender<()>);
fn step(tx: &mpsc::Sender<Step>, f: impl FnOnce(&mut Server) + Send + 'static) {
    let (done, ack) = mpsc::channel();
    tx.send((Box::new(f), done)).unwrap();
    ack.recv_timeout(Duration::from_secs(3)).unwrap();
}
fn drive(
    mut display: smithay::reexports::wayland_server::Display<Server>,
    mut server: Server,
    rx: mpsc::Receiver<Step>,
    child: std::thread::JoinHandle<()>,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !child.is_finished() && Instant::now() < deadline {
        display.dispatch_clients(&mut server).unwrap();
        while let Ok((f, ack)) = rx.try_recv() {
            f(&mut server);
            server.refresh();
            ack.send(()).unwrap();
        }
        server.refresh();
        display.flush_clients().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(child.is_finished(), "input protocol fixture timed out");
    child.join().unwrap();
}
fn window(server: &Server, id: &str) -> smithay::desktop::Window {
    server
        .windows
        .iter()
        .find(|entry| entry.handle.as_ref().is_some_and(|h| h.app_id() == id))
        .unwrap()
        .window
        .clone()
}
fn origin(server: &Server, id: &str) -> smithay::utils::Point<f64, smithay::utils::Logical> {
    server
        .space
        .element_location(&window(server, id))
        .unwrap()
        .to_f64()
}

#[test]
fn locked_relative_motion_hint_confined_region_and_workspace_lifetime() {
    let (display, mut server) = Server::new(640, 480).unwrap();
    server.enable_pointer_extensions();
    let (a, b) = UnixStream::pair().unwrap();
    server.insert_client(a).unwrap();
    let (tx, rx) = mpsc::channel::<Step>();
    let child = std::thread::spawn(move || {
        let mut f = Fixture::open(b, "pointer.fixture");
        let h = f.queue.handle();
        let pointer = f.seat.get_pointer(&h, ());
        let (name, v) = f.state.globals["zwp_pointer_constraints_v1"];
        let constraints: constraints::ZwpPointerConstraintsV1 =
            f.registry.bind(name, v.min(1), &h, ());
        let (name, v) = f.state.globals["zwp_relative_pointer_manager_v1"];
        let rel: relative_manager::ZwpRelativePointerManagerV1 =
            f.registry.bind(name, v.min(1), &h, ());
        let _relative = rel.get_relative_pointer(&pointer, &h, ());
        f.sync();
        step(&tx, |s| {
            s.focus_window(&window(s, "pointer.fixture"));
            s.motion(
                origin(s, "pointer.fixture")
                    + smithay::utils::Point::<f64, smithay::utils::Logical>::from((10., 10.)),
                1,
            );
        });
        f.sync();
        assert_eq!(f.state.location, Some((10., 10.)));
        let region = f.compositor.create_region(&h, ());
        region.add(0, 0, 40, 40);
        let lock = constraints.lock_pointer(
            &f.base,
            &pointer,
            Some(&region),
            constraints::Lifetime::Persistent,
            &h,
            (),
        );
        f.sync();
        assert_eq!(f.state.locked, 1);
        let motions = f.state.motions;
        step(&tx, |s| {
            assert!(s.pointer_locked());
            let pointer = s.seat.get_pointer().unwrap();
            let old = pointer.current_location();
            s.relative_pointer_motion((7., -3.).into(), (5., -2.).into(), (1u64 << 32) + 20);
            s.motion(
                old + smithay::utils::Point::<f64, smithay::utils::Logical>::from((7., -3.)),
                3,
            );
            assert_eq!(pointer.current_location(), old);
        });
        f.sync();
        assert_eq!(f.state.motions, motions);
        assert_eq!(
            f.state.relative,
            vec![((1u64 << 32) + 20, 7., -3., 5., -2.)]
        );
        lock.set_cursor_position_hint(20., 20.);
        f.base.commit();
        f.sync();
        lock.destroy();
        f.sync();
        step(&tx, |s| {
            let pointer = s.seat.get_pointer().unwrap();
            assert!(!s.pointer_locked());
            assert_eq!(
                pointer.current_location(),
                origin(s, "pointer.fixture")
                    + smithay::utils::Point::<f64, smithay::utils::Logical>::from((20., 20.))
            );
        });
        f.sync();
        assert_eq!(f.state.location, Some((20., 20.)));
        let confinement = constraints.confine_pointer(
            &f.base,
            &pointer,
            Some(&region),
            constraints::Lifetime::Persistent,
            &h,
            (),
        );
        f.sync();
        assert_eq!(f.state.confined, 1);
        step(&tx, |s| {
            s.motion(
                origin(s, "pointer.fixture")
                    + smithay::utils::Point::<f64, smithay::utils::Logical>::from((90., 20.)),
                5,
            );
            let local =
                s.seat.get_pointer().unwrap().current_location() - origin(s, "pointer.fixture");
            assert!(local.x >= 39. && local.x < 40., "{local:?}");
        });
        f.sync();
        assert!(f.state.location.is_some_and(|p| p.0 >= 39. && p.0 < 40.));
        step(&tx, |s| s.switch_workspace(1));
        f.sync();
        assert_eq!(f.state.unconfined, 1);
        step(&tx, |s| {
            s.switch_workspace(0);
            s.focus_window(&window(s, "pointer.fixture"));
            s.motion(
                origin(s, "pointer.fixture")
                    + smithay::utils::Point::<f64, smithay::utils::Logical>::from((10., 10.)),
                6,
            );
        });
        f.sync();
        assert_eq!(f.state.confined, 2);
        confinement.destroy();
        f.sync();
        let once = constraints.confine_pointer(
            &f.base,
            &pointer,
            Some(&region),
            constraints::Lifetime::Oneshot,
            &h,
            (),
        );
        f.sync();
        assert_eq!(f.state.confined, 3);
        step(&tx, |s| s.switch_workspace(1));
        f.sync();
        assert_eq!(f.state.unconfined, 2);
        step(&tx, |s| {
            s.switch_workspace(0);
            s.focus_window(&window(s, "pointer.fixture"));
            s.motion(
                origin(s, "pointer.fixture")
                    + smithay::utils::Point::<f64, smithay::utils::Logical>::from((10., 10.)),
                7,
            );
        });
        f.sync();
        assert_eq!(
            f.state.confined, 3,
            "one-shot constraint must not reactivate"
        );
        once.destroy();
        region.destroy();
    });
    drive(display, server, rx, child);
}

#[test]
fn xdg_activation_requires_real_recent_focused_authority_and_is_single_use() {
    let (display, server) = Server::new(640, 480).unwrap();
    let (a, b) = UnixStream::pair().unwrap();
    let (c, d) = UnixStream::pair().unwrap();
    server.insert_client(a).unwrap();
    server.insert_client(c).unwrap();
    let (tx, rx) = mpsc::channel::<Step>();
    let child = std::thread::spawn(move || {
        let mut source = Fixture::open(b, "source.fixture");
        let mut target = Fixture::open(d, "target.fixture");
        let sa = source.activation();
        let ta = target.activation();
        let (serial_tx, serial_rx) = mpsc::channel();
        step(&tx, move |s| {
            let source = window(s, "source.fixture");
            s.focus_window(&source);
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            s.note_input(serial, source.toplevel().map(|t| t.wl_surface().clone()));
            serial_tx.send(u32::from(serial)).unwrap();
        });
        let serial = serial_rx.recv().unwrap();
        let wrong = source.make_token(&sa, serial.wrapping_add(1), "target.fixture");
        ta.activate(wrong, &target.base);
        target.sync();
        step(&tx, |s| {
            assert_eq!(s.focused_window(), Some(window(s, "source.fixture")))
        });
        let good = source.make_token(&sa, serial, "target.fixture");
        let duplicate = source.make_token(&sa, serial, "target.fixture");
        ta.activate(duplicate, &target.base);
        target.sync();
        step(&tx, |s| {
            assert_eq!(s.focused_window(), Some(window(s, "source.fixture")))
        });
        ta.activate(good.clone(), &target.base);
        target.sync();
        step(&tx, |s| {
            assert_eq!(s.focused_window(), Some(window(s, "target.fixture")));
            s.focus_window(&window(s, "source.fixture"));
        });
        ta.activate(good, &target.base);
        target.sync();
        step(&tx, |s| {
            assert_eq!(s.focused_window(), Some(window(s, "source.fixture")))
        });
        // A newly authorized bearer for a target on a different workspace
        // is consumed without switching or raising hidden workspaces.
        let (serial_tx, serial_rx) = mpsc::channel();
        step(&tx, move |s| {
            let hidden = window(s, "target.fixture");
            s.space.unmap_elem(&hidden);
            s.windows
                .iter_mut()
                .find(|entry| entry.window == hidden)
                .unwrap()
                .workspace = 1;
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            s.note_input(
                serial,
                window(s, "source.fixture")
                    .toplevel()
                    .map(|t| t.wl_surface().clone()),
            );
            serial_tx.send(u32::from(serial)).unwrap();
        });
        let token = source.make_token(&sa, serial_rx.recv().unwrap(), "target.fixture");
        ta.activate(token, &target.base);
        target.sync();
        step(&tx, |s| {
            assert_eq!(s.workspace, 0);
            assert_eq!(s.focused_window(), Some(window(s, "source.fixture")));
            // Expire a synthetic old state record; no token survives refresh.
            let data = smithay::wayland::xdg_activation::XdgActivationTokenData {
                surface: window(s, "source.fixture")
                    .toplevel()
                    .map(|t| t.wl_surface().clone()),
                timestamp: Instant::now() - Duration::from_secs(6),
                ..Default::default()
            };
            s.activation.create_external_token(Some(data));
            s.refresh_activation();
            assert_eq!(s.activation.tokens().count(), 0);
        });
    });
    drive(display, server, rx, child);
}

#[test]
fn activation_grant_for_unmapped_target_applies_only_on_its_first_map() {
    let (display, server) = Server::new(640, 480).unwrap();
    let (a, b) = UnixStream::pair().unwrap();
    let (c, d) = UnixStream::pair().unwrap();
    server.insert_client(a).unwrap();
    server.insert_client(c).unwrap();
    let (tx, rx) = mpsc::channel::<Step>();
    let child = std::thread::spawn(move || {
        let mut source = Fixture::open(b, "source.pending");
        let mut target = Fixture::create(d, "target.pending", false);
        let a = source.activation();
        let target_activation = target.activation();
        let (serial_tx, serial_rx) = mpsc::channel();
        step(&tx, move |s| {
            let source = window(s, "source.pending");
            s.focus_window(&source);
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            s.note_input(serial, source.toplevel().map(|t| t.wl_surface().clone()));
            serial_tx.send(u32::from(serial)).unwrap();
        });
        let bearer = source.make_token(&a, serial_rx.recv().unwrap(), "target.pending");
        target_activation.activate(bearer, &target.base);
        target.sync();
        step(&tx, |s| {
            assert!(s.pending_activation.is_some());
            assert_eq!(s.focused_window(), Some(window(s, "source.pending")));
        });
        target.map();
        step(&tx, |s| {
            assert!(s.pending_activation.is_none());
            assert_eq!(s.focused_window(), Some(window(s, "target.pending")));
        });
    });
    drive(display, server, rx, child);
}
