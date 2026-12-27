//! Winit nested host. No automatic process spawning, DRM, desktop replacement,
//! or global environment mutation. Smithay MIT example API pattern adapted.
use crate::{
    launch::{Children, LaunchConfig},
    server::Server,
};
use smithay::{
    backend::{
        renderer::{
            Color32F, Frame, Renderer,
            element::{AsRenderElements, Kind, surface::render_elements_from_surface_tree},
            gles::GlesRenderer,
            utils::draw_render_elements,
        },
        winit::{self, WinitEvent},
    },
    desktop::layer_map_for_output,
    input::pointer::{CursorImageStatus, CursorImageSurfaceData},
    reexports::{
        wayland_server::ListeningSocket,
        winit::{dpi::LogicalSize, platform::pump_events::PumpStatus, window::WindowAttributes},
    },
    utils::{IsAlive, Rectangle, Transform},
    wayland::compositor::with_states,
};
use std::time::{Duration, Instant};

/// Run a nested Wayland compositor in its own ordinary host window and socket.
/// Clients must be launched explicitly with the printed WAYLAND_DISPLAY.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    run_with(LaunchConfig::default())
}

/// Run the nested backend with explicitly configured shortcut programs.
pub fn run_with(config: LaunchConfig) -> Result<(), Box<dyn std::error::Error>> {
    let (mut backend, mut events) = winit::init_from_attributes::<GlesRenderer>(
        WindowAttributes::default()
            .with_title("Baby Dragon nested compositor")
            .with_inner_size(LogicalSize::new(1280, 800)),
    )?;
    let initial = backend.window_size();
    let (mut display, mut server) = Server::new(initial.w, initial.h)?;
    server.enable_dmabuf(backend.renderer());
    server.launch_config = config;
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
            server.launch_config.start_shell(socket, control)?
        } else {
            None
        };
    let start = Instant::now();
    let mut last_client_frame = Instant::now();
    let mut children = Children::default();
    let mut last_cursor = None;
    backend.window().request_redraw();
    loop {
        let mut redraw = false;
        let mut closing = false;
        let size = backend.window_size();
        if matches!(
            events.dispatch_new_events(|event| match event {
                WinitEvent::Resized { size, .. } => server.resize((size.w, size.h).into()),
                WinitEvent::Input(event) => server.input(event, (size.w, size.h).into()),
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
        server.validate_imports(backend.renderer());
        server.refresh();
        children.reap();
        if let Some(child) = shell_child.as_mut()
            && !matches!(child.try_wait(), Ok(None))
        {
            shell_child = None;
            control = None;
        }
        if let Some(control) = control.as_mut() {
            control.pump(&mut server);
        }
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
                let mut elements = if let Some(window) = server.fullscreen_window() {
                    let origin = server.space.element_location(&window).unwrap_or_default()
                        - window.geometry().loc;
                    window.render_elements(
                        renderer,
                        origin.to_physical_precise_round(1.0),
                        1.0.into(),
                        1.0,
                    )
                } else {
                    server
                        .space
                        .render_elements_for_output(renderer, &server.output, 1.0)?
                };
                if let CursorImageStatus::Surface(surface) = &cursor
                    && let Some(pointer) = server.seat.get_pointer()
                {
                    let hotspot = with_states(surface, |states| {
                        states
                            .data_map
                            .get::<CursorImageSurfaceData>()
                            .map(|data| data.lock().unwrap().hotspot)
                            .unwrap_or_default()
                    });
                    let location = (pointer.current_location() - hotspot.to_f64())
                        .to_physical_precise_round(1.0);
                    let cursor_elements = render_elements_from_surface_tree(
                        renderer,
                        surface,
                        location,
                        1.0,
                        1.0,
                        Kind::Cursor,
                    );
                    elements.splice(0..0, cursor_elements);
                }
                let mut frame = renderer.render(&mut framebuffer, size, Transform::Flipped180)?;
                frame.clear(Color32F::new(0.07, 0.06, 0.09, 1.0), &[damage])?;
                draw_render_elements(&mut frame, 1.0, &elements, &[damage])?;
                let _ = frame.finish()?;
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
            for window in server.space.elements() {
                window.send_frame(
                    &server.output,
                    time,
                    Some(Duration::from_millis(16)),
                    |_, _| Some(server.output.clone()),
                );
            }
            for layer in layer_map_for_output(&server.output).layers() {
                layer.send_frame(
                    &server.output,
                    time,
                    Some(Duration::from_millis(16)),
                    |_, _| Some(server.output.clone()),
                );
            }
            backend.window().request_redraw();
        }
        display.flush_clients()?;
        if !redraw {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    Ok(())
}
