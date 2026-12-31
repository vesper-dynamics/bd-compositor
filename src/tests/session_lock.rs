//! Private socket-pair tests; only the backend test explicitly calls
//! lock_presented. No host display, DRM, credential or filesystem access.
use crate::server::Server;
use std::{
    collections::BTreeMap,
    os::unix::net::UnixStream,
    sync::mpsc,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    protocol::{wl_compositor, wl_output, wl_registry, wl_surface},
};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1 as manager, ext_session_lock_surface_v1 as surface,
    ext_session_lock_v1 as lock,
};

#[derive(Default)]
struct Client {
    globals: BTreeMap<String, u32>,
    locked: bool,
    refused: bool,
    configure: Option<(u32, u32, u32)>,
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
            name, interface, ..
        } = event
        {
            state.globals.insert(interface, name);
        }
    }
}
delegate_noop!(Client:ignore wl_compositor::WlCompositor);
delegate_noop!(Client:ignore wl_surface::WlSurface);
delegate_noop!(Client:ignore wl_output::WlOutput);
delegate_noop!(Client:ignore manager::ExtSessionLockManagerV1);
impl Dispatch<lock::ExtSessionLockV1, ()> for Client {
    fn event(
        state: &mut Self,
        _: &lock::ExtSessionLockV1,
        event: lock::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            lock::Event::Locked => state.locked = true,
            lock::Event::Finished => state.refused = true,
            _ => {}
        }
    }
}
impl Dispatch<surface::ExtSessionLockSurfaceV1, ()> for Client {
    fn event(
        state: &mut Self,
        _: &surface::ExtSessionLockSurfaceV1,
        event: surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let surface::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            state.configure = Some((serial, width, height));
        }
    }
}
#[derive(Clone, Copy)]
enum Scenario {
    Valid,
    Abandon,
    Premature,
    Duplicate,
    InvalidSerial,
    NoAck,
    NullBuffer,
    HeldButton,
}
fn exercise(scenario: Scenario) {
    let (mut display, mut server) = Server::new(320, 200).unwrap();
    server.enable_session_lock();
    let (left, right) = UnixStream::pair().unwrap();
    server.insert_locker(left).unwrap();
    let (normal_left, normal_right) = UnixStream::pair().unwrap();
    server.insert_client(normal_left).unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (present_tx, present_rx) = mpsc::channel();
    let child = std::thread::spawn(move || {
        let ordinary = Connection::from_socket(normal_right).unwrap();
        let mut ordinaryq = ordinary.new_event_queue::<Client>();
        let mut ordinary_state = Client::default();
        let _registry = ordinary.display().get_registry(&ordinaryq.handle(), ());
        ordinaryq.roundtrip(&mut ordinary_state).unwrap();
        for prohibited in [
            "ext_session_lock_manager_v1",
            "wl_data_device_manager",
            "zwp_primary_selection_device_manager_v1",
            "ext_foreign_toplevel_list_v1",
            "zwlr_screencopy_manager_v1",
        ] {
            assert!(
                !ordinary_state.globals.contains_key(prohibited),
                "{prohibited} leaked"
            );
        }
        let connection = Connection::from_socket(right).unwrap();
        let mut queue = connection.new_event_queue::<Client>();
        let qh = queue.handle();
        let mut state = Client::default();
        let registry = connection.display().get_registry(&qh, ());
        queue.roundtrip(&mut state).unwrap();
        let manager: manager::ExtSessionLockManagerV1 =
            registry.bind(state.globals["ext_session_lock_manager_v1"], 1, &qh, ());
        let output: wl_output::WlOutput = registry.bind(state.globals["wl_output"], 1, &qh, ());
        let compositor: wl_compositor::WlCompositor =
            registry.bind(state.globals["wl_compositor"], 4, &qh, ());
        let lock = manager.lock(&qh, ());
        let root = compositor.create_surface(&qh, ());
        let lock_surface = lock.get_lock_surface(&root, &output, &qh, ());
        queue.roundtrip(&mut state).unwrap();
        assert!(!state.locked, "lock acknowledged without presented frame");
        let (serial, width, height) = state.configure.expect("configure");
        assert_eq!((width, height), (320, 200));
        if matches!(scenario, Scenario::InvalidSerial) {
            lock_surface.ack_configure(serial.wrapping_add(1));
            assert!(queue.roundtrip(&mut state).is_err());
            return;
        }
        if matches!(scenario, Scenario::NoAck) {
            root.commit();
            assert!(queue.roundtrip(&mut state).is_err());
            return;
        }
        lock_surface.ack_configure(serial);
        if matches!(scenario, Scenario::NullBuffer) {
            root.attach(None, 0, 0);
            root.commit();
            assert!(queue.roundtrip(&mut state).is_err());
            return;
        }
        if matches!(scenario, Scenario::Premature) {
            lock.unlock_and_destroy();
            assert!(queue.roundtrip(&mut state).is_err());
            return;
        }
        ready_tx.send(()).unwrap();
        present_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        queue.roundtrip(&mut state).unwrap();
        assert!(state.locked, "presentation event missing");
        match scenario {
            Scenario::Valid | Scenario::HeldButton => {
                lock.unlock_and_destroy();
                lock_surface.destroy();
                root.destroy();
                queue.roundtrip(&mut state).unwrap();
            }
            Scenario::Duplicate => {
                let duplicate = manager.lock(&qh, ());
                queue.roundtrip(&mut state).unwrap();
                assert!(state.refused);
                duplicate.unlock_and_destroy();
                assert!(queue.roundtrip(&mut state).is_err());
            }
            Scenario::Abandon => {}
            Scenario::Premature
            | Scenario::InvalidSerial
            | Scenario::NoAck
            | Scenario::NullBuffer => unreachable!(),
        }
    });
    let end = Instant::now() + Duration::from_secs(5);
    while !child.is_finished() && Instant::now() < end {
        display.dispatch_clients(&mut server).unwrap();
        if ready_rx.try_recv().is_ok() {
            assert!(server.lock.active() && server.lock.awaiting_presentation());
            crate::bridge::verify_locked(&server);
            assert!(server.lock.surface().is_none());
            assert!(
                server
                    .seat
                    .get_keyboard()
                    .unwrap()
                    .current_focus()
                    .is_none()
            );
            server.lock_presented();
            if matches!(scenario, Scenario::HeldButton) {
                server.lock_buttons.insert(272);
            }
            present_tx.send(()).unwrap();
        }
        server.refresh();
        display.flush_clients().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(child.is_finished(), "lock client stalled");
    child.join().unwrap();
    for _ in 0..10 {
        display.dispatch_clients(&mut server).unwrap();
        server.refresh();
        let _ = display.flush_clients();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(server.lock.active(), !matches!(scenario, Scenario::Valid));
    if matches!(scenario, Scenario::HeldButton) {
        server.lock_buttons.remove(&272);
        server.refresh();
        assert!(!server.lock.active());
    }
    assert!(!server.lock.awaiting_presentation());
    assert!(server.lock.surface().is_none());
    assert!(
        server
            .seat
            .get_keyboard()
            .unwrap()
            .current_focus()
            .is_none()
    );
}
#[test]
fn presented_owner_can_unlock() {
    exercise(Scenario::Valid);
}
#[test]
fn disconnect_remains_blank() {
    exercise(Scenario::Abandon);
}
#[test]
fn premature_unlock_fails_closed() {
    exercise(Scenario::Premature);
}
#[test]
fn invalid_configure_serial_fails_closed() {
    exercise(Scenario::InvalidSerial);
}
#[test]
fn commit_before_ack_fails_closed() {
    exercise(Scenario::NoAck);
}
#[test]
fn null_buffer_fails_closed() {
    exercise(Scenario::NullBuffer);
}
#[test]
fn unlock_waits_for_held_button_release() {
    exercise(Scenario::HeldButton);
}
#[test]
fn duplicate_unlock_fails_closed() {
    exercise(Scenario::Duplicate);
}

// Explicit external real-client test. This is deliberately not a graphical
// smoke: the presentation event is simulated by the test harness only.
#[test]
#[ignore = "requires the separately built bd-lock protocol probe"]
fn external_probe() {
    use std::os::fd::OwnedFd;
    use std::process::{Command, Stdio};
    let probe = std::env::var_os("BD_LOCK_PROBE").expect("use scripts/lock-protocol-smoke");
    let probe = std::fs::canonicalize(probe).unwrap();
    for (argument, unlocked) in [
        ("--test-unlock-after-ms", true),
        ("--test-abandon-after-ms", false),
    ] {
        let (mut display, mut server) = Server::new(320, 200).unwrap();
        server.enable_session_lock();
        let (server_end, client_end) = UnixStream::pair().unwrap();
        server.insert_locker(server_end).unwrap();
        let fd: OwnedFd = client_end.into();
        let mut child = Command::new(&probe)
            .env_clear()
            .env("WAYLAND_SOCKET", "0")
            .env("BD_LOCK_PROTOCOL_FIXTURE", "private-socket-pair")
            .stdin(Stdio::from(fd))
            .args(["--protocol-probe", argument, "200"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let mut presented = false;
        let mut mapped = false;
        while Instant::now() < end {
            display.dispatch_clients(&mut server).unwrap();
            if server.lock.awaiting_presentation() {
                assert!(server.lock.surface().is_none());
                // The renderer's real output presentation is not under test.
                server.lock_presented();
                presented = true;
            }
            server.refresh();
            if server.lock.surface().is_some() {
                mapped = true;
                assert!(
                    server
                        .seat
                        .get_keyboard()
                        .unwrap()
                        .current_focus()
                        .is_some()
                );
            }
            display.flush_clients().unwrap();
            if child.try_wait().unwrap().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        if child.try_wait().unwrap().is_none() {
            let _ = child.kill();
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "probe failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            presented && mapped,
            "probe never mapped valid surface after simulated presentation"
        );
        for _ in 0..10 {
            display.dispatch_clients(&mut server).unwrap();
            server.refresh();
            let _ = display.flush_clients();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(server.lock.active(), !unlocked);
        assert!(server.lock.surface().is_none());
    }
}

/// Actual packaged swaylock + pam_unix, synthetic account only. The user/mount
/// namespace and private credential database are mandatory before spawning.
#[test]
#[ignore = "requires scripts/swaylock-pam-smoke and a verified swaylock binary"]
fn external_swaylock_pam() {
    use smithay::{
        backend::input::KeyState,
        input::keyboard::{FilterResult, Keycode},
        utils::SERIAL_COUNTER,
    };
    use std::{
        os::fd::OwnedFd,
        process::{Command, Stdio},
    };
    assert_eq!(
        std::env::var("BD_SWAYLOCK_PAM_FIXTURE").as_deref(),
        Ok("private-synthetic")
    );
    assert_eq!(
        std::fs::read_to_string("/etc/bd-lock-fixture-only")
            .unwrap()
            .trim(),
        "BD_LOCK_SYNTHETIC_ONLY"
    );
    let map = std::fs::read_to_string("/proc/self/uid_map").unwrap();
    let uid: Vec<_> = map.split_whitespace().collect();
    assert_eq!(uid.len(), 3);
    assert_eq!(uid[0], "0");
    assert_ne!(uid[1], "0");
    assert_eq!(uid[2], "1");
    let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap();
    for path in ["/etc", "/tmp", "/run", "/var/log"] {
        assert!(
            mounts
                .lines()
                .any(|line| line.split_whitespace().nth(4) == Some(path)
                    && line.contains(" - tmpfs "))
        );
    }
    let locker = std::env::var_os("BD_SWAYLOCK_BINARY").unwrap();
    let (mut display, mut server) = Server::new(640, 480).unwrap();
    server.register_lock_global();
    let (left, right) = UnixStream::pair().unwrap();
    server.insert_locker(left).unwrap();
    let fd: OwnedFd = right.into();
    let mut child = Command::new(locker)
        .env_clear()
        .env("WAYLAND_SOCKET", "0")
        .env("HOME", "/tmp")
        .env("XDG_RUNTIME_DIR", "/run/fixture")
        .env("LC_ALL", "C")
        .env("FONTCONFIG_FILE", "/etc/fonts.conf")
        .args([
            "--config",
            "/dev/null",
            "--color",
            "101217",
            "--ignore-empty-password",
        ])
        .stdin(Stdio::from(fd))
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();

    let step = |display: &mut smithay::reexports::wayland_server::Display<Server>,
                server: &mut Server| {
        display.dispatch_clients(server).unwrap();
        if server.lock.awaiting_presentation() {
            server.lock_presented();
        }
        server.refresh();
        display.flush_clients().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    };
    let wait_for = |display: &mut smithay::reexports::wayland_server::Display<Server>,
                    server: &mut Server,
                    check: &dyn Fn(&Server) -> bool,
                    ms: u64| {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            step(display, server);
            if check(server) {
                return true;
            }
        }
        false
    };
    let ready = wait_for(
        &mut display,
        &mut server,
        &|s| s.lock.surface().is_some(),
        5000,
    );
    if !ready {
        let _ = child.kill();
        let _ = child.wait();
        panic!("real swaylock failed to map a valid lock surface");
    }
    let keyboard = server.seat.get_keyboard().unwrap();
    let type_keys = |keys: &[u32],
                     display: &mut smithay::reexports::wayland_server::Display<Server>,
                     server: &mut Server| {
        for &key in keys {
            for state in [KeyState::Pressed, KeyState::Released] {
                keyboard.input::<(), _>(
                    server,
                    Keycode::from(key + 8),
                    state,
                    SERIAL_COUNTER.next_serial(),
                    0,
                    |_, _, _| FilterResult::Forward,
                );
                step(display, server);
            }
        }
    };
    // Incorrect synthetic password "bad", then return. The real PAM module
    // must refuse it: the compositor does not accept a timed unlock.
    type_keys(&[48, 30, 32, 28], &mut display, &mut server);
    let wrong_unlocked = wait_for(&mut display, &mut server, &|s| !s.lock.active(), 1500);
    if wrong_unlocked {
        let _ = child.kill();
        let _ = child.wait();
        panic!("wrong synthetic password unlocked");
    }
    // Correct synthetic password "dragon" (nothing from the actual machine).
    type_keys(&[32, 19, 30, 34, 24, 49, 28], &mut display, &mut server);
    let correct = wait_for(&mut display, &mut server, &|s| !s.lock.active(), 5000);
    if !correct {
        let _ = child.kill();
        let _ = child.wait();
        panic!("correct synthetic password did not unlock");
    }
    let end = Instant::now() + Duration::from_secs(2);
    while child.try_wait().unwrap().is_none() && Instant::now() < end {
        step(&mut display, &mut server);
    }
    if child.try_wait().unwrap().is_none() {
        let _ = child.kill();
    }
    assert!(child.wait().unwrap().success());
    println!("PASS real swaylock + isolated pam_unix: incorrect refused, correct unlock");
}
