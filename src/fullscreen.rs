//! Fullscreen owns the complete output. Shell layers that normally reserve
//! space are ephemeral overlays here; their normal layer geometry and the
//! work area never change. Edge motion reveals only the touched edge, while
//! a deliberate shell popover stays visible until the normal close path.
use crate::server::Server;
use smithay::{
    backend::renderer::utils::with_renderer_surface_state,
    desktop::{LayerMap, LayerSurface, layer_map_for_output},
    utils::{Logical, Point, Rectangle},
    wayland::shell::wlr_layer::{Anchor, Layer},
};

const EDGE_TRIGGER: f64 = 3.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RevealedEdges(u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Top = 1,
    Bottom = 2,
    Left = 4,
    Right = 8,
}
impl RevealedEdges {
    fn contains(self, edge: Edge) -> bool {
        self.0 & edge as u8 != 0
    }
    fn insert(&mut self, edge: Edge) {
        self.0 |= edge as u8;
    }
}
fn edge(anchor: Anchor) -> Option<Edge> {
    // A panel can stretch across the orthogonal axis; neither opposite edge
    // pair is itself a meaningful edge for the reveal.
    if anchor.contains(Anchor::TOP) && !anchor.contains(Anchor::BOTTOM) {
        Some(Edge::Top)
    } else if anchor.contains(Anchor::BOTTOM) && !anchor.contains(Anchor::TOP) {
        Some(Edge::Bottom)
    } else if anchor.contains(Anchor::LEFT) && !anchor.contains(Anchor::RIGHT) {
        Some(Edge::Left)
    } else if anchor.contains(Anchor::RIGHT) && !anchor.contains(Anchor::LEFT) {
        Some(Edge::Right)
    } else {
        None
    }
}
fn touches_edge(edge: Edge, point: Point<f64, Logical>, output: Rectangle<i32, Logical>) -> bool {
    let output = output.to_f64();
    output.contains(point)
        && match edge {
            Edge::Top => point.y < output.loc.y + EDGE_TRIGGER,
            Edge::Bottom => point.y >= output.loc.y + output.size.h - EDGE_TRIGGER,
            Edge::Left => point.x < output.loc.x + EDGE_TRIGGER,
            Edge::Right => point.x >= output.loc.x + output.size.w - EDGE_TRIGGER,
        }
}
fn within_edge_corridor(
    edge: Edge,
    point: Point<f64, Logical>,
    geometry: Rectangle<i32, Logical>,
    output: Rectangle<i32, Logical>,
) -> bool {
    let geometry = geometry.to_f64();
    let output = output.to_f64();
    // Include the gap between the screen edge and an inset island. After
    // reveal, keep it available while the pointer travels into the panel.
    output.contains(point)
        && match edge {
            Edge::Top => point.y < geometry.loc.y + geometry.size.h,
            Edge::Bottom => point.y >= geometry.loc.y,
            Edge::Left => point.x < geometry.loc.x + geometry.size.w,
            Edge::Right => point.x >= geometry.loc.x,
        }
}

pub(crate) fn shell_popover(namespace: &str) -> bool {
    matches!(
        namespace,
        "org.babydragon.status"
            | "org.babydragon.calendar"
            | "org.babydragon.notifications"
            | "org.babydragon.launcher"
            | "org.babydragon.tray"
            | "org.babydragon.task-menu"
            | "org.babydragon.activity-pill"
            | "org.babydragon.overview"
    )
}
pub(crate) fn shell_anchor(namespace: &str) -> bool {
    matches!(
        namespace,
        "org.babydragon.panel" | "org.babydragon.information"
    )
}
fn mapped(layer: &LayerSurface) -> bool {
    with_renderer_surface_state(layer.wl_surface(), |state| state.buffer().is_some())
        .unwrap_or(false)
}

impl Server {
    /// Update only on actual pointer motion, never simply because an app
    /// entered fullscreen. Locked/confined interaction cannot reveal a bar.
    pub(crate) fn update_fullscreen_edges(&mut self, point: Point<f64, Logical>) {
        let mut next = RevealedEdges::default();
        if !self.lock.active()
            && self.fullscreen_window().is_some()
            && !self.pointer_locked()
            && !self.seat.get_pointer().is_some_and(|p| p.is_grabbed())
            && let Some(output) = self.logical_output_geometry()
        {
            let map = layer_map_for_output(&self.output);
            for layer in map.layers().filter(|layer| shell_anchor(layer.namespace())) {
                if let Some(edge) = edge(layer.cached_state().anchor)
                    && let Some(geometry) = map.layer_geometry(layer)
                    && (touches_edge(edge, point, output)
                        || (self.fullscreen_edges.contains(edge)
                            && within_edge_corridor(edge, point, geometry, output)))
                {
                    next.insert(edge);
                }
            }
        }
        self.fullscreen_edges = next;
    }

    /// Shared scene, input and keyboard-focus policy. Names are UI hints,
    /// not authority to access a privileged service or to bypass locking.
    pub(crate) fn fullscreen_layer_visible(&self, layer: &LayerSurface, map: &LayerMap) -> bool {
        if layer.layer() == Layer::Overlay || shell_popover(layer.namespace()) {
            return true;
        }
        if !shell_anchor(layer.namespace()) {
            return false;
        }
        let Some(anchor_edge) = edge(layer.cached_state().anchor) else {
            return false;
        };
        if self.fullscreen_edges.contains(anchor_edge) && !self.pointer_locked() {
            return true;
        }
        // Keep the opening anchor visible while its popover is open; moving
        // the pointer from the anchor into the popover should not flicker.
        map.layers().any(|other| {
            shell_popover(other.namespace())
                && mapped(other)
                && edge(other.cached_state().anchor) == Some(anchor_edge)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reveal_only_at_edge_then_remain_through_inset() {
        let out = Rectangle::from_size((1280, 800).into());
        let panel = Rectangle::new((12, 6).into(), (1256, 40).into());
        assert_eq!(
            edge(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT),
            Some(Edge::Top)
        );
        assert_eq!(
            edge(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT),
            Some(Edge::Left)
        );
        assert!(touches_edge(Edge::Top, (500., 1.).into(), out));
        assert!(!touches_edge(Edge::Top, (500., 25.).into(), out));
        assert!(!touches_edge(Edge::Bottom, (500., 1.).into(), out));
        assert!(within_edge_corridor(
            Edge::Top,
            (500., 4.).into(),
            panel,
            out
        ));
        assert!(within_edge_corridor(
            Edge::Top,
            (500., 45.).into(),
            panel,
            out
        ));
        assert!(!within_edge_corridor(
            Edge::Top,
            (500., 46.).into(),
            panel,
            out
        ));
    }
}
