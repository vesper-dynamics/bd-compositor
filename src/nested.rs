//! Winit nested host. No automatic process spawning, DRM, desktop replacement,
//! or global environment mutation. Smithay MIT example API pattern adapted.
use crate::server::Server;
use smithay::{
    backend::{
        renderer::{
            Color32F, Frame, Renderer, element::AsRenderElements, gles::GlesRenderer,
            utils::draw_render_elements,
        },
        winit::{self, WinitEvent},
    },
    desktop::layer_map_for_output,
    reexports::{
        wayland_server::ListeningSocket,
        winit::{dpi::LogicalSize, platform::pump_events::PumpStatus, window::WindowAttributes},
    },
    utils::{Rectangle, Transform},
};
use std::time::{Duration, Instant};

/// Run a nested Wayland compositor in its own ordinary host window and socket.
/// Clients must be launched explicitly with the printed WAYLAND_DISPLAY.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let (mut backend, mut events) = winit::init_from_attributes::<GlesRenderer>(
        WindowAttributes::default()
            .with_title("Baby Dragon nested compositor")
            .with_inner_size(LogicalSize::new(1280, 800)),
    )?;
    let initial = backend.window_size();
    let (mut display, mut server) = Server::new(initial.w, initial.h)?;
    server.enable_dmabuf(backend.renderer());
    let listener = ListeningSocket::bind_auto("bd-dragon", 1..32)?;
    println!(
        "Nested compositor ready. WAYLAND_DISPLAY={}",
        listener
            .socket_name()
            .and_then(|name| name.to_str())
            .unwrap_or("unknown")
    );
    println!("No clients are started automatically. Close this host window to stop.");
    let start = Instant::now();
    loop {
        let size = backend.window_size();
        if matches!(
            events.dispatch_new_events(|event| match event {
                WinitEvent::Resized { size, .. } => server.resize((size.w, size.h).into()),
                WinitEvent::Input(event) => server.input(event, (size.w, size.h).into()),
                _ => {}
            }),
            PumpStatus::Exit(_)
        ) {
            break;
        }
        while let Some(stream) = listener.accept()? {
            server.insert_client(stream)?;
        }
        display.dispatch_clients(&mut server)?;
        server.validate_imports(backend.renderer());
        server.refresh();
        let size = backend.window_size();
        if size.w > 0 && size.h > 0 {
            let damage = Rectangle::from_size(size);
            {
                let (renderer, mut framebuffer) = backend.bind()?;
                let elements = if let Some(window) = server.fullscreen_window() {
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
                let mut frame = renderer.render(&mut framebuffer, size, Transform::Flipped180)?;
                frame.clear(Color32F::new(0.07, 0.06, 0.09, 1.0), &[damage])?;
                draw_render_elements(&mut frame, 1.0, &elements, &[damage])?;
                let _ = frame.finish()?;
            }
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
            display.flush_clients()?;
            backend.submit(Some(&[damage]))?;
        } else {
            display.flush_clients()?;
            std::thread::sleep(Duration::from_millis(16));
        }
    }
    Ok(())
}
