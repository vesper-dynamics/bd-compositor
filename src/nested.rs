//! Winit nested host. No automatic process spawning, DRM, desktop replacement,
//! or global environment mutation. Smithay MIT example API pattern adapted.
use crate::{
    launch::{Children, LaunchConfig},
    server::Server,
};
use smithay::{
    backend::{
        renderer::gles::GlesRenderer,
        winit::{self, WinitEvent},
    },
    input::pointer::CursorImageStatus,
    reexports::{
        wayland_server::ListeningSocket,
        winit::{dpi::LogicalSize, platform::pump_events::PumpStatus, window::WindowAttributes},
    },
    utils::{IsAlive, Rectangle, Transform},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Run a nested Wayland compositor in its own ordinary host window and socket.
/// Clients must be launched explicitly with the printed WAYLAND_DISPLAY.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    run_with(LaunchConfig::default())
}

/// Run the nested backend with explicitly configured shortcut programs.
pub fn run_with(config: LaunchConfig) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(profile) = &config.input_profile {
        profile.validate_nested()?;
    }
    let interrupted = Arc::new(AtomicBool::new(false));
    for signal in [
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGHUP,
    ] {
        signal_hook::flag::register(signal, interrupted.clone())?;
    }
    let (mut backend, mut events) = winit::init_from_attributes::<GlesRenderer>(
        WindowAttributes::default()
            .with_title("Baby Dragon nested compositor")
            .with_inner_size(LogicalSize::new(1280, 800)),
    )?;
    let initial = backend.window_size();
    let (mut display, mut server) = Server::new(initial.w, initial.h)?;
    if let Some(profile) = &config.input_profile {
        profile.apply_keyboard(&mut server)?;
    }
    server.set_nested_scale(config.nested_scale.unwrap_or_default());
    server.enable_dmabuf(backend.renderer());
    if config.screencopy {
        server.enable_screencopy();
    }
    server.launch_config = config;
    let mut xevents: Option<crate::xwayland::XEvents> =
        crate::xwayland::start(&mut display, &mut server)?;
    let listener = ListeningSocket::bind_auto("bd-dragon", 1..32)?;
    println!(
        "Nested compositor ready. WAYLAND_DISPLAY={}",
        listener
            .socket_name()
            .and_then(|name| name.to_str())
            .unwrap_or("unknown")
    );
    println!("No clients are started automatically. Close this host window to stop.");
    let mut control = if server.launch_config.has_shell() {
        Some(crate::control::Control::new()?)
    } else {
        None
    };
    let mut shell_child =
        if let (Some(control), Some(socket)) = (control.as_ref(), listener.socket_name()) {
            server
                .launch_config
                .start_shell(socket, control, server.x11.display.as_deref())?
        } else {
            None
        };
    let mut shell_restart =
        crate::shell_restart::ShellRestart::new(server.launch_config.media_keys);
    let mut bridge = crate::bridge::Bridge::new();
    let start = Instant::now();
    let mut last_client_frame = Instant::now();
    let mut children = Children::default();
    let mut last_cursor = None;
    backend.window().request_redraw();
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        while !interrupted.load(Ordering::Relaxed) {
            let mut redraw = false;
            let mut closing = false;
            let size = backend.window_size();
            if matches!(
                events.dispatch_new_events(|event| match event {
                    WinitEvent::Resized { size, .. } => server.resize((size.w, size.h).into()),
                    WinitEvent::Input(event) => server.input(event, (size.w, size.h).into()),
                    WinitEvent::Focus(false) => {
                        server.media_keys.clear();
                        server.overview_requested = false;
                        server.launcher_requested = false;
                        server.cancel_data_drag(start.elapsed().as_millis() as u32);
                    }
                    WinitEvent::Redraw => redraw = true,
                    WinitEvent::CloseRequested => closing = true,
                    _ => {}
                }),
                PumpStatus::Exit(_)
            ) || closing
            {
                break;
            }
            while let Some(stream) = listener.accept()? {
                server.insert_client(stream)?;
            }
            display.dispatch_clients(&mut server)?;
            crate::xwayland::dispatch(&mut xevents, &mut server)?;
            server.validate_imports(backend.renderer());
            server.refresh();
            server.capture_pending(backend.renderer());
            children.reap();
            if let Some(socket) = listener.socket_name() {
                shell_restart.tick(
                    &mut shell_child,
                    &mut server,
                    control.as_ref(),
                    socket,
                    true,
                    false,
                );
            }
            if let Some(control) = control.as_mut() {
                control.pump(&mut server);
            }
            bridge.pump(
                &server,
                shell_restart.describe(&shell_child),
                shell_restart.restarts,
            );
            if let Some(kind) = server.pending_launch.take()
                && let Some(socket) = listener.socket_name()
            {
                children.handle(&mut server, socket, kind);
            }
            let cursor = match &server.cursor {
                CursorImageStatus::Surface(surface) if !surface.alive() => {
                    CursorImageStatus::default_named()
                }
                status => status.clone(),
            };
            if last_cursor.as_ref() != Some(&cursor) {
                match &cursor {
                    CursorImageStatus::Named(icon) => {
                        backend.window().set_cursor(*icon);
                        backend.window().set_cursor_visible(true);
                    }
                    CursorImageStatus::Hidden | CursorImageStatus::Surface(_) => {
                        backend.window().set_cursor_visible(false)
                    }
                }
                last_cursor = Some(cursor.clone());
            }
            let size = backend.window_size();
            if redraw && size.w > 0 && size.h > 0 {
                let damage = Rectangle::from_size(size);
                {
                    let (renderer, mut framebuffer) = backend.bind()?;
                    let _ = crate::scene::render(
                        &server,
                        renderer,
                        &mut framebuffer,
                        size,
                        crate::scene::SceneOptions {
                            transform: Transform::Flipped180,
                            cursor: &cursor,
                            draw_named_cursor: false,
                            draw_drag_icon: true,
                        },
                    )?;
                }
                display.flush_clients()?;
                backend.submit(Some(&[damage]))?;
                backend.window().request_redraw();
            }
            // wl_surface.frame is a drawing opportunity, not presentation feedback.
            // A nested application's frame loop must not stall when the outer
            // Winit window's redraw event is parked. Pace mapped nested clients
            // on a bounded clock independently of the host EGL submission.
            if last_client_frame.elapsed() >= Duration::from_millis(16) {
                last_client_frame = Instant::now();
                let time = start.elapsed();
                crate::scene::frame_callbacks(&server, time, Duration::from_millis(16));
                backend.window().request_redraw();
            }
            display.flush_clients()?;
            if !redraw {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        Ok(())
    })();
    if let Some(mut child) = shell_child {
        let _ = child.kill();
        let _ = child.wait();
    }
    children.stop();
    drop(xevents);
    result
}
