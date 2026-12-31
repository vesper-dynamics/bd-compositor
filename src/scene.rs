//! Shared scene rendering and frame callbacks for nested and native scanout.
use crate::server::Server;
use smithay::{
    backend::renderer::{
        Color32F, Frame, Renderer,
        element::{
            AsRenderElements, Id, Kind,
            solid::SolidColorRenderElement,
            surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            utils::CropRenderElement,
        },
        gles::{GlesRenderer, GlesTarget},
        sync::SyncPoint,
        utils::draw_render_elements,
    },
    desktop::{PopupManager, layer_map_for_output, utils::send_frames_surface_tree},
    input::pointer::{CursorImageStatus, CursorImageSurfaceData},
    utils::{IsAlive, Logical, Physical, Rectangle, Size, Transform},
    wayland::compositor::with_states,
    wayland::seat::WaylandFocus,
};
use std::time::Duration;

type SurfaceElement = WaylandSurfaceRenderElement<GlesRenderer>;
smithay::render_elements! {
    SceneElement<=GlesRenderer>;
    Surface=CropRenderElement<SurfaceElement>,
    Decoration=SolidColorRenderElement,
}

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
    let scale = server.output.current_scale().fractional_scale();
    if server.lock.active() {
        let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = server
            .lock
            .surface()
            .map(|surface| {
                render_elements_from_surface_tree(
                    renderer,
                    surface,
                    (0, 0),
                    scale,
                    1.0,
                    Kind::Unspecified,
                )
            })
            .unwrap_or_default();
        let mut frame = renderer.render(framebuffer, size, transform)?;
        frame.clear(Color32F::new(0., 0., 0., 1.), &[damage])?;
        draw_render_elements(&mut frame, scale, &elements, &[damage])?;
        return Ok(frame.finish()?);
    }
    let mut elements: Vec<SceneElement> = Vec::new();
    let crop = |elements: Vec<SurfaceElement>, rect: Rectangle<i32, Physical>| {
        elements
            .into_iter()
            .filter_map(move |element| CropRenderElement::from_element(element, scale, rect))
            .map(SceneElement::Surface)
    };
    for placed in crate::scene_layout::roots(server) {
        let location = placed.origin.to_physical_precise_round(scale);
        match placed.root {
            crate::scene_layout::SceneRoot::Window(window) => {
                if let Some(bar) = server.frame_rect(&window) {
                    let active = server.focused_window().as_ref() == Some(&window);
                    let maximized = server.placement(&window)
                        == Some(crate::window_state::Placement::Maximized);
                    let mut solid = |rect: Rectangle<i32, Logical>, color: Color32F| {
                        if let Some(rect) =
                            rect.to_physical_precise_round(scale).intersection(damage)
                        {
                            elements.push(SceneElement::Decoration(SolidColorRenderElement::new(
                                Id::new(),
                                rect,
                                0usize,
                                color,
                                Kind::Unspecified,
                            )));
                        }
                    };
                    for icon in crate::x11_frame::glyphs(bar, maximized) {
                        solid(icon, Color32F::new(0.83, 0.83, 0.87, 1.));
                    }
                    solid(
                        bar,
                        if active {
                            Color32F::new(0.16, 0.15, 0.20, 1.)
                        } else {
                            Color32F::new(0.10, 0.10, 0.13, 1.)
                        },
                    );
                }

                if let Some(tile) = server.tiled_rect(&window)
                    && let Some(root) = window.wl_surface()
                {
                    // Popups remain normal menus/disclosure layers and may
                    // extend outside the tile; only the main surface tree
                    // is clipped, also during configure/commit transitions.
                    if window.x11_surface().is_none() {
                        for (popup, offset) in PopupManager::popups_for_surface(&root) {
                            let offset = (window.geometry().loc + offset - popup.geometry().loc)
                                .to_physical_precise_round(scale);
                            elements.extend(crop(
                                render_elements_from_surface_tree(
                                    renderer,
                                    popup.wl_surface(),
                                    location + offset,
                                    scale,
                                    1.,
                                    Kind::Unspecified,
                                ),
                                damage,
                            ));
                        }
                    }
                    elements.extend(crop(
                        render_elements_from_surface_tree(
                            renderer,
                            &root,
                            location,
                            scale,
                            1.,
                            Kind::Unspecified,
                        ),
                        tile.to_physical_precise_round(scale),
                    ));
                } else {
                    elements.extend(crop(
                        window.render_elements::<SurfaceElement>(
                            renderer,
                            location,
                            scale.into(),
                            1.,
                        ),
                        damage,
                    ));
                }
            }
            crate::scene_layout::SceneRoot::Layer(layer) => elements.extend(crop(
                layer.render_elements::<SurfaceElement>(renderer, location, scale.into(), 1.),
                damage,
            )),
        }
    }
    if draw_drag_icon
        && let Some(drag) = &server.data_drag
        && let Some(icon) = drag.icon.as_ref().filter(|icon| icon.alive())
        && let Some(pointer) = server.seat.get_pointer()
    {
        let location =
            (pointer.current_location() + drag.offset.to_f64()).to_physical_precise_round(scale);
        let icon_elements =
            render_elements_from_surface_tree(renderer, icon, location, scale, 1.0, Kind::Cursor);
        elements.splice(0..0, crop(icon_elements, damage));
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
            (pointer.current_location() - hotspot.to_f64()).to_physical_precise_round(scale);
        let cursor_elements = render_elements_from_surface_tree(
            renderer,
            surface,
            location,
            scale,
            1.0,
            Kind::Cursor,
        );
        elements.splice(0..0, crop(cursor_elements, damage));
    }
    let mut frame = renderer.render(framebuffer, size, transform)?;
    frame.clear(Color32F::new(0.07, 0.06, 0.09, 1.0), &[damage])?;
    draw_render_elements(&mut frame, scale, &elements, &[damage])?;
    if let Some(next) = server.snap_preview
        && let Some(rect) = crate::snap::rectangle(
            next,
            layer_map_for_output(&server.output).non_exclusive_zone(),
        )
        && let Some(rect) = rect.to_physical_precise_round(scale).intersection(damage)
    {
        // A restrained translucent fill and 2 px outline, not a new window.
        frame.draw_solid(
            rect,
            &[Rectangle::from_size(rect.size)],
            Color32F::new(0.12, 0.18, 0.28, 0.30),
        )?;
        let t = 2.min(rect.size.w).min(rect.size.h);
        for border in [
            Rectangle::new(rect.loc, (rect.size.w, t).into()),
            Rectangle::new(
                (rect.loc.x, rect.loc.y + rect.size.h - t).into(),
                (rect.size.w, t).into(),
            ),
            Rectangle::new(rect.loc, (t, rect.size.h).into()),
            Rectangle::new(
                (rect.loc.x + rect.size.w - t, rect.loc.y).into(),
                (t, rect.size.h).into(),
            ),
        ] {
            frame.draw_solid(
                border,
                &[Rectangle::from_size(border.size)],
                Color32F::new(0.42, 0.55, 0.78, 0.9),
            )?;
        }
    }
    if draw_named_cursor
        && matches!(cursor, CursorImageStatus::Named(_))
        && let Some(pointer) = server.seat.get_pointer()
    {
        let p = pointer.current_location();
        // High-contrast fallback pointer; client cursor surfaces retain their hotspots.
        let outline = Rectangle::new(
            p.to_physical_precise_round(scale),
            smithay::utils::Size::<f64, Logical>::from((9., 15.))
                .to_physical(scale)
                .to_i32_round(),
        );
        let inset = Rectangle::new(
            (p + smithay::utils::Point::from((1., 1.))).to_physical_precise_round(scale),
            smithay::utils::Size::<f64, Logical>::from((5., 10.))
                .to_physical(scale)
                .to_i32_round(),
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
