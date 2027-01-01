//! Explicit single-output DRM/KMS backend, restricted to a separate active VT.
mod dev_reload_marker;
mod dmabuf;
mod guard;
mod input_config;
mod locker;
mod modes;
mod refusal;
mod scanout;
mod session;

use crate::{
    control::Control,
    launch::{Children, LaunchConfig},
    server::Server,
};
use scanout::Scanout;
use session::Runtime;
use smithay::{
    backend::{
        drm::DrmEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{UdevBackend, UdevEvent},
    },
    reexports::{calloop::EventLoop, input::Libinput, wayland_server::ListeningSocket},
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Explicit hardware output parameters and optional cooperating shell.
#[derive(Default)]
pub struct Config {
    device: Option<PathBuf>,
    connector: Option<String>,
    output_id: Option<String>,
    launch: LaunchConfig,
    mode: Option<modes::RequestedMode>,
    vrr: bool,
    managed_session: bool,
    polkit_agent: bool,
    secure_locker: bool,
}
impl Config {
    /// Parse native options and literal program arguments without opening devices.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut config = Self::default();
        let mut launch = Vec::new();
        let (pairs, remainder) = args.as_chunks::<2>();
        if !remainder.is_empty() {
            return Err("missing native option value".into());
        }
        for pair in pairs {
            match pair[0].as_str() {
                "--scale" => return Err("output scaling is currently nested-only".into()),
                "--device" if config.device.is_none() && !pair[1].is_empty() => {
                    config.device = Some(pair[1].clone().into())
                }
                "--connector" if config.connector.is_none() && !pair[1].is_empty() => {
                    config.connector = Some(pair[1].clone())
                }
                "--output-id" if config.output_id.is_none() && !pair[1].is_empty() => {
                    config.output_id = Some(pair[1].clone())
                }
                "--mode" if config.mode.is_none() => {
                    config.mode = Some(modes::RequestedMode::parse(&pair[1])?)
                }
                "--vrr" if pair[1] == "on" && !config.vrr => config.vrr = true,
                "--managed-session" if pair[1] == "on" && !config.managed_session => {
                    config.managed_session = true
                }
                "--polkit-agent" if pair[1] == "on" && !config.polkit_agent => {
                    config.polkit_agent = true
                }
                "--secure-lock" if pair[1] == "on" && !config.secure_locker => {
                    config.secure_locker = true
                }
                "--device" | "--connector" | "--output-id" | "--mode" | "--vrr"
                | "--managed-session" | "--polkit-agent" | "--secure-lock" => {
                    return Err("duplicate or empty native output option".into());
                }
                _ => launch.extend_from_slice(pair),
            }
        }
        if config
            .output_id
            .as_deref()
            .is_some_and(|id| !crate::output_topology::valid_id(id))
        {
            return Err("invalid --output-id; use --list-outputs to obtain stable IDs".into());
        }
        if config.output_id.is_some() && (config.device.is_some() || config.connector.is_some()) {
            return Err("--output-id cannot be combined with --device or --connector".into());
        }
        config.launch = LaunchConfig::parse(&launch)?;
        Ok(config)
    }
}

/// Run the experimental DRM backend. Requires an active text VT and libseat.
/// No display manager, system configuration, or host desktop is modified.
pub fn run(mut config: Config) -> Result<(), Box<dyn std::error::Error>> {
    guard::validate(config.managed_session)?;
    if let Some(id) = &config.output_id {
        let inventory = crate::output_topology::Inventory::discover()?;
        let output = inventory
            .connected(id)
            .ok_or("requested stable output ID is not connected")?;
        config.device = Some(PathBuf::from("/dev/dri").join(&output.card));
        config.connector = Some(output.name.clone());
    }
    // Atomic signal flag does not block signals inherited by spawned clients.
    let interrupted = Arc::new(AtomicBool::new(false));
    let reload_shell = Arc::new(AtomicBool::new(false));
    // Only a user-invoked development overlay opts into the reload signal.
    let dev_reload = dev_reload_marker::prepare(&reload_shell)?;
    for signal in [
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGHUP,
    ] {
        signal_hook::flag::register(signal, interrupted.clone())?;
    }
    let mut event_loop: EventLoop<Runtime> = EventLoop::try_new()?;
    let (mut session, notifier) = LibSeatSession::new()?;
    if !session.is_active() {
        return Err("libseat session is not active".into());
    }
    let udev = UdevBackend::new(session.seat())?;
    let (scanout, drm_events) = Scanout::open(
        &mut session,
        &udev,
        config.device.as_deref(),
        config.connector.as_deref(),
        config.mode,
        config.vrr,
    )?;
    let mode = smithay::output::Mode::from(scanout.mode);
    let (mut display, mut server) = Server::with_output(
        mode,
        &scanout.name,
        "DRM display",
        scanout.size_mm,
        &session.seat(),
    )?;
    if let Some(profile) = &config.launch.input_profile {
        profile.apply_keyboard(&mut server)?;
    }
    server.native = true;
    if config.secure_locker {
        if std::path::Path::new("/usr/bin/swaylock").is_file() {
            server.register_lock_global();
            server.locker_available = true;
        } else {
            eprintln!("Secure lock unavailable: install swaylock");
        }
    }
    server.enable_pointer_extensions();
    dmabuf::register(&mut server, &scanout);
    if config.launch.screencopy {
        server.enable_screencopy();
    }
    server.launch_config = config.launch;
    let mut input = Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
    input
        .udev_assign_seat(&session.seat())
        .map_err(|_| "failed to assign libinput seat")?;
    let listener = ListeningSocket::bind_auto("bd-dragon", 1..32)?;
    let socket = listener
        .socket_name()
        .ok_or("Missing native Wayland socket name")?;
    let mut control = if server.launch_config.has_shell() {
        Some(Control::new()?)
    } else {
        None
    };
    let mut shell_child = None;
    let mut shell_restart =
        crate::shell_restart::ShellRestart::new(server.launch_config.media_keys);
    let mut bridge = crate::bridge::Bridge::new();
    let mut polkit_child: Option<std::process::Child> = None;
    let mut locker = locker::Supervisor::default();
    let frame_interval = Duration::from_secs_f64(1000.0 / f64::from(mode.refresh.max(1)));
    let mut runtime = Runtime {
        server,
        scanout,
        input: input.clone(),
        session,
        error: None,
        active: true,
        stop: false,
        start: Instant::now(),
        frame_interval,
        pending_since: None,
        blank_lock_pending: false,
        refusal: Default::default(),
        buttons: Default::default(),
    };
    let handle = event_loop.handle();
    handle.insert_source(notifier, |event, _, state| match event {
        SessionEvent::PauseSession => state.pause(),
        SessionEvent::ActivateSession if !state.active => {
            if let Err(error) = state.resume()
                && !state.screen_refused(error.as_ref())
            {
                state.fail(error);
            }
        }
        _ => {}
    })?;
    let input_token =
        handle.insert_source(LibinputInputBackend::new(input), move |event, _, state| {
            use smithay::backend::input::{ButtonState, InputEvent, PointerButtonEvent};
            if !state.active || !state.session.is_active() {
                return;
            }
            if let InputEvent::DeviceAdded { mut device } = event {
                if let Some(settings) = state
                    .server
                    .launch_config
                    .input_profile
                    .as_ref()
                    .and_then(|p| p.mouse)
                {
                    input_config::apply_mouse(&mut device, settings);
                }
                return;
            }
            if let InputEvent::PointerButton { event } = &event {
                if event.state() == ButtonState::Pressed {
                    state.buttons.insert(event.button_code());
                } else {
                    state.buttons.remove(&event.button_code());
                }
            }
            state.server.input(event, (mode.size.w, mode.size.h).into());
        })?;
    let drm_token = handle.insert_source(drm_events, |event, _, state| {
        if !state.active || !state.session.is_active() {
            return;
        }
        match event {
            DrmEvent::VBlank(crtc) => match state.scanout.presented(crtc) {
                Ok(true) => {
                    state.pending_since = None;
                    // Only the exact submitted black frame's page-flip can
                    // acknowledge the lock; an in-flight ordinary frame cannot.
                    if std::mem::take(&mut state.blank_lock_pending) {
                        state.server.lock_presented();
                    }
                    crate::scene::frame_callbacks(
                        &state.server,
                        state.start.elapsed(),
                        state.frame_interval,
                    );
                }
                Ok(false) => {}
                Err(error) => state.fail(error),
            },
            DrmEvent::Error(error) => state.fail(error),
        }
    })?;
    handle.insert_source(udev, |event, _, state| {
        if !state.active || !state.session.is_active() {
            return;
        }
        match event {
            UdevEvent::Removed { device_id } if device_id == state.scanout.drm.device_id() => {
                state.fail("Active DRM card removed")
            }
            UdevEvent::Changed { device_id } if device_id == state.scanout.drm.device_id() => {
                match state.scanout.connected() {
                    Ok(true) => {}
                    Ok(false) => state.fail("Active display disconnected or changed mode"),
                    Err(error) => state.fail(error),
                }
            }
            _ => {}
        }
    })?;
    let mut children = Children::default();
    let mut xevents: Option<crate::xwayland::XEvents> = None;
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        event_loop.dispatch(Duration::ZERO, &mut runtime)?;
        if runtime.stop
            || !runtime.active
            || !runtime.session.is_active()
            || interrupted.load(Ordering::Relaxed)
        {
            return Err("Native seat became inactive during startup".into());
        }
        // Only advertise readiness and launch the requested shell after a first KMS submission.
        runtime.scanout.draw(&runtime.server)?;
        runtime.pending_since = Some(Instant::now());
        println!(
            "Native compositor: {} {}x{} @ {:.3} Hz; WAYLAND_DISPLAY={}",
            runtime.scanout.name,
            mode.size.w,
            mode.size.h,
            f64::from(mode.refresh) / 1000.0,
            socket.to_string_lossy()
        );
        println!(
            "Ctrl+Alt+Esc exits; Ctrl+Alt+F1..F12 requests VT switching. No clients unless explicitly requested."
        );
        xevents = crate::xwayland::start_or_continue(&mut display, &mut runtime.server);
        event_loop.dispatch(Duration::ZERO, &mut runtime)?;
        if runtime.stop
            || !runtime.active
            || !runtime.session.is_active()
            || interrupted.load(Ordering::Relaxed)
        {
            return Err("Native seat became inactive before shell startup".into());
        }
        if let Some(control) = control.as_ref() {
            shell_child = runtime.server.launch_config.start_shell(
                socket,
                control,
                runtime.server.x11.display.as_deref(),
            )?;
        }
        // Transitional trusted provider, scoped to this native logind session.
        // Never start an agent in nested or test mode, and never pass shell credentials.
        if config.polkit_agent
            && std::path::Path::new("/usr/lib/polkit-kde-authentication-agent-1").is_file()
        {
            match std::process::Command::new("/usr/lib/polkit-kde-authentication-agent-1")
                .env("WAYLAND_DISPLAY", socket)
                .env("QT_QPA_PLATFORM", "wayland")
                .env("XDG_SESSION_TYPE", "wayland")
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_SOCKET")
                .env_remove("BD_CONTROL_SOCKET")
                .env_remove("BD_CONTROL_TOKEN")
                .env_remove("BD_PRIVATE_BUS")
                .spawn()
            {
                Ok(child) => polkit_child = Some(child),
                Err(e) => eprintln!("System authorization agent unavailable: {e}"),
            }
        }
        while !runtime.stop && !runtime.server.native_exit && !interrupted.load(Ordering::Relaxed) {
            event_loop.dispatch(Duration::from_millis(4), &mut runtime)?;
            if runtime.stop || runtime.server.native_exit || interrupted.load(Ordering::Relaxed) {
                break;
            }
            if let Some(vt) = runtime.server.native_vt.take()
                && runtime.active
                && let Err(error) = runtime.session.change_vt(vt)
            {
                eprintln!("VT switch failed: {error}");
            }
            while let Some(stream) = listener.accept()? {
                runtime.server.insert_client(stream)?;
            }
            display.dispatch_clients(&mut runtime.server)?;
            crate::xwayland::dispatch(&mut xevents, &mut runtime.server)?;
            runtime.server.refresh();
            if runtime.server.logout_ready() {
                runtime.server.native_exit = true;
                break;
            }
            children.reap();
            let active = runtime.active && runtime.session.is_active();
            let reload = dev_reload.is_some()
                && active
                && !runtime.server.lock.active()
                && reload_shell.swap(false, Ordering::Relaxed);
            shell_restart.tick(
                &mut shell_child,
                &mut runtime.server,
                control.as_ref(),
                socket,
                active,
                reload,
            );
            if let Some(control) = control.as_mut() {
                control.pump(&mut runtime.server);
            }
            bridge.pump(
                &runtime.server,
                shell_restart.describe(&shell_child),
                shell_restart.restarts,
            );
            if let Some(error) = runtime.refusal.unexplained(Instant::now()) {
                return Err(error.to_owned().into());
            }
            if runtime.active && runtime.session.is_active() {
                locker.tick(&mut runtime.server);
                runtime
                    .server
                    .validate_imports(&mut runtime.scanout.renderer);
                if let Some(kind) = runtime.server.pending_launch.take() {
                    children.handle(&mut runtime.server, socket, kind);
                }
                if !runtime.scanout.pending && !runtime.refusal.waiting() {
                    runtime
                        .server
                        .capture_pending(&mut runtime.scanout.renderer);
                    let blank = runtime.server.lock.awaiting_presentation();
                    match runtime.scanout.draw(&runtime.server) {
                        Ok(()) => {
                            runtime.blank_lock_pending = blank;
                            runtime.pending_since = Some(Instant::now());
                        }
                        Err(error) if runtime.screen_refused(error.as_ref()) => {}
                        Err(error) => return Err(error),
                    }
                } else if runtime
                    .pending_since
                    .is_some_and(|start| start.elapsed() > Duration::from_secs(3))
                {
                    return Err(
                        "No DRM page-flip completion for three seconds; leaving the native session"
                            .into(),
                    );
                }
            } else {
                runtime.server.fail_pending_capture();
            }
            display.flush_clients()?;
        }
        if let Some(error) = runtime.error.take() {
            return Err(error.into());
        }
        Ok(())
    })();
    locker.stop();
    if let Some(mut child) = polkit_child {
        let _ = child.kill();
        let _ = child.wait();
    }
    if let Some(mut child) = shell_child {
        let _ = child.kill();
        let _ = child.wait();
    }
    children.stop();
    drop(xevents);
    // Drop DRM/GBM while the seat notifier still owns the session.
    if !runtime.session.is_active() && runtime.active {
        runtime.pause();
    }
    handle.remove(drm_token);
    handle.remove(input_token);
    drop(runtime);
    drop(event_loop);
    result
}

#[test]
fn native_flags() {
    assert!(
        Config::parse(&[
            "--connector".into(),
            "DP-1".into(),
            "--terminal-program".into(),
            "foot".into()
        ])
        .is_ok()
    );
    assert!(Config::parse(&["--device".into()]).is_err());
    assert!(Config::parse(&["--connector".into(), "".into()]).is_err());
}
