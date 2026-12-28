//! Shared scene rendering and frame callbacks for nested and native scanout.
use crate::server::Server;
use smithay::{
    backend::renderer::{
        Color32F, Frame, Renderer,
        element::{AsRenderElements, Kind, surface::render_elements_from_surface_tree},
        gles::{GlesRenderer, GlesTarget},
        sync::SyncPoint,
        utils::draw_render_elements,
    },
    desktop::{layer_map_for_output, utils::send_frames_surface_tree},
    input::pointer::{CursorImageStatus, CursorImageSurfaceData},
    utils::{IsAlive, Physical, Rectangle, Size, Transform},
    wayland::compositor::with_states,
};
use std::time::Duration;

pub(crate) struct SceneOptions<'a> {
    pub transform: Transform,
    pub cursor: &'a CursorImageStatus,
    pub draw_named_cursor: bool,
    pub draw_drag_icon: bool,
}

pub(crate) fn render(
    server: &Server,
    renderer: &mut GlesRenderer,
    framebuffer: &mut GlesTarget<'_>,
    size: Size<i32, Physical>,
    options: SceneOptions<'_>,
) -> Result<SyncPoint, Box<dyn std::error::Error>> {
    let SceneOptions {
        transform,
        cursor,
        draw_named_cursor,
        draw_drag_icon,
    } = options;
    let damage = Rectangle::from_size(size);
    if server.lock.active() {
        let elements: Vec<
            smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement<GlesRenderer>,
        > = server
            .lock
            .surface()
            .map(|surface| {
                render_elements_from_surface_tree(
                    renderer,
                    surface,
                    (0, 0),
                    1.0,
                    1.0,
                    Kind::Unspecified,
                )
            })
            .unwrap_or_default();
        let mut frame = renderer.render(framebuffer, size, transform)?;
        frame.clear(Color32F::new(0., 0., 0., 1.), &[damage])?;
        draw_render_elements(&mut frame, 1.0, &elements, &[damage])?;
        return Ok(frame.finish()?);
    }
    let mut elements = if let Some(window) = server.fullscreen_window() {
        let origin =
            server.space.element_location(&window).unwrap_or_default() - window.geometry().loc;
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
    if draw_drag_icon
        && let Some(drag) = &server.data_drag
        && let Some(icon) = drag.icon.as_ref().filter(|icon| icon.alive())
        && let Some(pointer) = server.seat.get_pointer()
    {
        let location =
            (pointer.current_location() + drag.offset.to_f64()).to_physical_precise_round(1.0);
        let icon_elements =
            render_elements_from_surface_tree(renderer, icon, location, 1.0, 1.0, Kind::Cursor);
        elements.splice(0..0, icon_elements);
    }
    if let CursorImageStatus::Surface(surface) = cursor
        && let Some(pointer) = server.seat.get_pointer()
    {
        let hotspot = with_states(surface, |states| {
            states
                .data_map
                .get::<CursorImageSurfaceData>()
                .map(|data| data.lock().unwrap().hotspot)
                .unwrap_or_default()
        });
        let location =
            (pointer.current_location() - hotspot.to_f64()).to_physical_precise_round(1.0);
        let cursor_elements =
            render_elements_from_surface_tree(renderer, surface, location, 1.0, 1.0, Kind::Cursor);
        elements.splice(0..0, cursor_elements);
    }
    let mut frame = renderer.render(framebuffer, size, transform)?;
    frame.clear(Color32F::new(0.07, 0.06, 0.09, 1.0), &[damage])?;
    draw_render_elements(&mut frame, 1.0, &elements, &[damage])?;
    if draw_named_cursor
        && matches!(cursor, CursorImageStatus::Named(_))
        && let Some(pointer) = server.seat.get_pointer()
    {
        let p = pointer.current_location().to_i32_round();
        // High-contrast fallback pointer; client cursor surfaces retain their hotspots.
        let outline = Rectangle::new(p.to_physical(1), (9, 15).into());
        let inset = Rectangle::new(
            (p + smithay::utils::Point::from((1, 1))).to_physical(1),
            (5, 10).into(),
        );
        if let Some(rect) = outline.intersection(damage) {
            frame.clear(Color32F::new(0., 0., 0., 1.), &[rect])?;
        }
        if let Some(rect) = inset.intersection(damage) {
            frame.clear(Color32F::new(1., 1., 1., 1.), &[rect])?;
        }
    }
    Ok(frame.finish()?)
}

pub(crate) fn frame_callbacks(server: &Server, time: Duration, interval: Duration) {
    if server.lock.active() {
        if let Some(surface) = server.lock.surface() {
            send_frames_surface_tree(surface, &server.output, time, Some(interval), |_, _| {
                Some(server.output.clone())
            });
        }
        return;
    }
    let cursor_surface = match &server.cursor {
        CursorImageStatus::Surface(surface) => Some(surface),
        _ => None,
    };
    for surface in [
        cursor_surface,
        server
            .data_drag
            .as_ref()
            .and_then(|drag| drag.icon.as_ref()),
    ]
    .into_iter()
    .flatten()
    .filter(|surface| surface.alive())
    {
        send_frames_surface_tree(surface, &server.output, time, Some(interval), |_, _| {
            Some(server.output.clone())
        });
    }
    for window in server.space.elements() {
        window.send_frame(&server.output, time, Some(interval), |_, _| {
            Some(server.output.clone())
        });
    }
    for layer in layer_map_for_output(&server.output).layers() {
        layer.send_frame(&server.output, time, Some(interval), |_, _| {
            Some(server.output.clone())
        });
    }
}
