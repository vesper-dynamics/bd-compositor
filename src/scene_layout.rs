//! Shared front-to-back logical scene order. Smithay's
//! Space::render_elements_for_output uses a layer bbox rather than its arranged
//! geometry; use LayerMap's actual location for rendering, as input already does.
use crate::server::Server;
use smithay::{
    desktop::{
        LayerSurface, Window, layer_map_for_output,
        space::{RenderZindex, SpaceElement},
    },
    utils::{Logical, Point},
    wayland::shell::wlr_layer::Layer,
};

pub(crate) enum SceneRoot {
    Window(Window),
    Layer(LayerSurface),
}
pub(crate) struct PlacedRoot {
    pub(crate) root: SceneRoot,
    pub(crate) origin: Point<i32, Logical>,
}
impl PlacedRoot {
    fn window(server: &Server, window: &Window) -> Option<Self> {
        let location = server.space.element_location(window)?;
        Some(Self {
            root: SceneRoot::Window(window.clone()),
            origin: difference(location, window.geometry().loc),
        })
    }
    fn layer(layer: &LayerSurface, geometry: smithay::utils::Rectangle<i32, Logical>) -> Self {
        Self {
            root: SceneRoot::Layer(layer.clone()),
            origin: difference(geometry.loc, layer.bbox().loc),
        }
    }
    fn z_index(&self) -> u8 {
        match &self.root {
            SceneRoot::Window(window) => window.z_index(),
            SceneRoot::Layer(layer) => match layer.layer() {
                Layer::Background => RenderZindex::Background as u8,
                Layer::Bottom => RenderZindex::Bottom as u8,
                Layer::Top => RenderZindex::Top as u8,
                Layer::Overlay => RenderZindex::Overlay as u8,
            },
        }
    }
}
fn difference(a: Point<i32, Logical>, b: Point<i32, Logical>) -> Point<i32, Logical> {
    (a.x.saturating_sub(b.x), a.y.saturating_sub(b.y)).into()
}

pub(crate) fn roots(server: &Server) -> Vec<PlacedRoot> {
    let fullscreen = server.fullscreen_window();
    let mut roots = Vec::new();
    if let Some(fullscreen) = &fullscreen {
        roots.extend(
            server
                .fullscreen_scene_windows(fullscreen)
                .iter()
                .filter_map(|window| PlacedRoot::window(server, window)),
        );
    } else {
        roots.extend(
            server
                .space
                .elements()
                .rev()
                .filter_map(|window| PlacedRoot::window(server, window)),
        );
    }
    let map = layer_map_for_output(&server.output);
    for layer in map.layers().rev() {
        // Explicit fullscreen policy: hide normal panels, but edge-revealed
        // shell anchors and their open popovers remain above the app.
        if fullscreen.is_some() && !server.fullscreen_layer_visible(layer, &map) {
            continue;
        }
        if let Some(geometry) = map.layer_geometry(layer) {
            roots.push(PlacedRoot::layer(layer, geometry));
        }
    }
    roots.sort_by_key(|root| std::cmp::Reverse(root.z_index()));
    roots
}
