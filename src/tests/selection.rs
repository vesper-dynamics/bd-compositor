//! Two independent Wayland clients, real offers and byte transfers over FDs.
//! Uses a private socket pair per client; never opens the user's clipboard or GPU.
use crate::server::Server;
use smithay::backend::input::ButtonState;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, delegate_noop,
    protocol::{
        wl_buffer, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
        wl_data_source, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
    },
};
use wayland_protocols::{
    wp::primary_selection::zv1::client::{
        zwp_primary_selection_device_manager_v1 as primary_manager,
        zwp_primary_selection_device_v1 as primary_device,
        zwp_primary_selection_offer_v1 as primary_offer,
        zwp_primary_selection_source_v1 as primary_source,
    },
    xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base},
};
const MIME: &str = "text/plain;charset=utf-8";
const BUTTON: u32 = 0x110;

#[derive(Default)]
struct State {
    globals: BTreeMap<String, (u32, u32)>,
    clipboard: Option<wl_data_offer::WlDataOffer>,
    primary: Option<primary_offer::ZwpPrimarySelectionOfferV1>,
    enter: Option<(u32, wl_data_offer::WlDataOffer)>,
    press: Option<u32>,
    dropped: usize,
    cancelled: usize,
    finished: usize,
    xdg_configured: bool,
}
impl Dispatch<wl_registry::WlRegistry, ()> for State {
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
delegate_noop!(State:ignore wl_compositor::WlCompositor);
delegate_noop!(State:ignore wl_surface::WlSurface);
delegate_noop!(State:ignore wl_shm::WlShm);
delegate_noop!(State:ignore wl_shm_pool::WlShmPool);
delegate_noop!(State:ignore wl_buffer::WlBuffer);
delegate_noop!(State:ignore wl_seat::WlSeat);
delegate_noop!(State:ignore wl_data_device_manager::WlDataDeviceManager);
delegate_noop!(State:ignore wl_data_offer::WlDataOffer);
delegate_noop!(State:ignore primary_manager::ZwpPrimarySelectionDeviceManagerV1);
delegate_noop!(State:ignore primary_offer::ZwpPrimarySelectionOfferV1);
delegate_noop!(State:ignore xdg_toplevel::XdgToplevel);
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn event(
        _: &mut Self,
        proxy: &xdg_wm_base::XdgWmBase,
        e: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = e {
            proxy.pong(serial);
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, ()> for State {
    fn event(
        s: &mut Self,
        proxy: &xdg_surface::XdgSurface,
        e: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = e {
            proxy.ack_configure(serial);
            s.xdg_configured = true;
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        s: &mut Self,
        _: &wl_pointer::WlPointer,
        e: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button {
            serial,
            state: wayland_client::WEnum::Value(wl_pointer::ButtonState::Pressed),
            ..
        } = e
        {
            s.press = Some(serial);
        }
    }
}
impl Dispatch<wl_data_device::WlDataDevice, ()> for State {
    fn event(
        s: &mut Self,
        _: &wl_data_device::WlDataDevice,
        e: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            wl_data_device::Event::Selection { id } => s.clipboard = id,
            wl_data_device::Event::Enter {
                serial,
                id: Some(offer),
                ..
            } => s.enter = Some((serial, offer)),
            wl_data_device::Event::Drop => s.dropped += 1,
            _ => {}
        }
    }
    wayland_client::event_created_child!(State, wl_data_device::WlDataDevice, [0 => (wl_data_offer::WlDataOffer, ())]);
}
impl Dispatch<primary_device::ZwpPrimarySelectionDeviceV1, ()> for State {
    fn event(
        s: &mut Self,
        _: &primary_device::ZwpPrimarySelectionDeviceV1,
        e: primary_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let primary_device::Event::Selection { id } = e {
            s.primary = id;
        }
    }
    wayland_client::event_created_child!(State, primary_device::ZwpPrimarySelectionDeviceV1, [0 => (primary_offer::ZwpPrimarySelectionOfferV1, ())]);
}
impl Dispatch<wl_data_source::WlDataSource, &'static [u8]> for State {
    fn event(
        s: &mut Self,
        _: &wl_data_source::WlDataSource,
        e: wl_data_source::Event,
        bytes: &&'static [u8],
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            wl_data_source::Event::Send { mime_type, fd } => {
                assert_eq!(mime_type, MIME);
                File::from(fd).write_all(bytes).unwrap();
            }
            wl_data_source::Event::Cancelled => s.cancelled += 1,
            wl_data_source::Event::DndFinished => s.finished += 1,
            _ => {}
        }
    }
}
impl Dispatch<primary_source::ZwpPrimarySelectionSourceV1, &'static [u8]> for State {
    fn event(
        _: &mut Self,
        _: &primary_source::ZwpPrimarySelectionSourceV1,
        e: primary_source::Event,
        bytes: &&'static [u8],
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let primary_source::Event::Send { mime_type, fd } = e {
            assert_eq!(mime_type, MIME);
            File::from(fd).write_all(bytes).unwrap();
        }
    }
}

struct Peer {
    _connection: Connection,
    queue: EventQueue<State>,
    state: State,
    manager: wl_data_device_manager::WlDataDeviceManager,
    device: wl_data_device::WlDataDevice,
    pm: primary_manager::ZwpPrimarySelectionDeviceManagerV1,
    primary: primary_device::ZwpPrimarySelectionDeviceV1,
    compositor: wl_compositor::WlCompositor,
    surface: wl_surface::WlSurface,
    _pointer: wl_pointer::WlPointer,
}
impl Peer {
    fn new(socket: UnixStream) -> Self {
        let connection = Connection::from_socket(socket).unwrap();
        let mut queue = connection.new_event_queue::<State>();
        let qh = queue.handle();
        let registry = connection.display().get_registry(&qh, ());
        let mut state = State::default();
        queue.roundtrip(&mut state).unwrap();
        let bind = |name: &str, max| {
            let (id, version) = state.globals[name];
            (id, version.min(max))
        };
        let (id, v) = bind("wl_compositor", 4);
        let compositor: wl_compositor::WlCompositor = registry.bind(id, v, &qh, ());
        let (id, v) = bind("wl_seat", 7);
        let seat: wl_seat::WlSeat = registry.bind(id, v, &qh, ());
        let pointer = seat.get_pointer(&qh, ());
        let (id, v) = bind("wl_data_device_manager", 3);
        let manager: wl_data_device_manager::WlDataDeviceManager = registry.bind(id, v, &qh, ());
        let device = manager.get_data_device(&seat, &qh, ());
        let (id, v) = bind("zwp_primary_selection_device_manager_v1", 1);
        let pm: primary_manager::ZwpPrimarySelectionDeviceManagerV1 = registry.bind(id, v, &qh, ());
        let primary = pm.get_device(&seat, &qh, ());
        let (id, v) = bind("xdg_wm_base", 3);
        let shell: xdg_wm_base::XdgWmBase = registry.bind(id, v, &qh, ());
        let (id, v) = bind("wl_shm", 1);
        let shm: wl_shm::WlShm = registry.bind(id, v, &qh, ());
        let surface = compositor.create_surface(&qh, ());
        let xdg = shell.get_xdg_surface(&surface, &qh, ());
        let _top = xdg.get_toplevel(&qh, ());
        surface.commit();
        queue.roundtrip(&mut state).unwrap();
        assert!(state.xdg_configured);
        let path = std::env::temp_dir().join(format!(
            "bd-selection-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(path).unwrap();
        file.set_len(100 * 100 * 4).unwrap();
        let pool = shm.create_pool(file.as_fd(), 100 * 100 * 4, &qh, ());
        let buffer = pool.create_buffer(0, 100, 100, 400, wl_shm::Format::Argb8888, &qh, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.commit();
        queue.roundtrip(&mut state).unwrap();
        Self {
            _connection: connection,
            queue,
            state,
            manager,
            device,
            pm,
            primary,
            compositor,
            surface,
            _pointer: pointer,
        }
    }
    fn roundtrip(&mut self) {
        self.queue.roundtrip(&mut self.state).unwrap();
    }
    fn source(&mut self, bytes: &'static [u8]) -> wl_data_source::WlDataSource {
        let src = self.manager.create_data_source(&self.queue.handle(), bytes);
        src.offer(MIME.into());
        src
    }
}

enum Command {
    Focus(usize),
    Motion(i32, i32),
    Button(ButtonState),
    Cancel,
    Revoke,
    Inspect,
    Stop,
}
fn command(tx: &mpsc::Sender<Command>, rx: &mpsc::Receiver<bool>, command: Command) -> bool {
    tx.send(command).unwrap();
    rx.recv_timeout(Duration::from_secs(2)).unwrap()
}
fn read_exact_fixture(mut reader: UnixStream, expected: &[u8]) {
    reader
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut received = Vec::new();
    reader.read_to_end(&mut received).unwrap();
    assert_eq!(received, expected);
}

#[test]
fn two_client_clipboard_primary_and_validated_drag_drop() {
    let (sa, ca) = UnixStream::pair().unwrap();
    let (sb, cb) = UnixStream::pair().unwrap();
    let (tx, commands) = mpsc::channel();
    let (answers, rx) = mpsc::channel();
    let server_thread = std::thread::spawn(move || {
        let (mut display, mut server) = Server::new(640, 480).unwrap();
        server.insert_client(sa).unwrap();
        server.insert_client(sb).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(Instant::now() < deadline, "selection fixture timed out");
            display.dispatch_clients(&mut server).unwrap();
            while let Ok(cmd) = commands.try_recv() {
                match cmd {
                    Command::Focus(index) => {
                        let window = server.windows[index].window.clone();
                        server.focus_window(&window);
                    }
                    Command::Motion(x, y) => server.motion((f64::from(x), f64::from(y)).into(), 1),
                    Command::Button(state) => server.button(BUTTON, state, 2),
                    Command::Cancel => server.cancel_data_drag(3),
                    Command::Revoke => server.revoke_selections(),
                    Command::Inspect => {}
                    Command::Stop => {
                        answers.send(false).unwrap();
                        return;
                    }
                }
                answers.send(server.data_drag.is_some()).unwrap();
            }
            server.refresh();
            display.flush_clients().unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    let mut a = Peer::new(ca);
    let mut b = Peer::new(cb);
    command(&tx, &rx, Command::Focus(0));
    a.roundtrip();
    b.roundtrip();
    let clipboard = a.source(b"private fixture clipboard");
    a.device.set_selection(Some(&clipboard), 1);
    a.roundtrip();
    let primary =
        a.pm.create_source(&a.queue.handle(), b"private primary".as_slice());
    primary.offer(MIME.into());
    a.primary.set_selection(Some(&primary), 1);
    a.roundtrip();
    // Background client cannot set or replace clipboard.
    let background = b.source(b"wrong clipboard");
    b.device.set_selection(Some(&background), 2);
    b.roundtrip();
    assert!(b.state.clipboard.is_none());
    command(&tx, &rx, Command::Focus(1));
    b.roundtrip();
    let (reader, writer) = UnixStream::pair().unwrap();
    b.state
        .clipboard
        .as_ref()
        .unwrap()
        .receive(MIME.into(), writer.as_fd());
    drop(writer);
    b.roundtrip();
    a.roundtrip();
    read_exact_fixture(reader, b"private fixture clipboard");
    let (reader, writer) = UnixStream::pair().unwrap();
    b.state
        .primary
        .as_ref()
        .unwrap()
        .receive(MIME.into(), writer.as_fd());
    drop(writer);
    b.roundtrip();
    a.roundtrip();
    read_exact_fixture(reader, b"private primary");

    // Lock entry revokes already-delivered offers even if their original
    // source client ignores cancelled(). Neither clipboard nor primary
    // may be read through a previously retained object.
    let old_clipboard = b.state.clipboard.clone().unwrap();
    let old_primary = b.state.primary.clone().unwrap();
    command(&tx, &rx, Command::Revoke);
    b.roundtrip();
    a.roundtrip();
    let (reader, writer) = UnixStream::pair().unwrap();
    old_clipboard.receive(MIME.into(), writer.as_fd());
    drop(writer);
    b.roundtrip();
    a.roundtrip();
    read_exact_fixture(reader, b"");
    let (reader, writer) = UnixStream::pair().unwrap();
    old_primary.receive(MIME.into(), writer.as_fd());
    drop(writer);
    b.roundtrip();
    a.roundtrip();
    read_exact_fixture(reader, b"");
    assert!(b.state.clipboard.is_none() && b.state.primary.is_none());
    // Unlocked ordinary copy/paste is still available afterwards.
    command(&tx, &rx, Command::Focus(0));
    a.roundtrip();
    let copied = a.source(b"new clipboard");
    a.device.set_selection(Some(&copied), 3);
    a.roundtrip();
    command(&tx, &rx, Command::Focus(1));
    b.roundtrip();
    let (reader, writer) = UnixStream::pair().unwrap();
    b.state
        .clipboard
        .as_ref()
        .unwrap()
        .receive(MIME.into(), writer.as_fd());
    drop(writer);
    b.roundtrip();
    a.roundtrip();
    read_exact_fixture(reader, b"new clipboard");

    // Start on A's exposed corner; B receives no authority even if it guesses A's serial.
    command(&tx, &rx, Command::Motion(10, 10));
    command(&tx, &rx, Command::Button(ButtonState::Pressed));
    a.roundtrip();
    let serial = a.state.press.take().unwrap();
    let bad = b.source(b"spoof");
    bad.set_actions(wl_data_device_manager::DndAction::Copy);
    b.device.start_drag(Some(&bad), &b.surface, None, serial);
    b.roundtrip();
    assert!(!command(&tx, &rx, Command::Inspect));
    let source = a.source(b"private drag payload");
    source.set_actions(wl_data_device_manager::DndAction::Copy);
    let icon = a.compositor.create_surface(&a.queue.handle(), ());
    a.device
        .start_drag(Some(&source), &a.surface, Some(&icon), serial);
    a.roundtrip();
    assert!(command(&tx, &rx, Command::Inspect));
    command(&tx, &rx, Command::Motion(125, 125));
    b.roundtrip();
    let (serial, offer) = b.state.enter.take().expect("real cross-client enter/offer");
    offer.accept(serial, Some(MIME.into()));
    offer.set_actions(
        wl_data_device_manager::DndAction::Copy,
        wl_data_device_manager::DndAction::Copy,
    );
    b.roundtrip();
    assert!(!command(&tx, &rx, Command::Button(ButtonState::Released)));
    b.roundtrip();
    assert_eq!(b.state.dropped, 1);
    let (reader, writer) = UnixStream::pair().unwrap();
    offer.receive(MIME.into(), writer.as_fd());
    drop(writer);
    b.roundtrip();
    a.roundtrip();
    read_exact_fixture(reader, b"private drag payload");
    offer.finish();
    b.roundtrip();
    a.roundtrip();
    assert_eq!(a.state.finished, 1);

    // A negotiated target must not receive a drop if the session loses focus.
    command(&tx, &rx, Command::Motion(10, 10));
    command(&tx, &rx, Command::Button(ButtonState::Pressed));
    a.roundtrip();
    let serial = a.state.press.take().unwrap();
    let source = a.source(b"cancelled payload");
    source.set_actions(wl_data_device_manager::DndAction::Copy);
    a.device.start_drag(Some(&source), &a.surface, None, serial);
    a.roundtrip();
    assert!(command(&tx, &rx, Command::Inspect));
    command(&tx, &rx, Command::Motion(125, 125));
    b.roundtrip();
    let (serial, offer) = b.state.enter.take().expect("second drop target");
    offer.accept(serial, Some(MIME.into()));
    offer.set_actions(
        wl_data_device_manager::DndAction::Copy,
        wl_data_device_manager::DndAction::Copy,
    );
    b.roundtrip();
    assert!(!command(&tx, &rx, Command::Cancel));
    command(&tx, &rx, Command::Button(ButtonState::Released));
    b.roundtrip();
    a.roundtrip();
    assert_eq!(b.state.dropped, 1, "cancellation must never perform a drop");
    assert!(a.state.cancelled > 0);
    command(&tx, &rx, Command::Stop);
    server_thread.join().unwrap();
}
