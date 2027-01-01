//! Ephemeral shell-edge visibility. Fullscreen owns the complete output;
//! non-reserving Split anchors also dodge ordinary windows that cover an
//! actual capsule. Reveal never changes layer geometry or reserved work area.
use crate::server::Server;
use smithay::{
    backend::renderer::utils::with_renderer_surface_state,
    desktop::{LayerMap, LayerSurface, layer_map_for_output},
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{IsAlive, Logical, Point, Rectangle},
    wayland::{
        compositor::{RectangleKind, RegionAttributes, SurfaceAttributes, with_states},
        shell::wlr_layer::{Anchor, ExclusiveZone, Layer},
    },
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

impl Server {
    /// Where this client's own shell popover is. A window it opens from there
    /// takes that place, and may be pulled out of it while the button is held.
    pub(crate) fn own_popover(
        &self,
        surface: &WlSurface,
    ) -> Option<(WlSurface, Point<i32, Logical>)> {
        let client = surface.client()?;
        let map = layer_map_for_output(&self.output);
        map.layers()
            .find(|layer| {
                shell_popover(layer.namespace())
                    && layer.wl_surface().client().as_ref() == Some(&client)
            })
            .and_then(|layer| Some((layer.wl_surface().clone(), map.layer_geometry(layer)?.loc)))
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
/// Shell popovers that close themselves once they lose the keyboard.
pub(crate) fn leaves_by_itself(namespace: &str) -> bool {
    matches!(
        namespace,
        "org.babydragon.status"
            | "org.babydragon.calendar"
            | "org.babydragon.notifications"
            | "org.babydragon.launcher"
    )
}
pub(crate) fn shell_anchor(namespace: &str) -> bool {
    matches!(
        namespace,
        "org.babydragon.panel"
            | "org.babydragon.information"
            | "org.babydragon.split-dock"
            | "org.babydragon.split-information"
    )
}
pub(crate) fn shell_dock(namespace: &str) -> bool {
    matches!(
        namespace,
        "org.babydragon.panel" | "org.babydragon.split-dock"
    )
}

fn dodge_anchor(layer: &LayerSurface) -> bool {
    matches!(
        layer.namespace(),
        "org.babydragon.split-dock" | "org.babydragon.split-information"
    ) && !matches!(
        layer.cached_state().exclusive_zone,
        ExclusiveZone::Exclusive(_)
    )
}

/// The transparent gaps of Split's full-width layer are not islands. Test
/// its committed actual input region (including subtraction) against an
/// intersecting client rectangle. Bound complexity for arbitrary clients.
fn region_intersects(region: Option<&RegionAttributes>, query: Rectangle<i32, Logical>) -> bool {
    let Some(region) = region else {
        return true;
    };
    if region.rects.len() > 128 {
        return true;
    }
    let mut uncovered = vec![query];
    for (kind, rect) in region.rects.iter().rev() {
        match kind {
            RectangleKind::Add => {
                if uncovered
                    .iter()
                    .any(|piece| piece.intersection(*rect).is_some())
                {
                    return true;
                }
            }
            RectangleKind::Subtract => {
                uncovered = Rectangle::subtract_rects_many(uncovered, [*rect]);
                if uncovered.is_empty() {
                    return false;
                }
                if uncovered.len() > 256 {
                    return true;
                }
            }
        }
    }
    false
}

fn mapped(layer: &LayerSurface) -> bool {
    with_renderer_surface_state(layer.wl_surface(), |state| state.buffer().is_some())
        .unwrap_or(false)
}

impl Server {
    /// Use mapped committed window geometry, not placement intentions. X11
    /// frame pixels count as normal window geometry; menus/tooltips/override-
    /// redirect windows and layer-shell overlays cannot trigger dodging.
    fn dodge_covered(&self, layer: &LayerSurface, map: &LayerMap) -> bool {
        if !dodge_anchor(layer) || !mapped(layer) {
            return false;
        }
        let Some(geometry) = map.layer_geometry(layer) else {
            return false;
        };
        let origin = geometry.loc - layer.bbox().loc;
        self.space
            .elements()
            .filter(|window| {
                window.alive() && window.x11_surface().is_none_or(crate::x11_frame::ordinary)
            })
            .any(|window| {
                let Some(rect) = self.space.element_geometry(window) else {
                    return false;
                };
                if rect.size.w <= 0 || rect.size.h <= 0 {
                    return false;
                }
                let rect = crate::x11_frame::outer(rect, self.frame_height(window));
                let rect = if let Some(tile) = self.tiled_rect(window) {
                    let Some(rect) = rect.intersection(tile) else {
                        return false;
                    };
                    rect
                } else {
                    rect
                };
                let Some(mut overlap) = rect.intersection(geometry) else {
                    return false;
                };
                overlap.loc -= origin;
                with_states(layer.wl_surface(), |states| {
                    region_intersects(
                        states
                            .cached_state
                            .get::<SurfaceAttributes>()
                            .current()
                            .input_region
                            .as_ref(),
                        overlap,
                    )
                })
            })
    }

    /// Update only on actual pointer motion. Locked/confined interactions
    /// and client/compositor-owned drags cannot reveal an edge.
    pub(crate) fn update_shell_edges(&mut self, point: Point<f64, Logical>) {
        let mut next = RevealedEdges::default();
        let fullscreen = self.fullscreen_window().is_some();
        if !self.lock.active()
            && !self.pointer_locked()
            && self.drag.is_none()
            && self.frame_press.is_none()
            && !self.seat.get_pointer().is_some_and(|p| p.is_grabbed())
            && let Some(output) = self.logical_output_geometry()
        {
            let map = layer_map_for_output(&self.output);
            for layer in map.layers().filter(|layer| shell_anchor(layer.namespace())) {
                if (fullscreen || self.dodge_covered(layer, &map))
                    && let Some(edge) = edge(layer.cached_state().anchor)
                    && let Some(geometry) = map.layer_geometry(layer)
                    && (touches_edge(edge, point, output)
                        || (self.shell_edges.contains(edge)
                            && within_edge_corridor(edge, point, geometry, output)))
                {
                    next.insert(edge);
                }
            }
        }
        self.shell_edges = next;
    }

    /// One visibility policy for scene, pointer hit-testing and keyboard focus.
    /// Names are UI hints, not authority for privileged services.
    pub(crate) fn shell_layer_visible(
        &self,
        layer: &LayerSurface,
        map: &LayerMap,
        fullscreen: bool,
    ) -> bool {
        // Real shell popovers and explicit overlays stay visible in either
        // mode. Non-shell Top/Bottom layers retain the old fullscreen policy.
        if layer.layer() == Layer::Overlay || shell_popover(layer.namespace()) {
            return true;
        }
        if fullscreen && !shell_anchor(layer.namespace()) {
            return false;
        }
        if !fullscreen && !self.dodge_covered(layer, map) {
            return true;
        }
        let Some(anchor_edge) = edge(layer.cached_state().anchor) else {
            return false;
        };
        if self.shell_edges.contains(anchor_edge) && !self.pointer_locked() {
            return true;
        }
        // Keep the opening anchor visible while its related popover is
        // open, including pointer travel through the gap.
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
    fn transparent_gaps_and_ordered_subtraction_do_not_cover_islands() {
        let left = Rectangle::new((10, 0).into(), (100, 40).into());
        let middle = Rectangle::new((500, 0).into(), (160, 40).into());
        let hole = Rectangle::new((545, 0).into(), (50, 40).into());
        let region = RegionAttributes {
            rects: vec![
                (RectangleKind::Add, left),
                (RectangleKind::Add, middle),
                (RectangleKind::Subtract, hole),
            ],
        };
        assert!(!region_intersects(
            Some(&region),
            Rectangle::new((200, 0).into(), (200, 40).into())
        ));
        assert!(!region_intersects(Some(&region), hole));
        assert!(region_intersects(
            Some(&region),
            Rectangle::new((530, 0).into(), (70, 40).into())
        ));
        assert!(!region_intersects(Some(&RegionAttributes::default()), left));
        assert!(region_intersects(None, left));
    }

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
