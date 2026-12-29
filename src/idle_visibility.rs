//! Determine whether any inhibiting surface is relevant to the logical
//! single-output scene. Never query the external host window or renderer.
use crate::server::Server;
use smithay::{
    backend::renderer::utils::RendererSurfaceStateUserData,
    desktop::{
        LayerSurface, PopupManager, Window, layer_map_for_output,
        space::{RenderZindex, SpaceElement},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Logical, Point, Rectangle},
    wayland::{
        compositor::{TraversalAction, with_surface_tree_downward},
        seat::WaylandFocus,
        shell::wlr_layer::Layer,
    },
};

const MAX_VISIT: usize = 4096;
const MAX_REGIONS: usize = 1024;
type Position = (i64, i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    x: i64,
    y: i64,
    right: i64,
    bottom: i64,
}
impl Rect {
    fn new(origin: Position, width: i32, height: i32) -> Option<Self> {
        (width > 0 && height > 0).then_some(Self {
            x: origin.0,
            y: origin.1,
            right: origin.0.saturating_add(i64::from(width)),
            bottom: origin.1.saturating_add(i64::from(height)),
        })
    }
    fn intersection(self, other: Self) -> Option<Self> {
        let value = Self {
            x: self.x.max(other.x),
            y: self.y.max(other.y),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        (value.x < value.right && value.y < value.bottom).then_some(value)
    }
    fn subtract(self, other: Self, output: &mut Vec<Self>) {
        let Some(overlap) = self.intersection(other) else {
            output.push(self);
            return;
        };
        for rect in [
            Self {
                bottom: overlap.y,
                ..self
            },
            Self {
                y: overlap.bottom,
                ..self
            },
            Self {
                y: overlap.y,
                bottom: overlap.bottom,
                right: overlap.x,
                ..self
            },
            Self {
                x: overlap.right,
                y: overlap.y,
                bottom: overlap.bottom,
                ..self
            },
        ] {
            if rect.x < rect.right && rect.y < rect.bottom {
                output.push(rect);
            }
        }
    }
}

struct Visibility<'a> {
    targets: Vec<&'a WlSurface>,
    uncovered: Vec<Rect>,
    visited: usize,
    found: bool,
    bounded: bool,
}
impl<'a> Visibility<'a> {
    fn new(targets: Vec<&'a WlSurface>, output: Rect) -> Self {
        Self {
            targets,
            uncovered: vec![output],
            visited: 0,
            found: false,
            bounded: true,
        }
    }
    fn done(&self) -> bool {
        self.found || self.uncovered.is_empty() || !self.bounded
    }
    fn cover(&mut self, opaque: Rect) {
        if self.done() {
            return;
        }
        let mut next = Vec::new();
        for old in self.uncovered.drain(..) {
            old.subtract(opaque, &mut next);
            if next.len() > MAX_REGIONS {
                self.bounded = false;
                break;
            }
        }
        self.uncovered = next;
    }
    fn tree(&mut self, surface: &WlSurface, origin: Position) {
        if self.done() || !surface.alive() {
            return;
        }
        // The same front-to-back tree traversal and SurfaceView offsets used
        // by Smithay's render elements, including subsurface stacking.
        let this = std::cell::RefCell::new(self);
        with_surface_tree_downward(
            surface,
            origin,
            |_, states, origin| {
                let mut this = this.borrow_mut();
                this.visited += 1;
                if this.visited > MAX_VISIT {
                    this.bounded = false;
                }
                if this.done() {
                    return TraversalAction::SkipChildren;
                }
                let view = states
                    .data_map
                    .get::<RendererSurfaceStateUserData>()
                    .and_then(|data| data.lock().unwrap().view());
                view.map_or(TraversalAction::SkipChildren, |view| {
                    TraversalAction::DoChildren(add(*origin, view.offset))
                })
            },
            |node, states, origin| {
                let mut this = this.borrow_mut();
                if this.done() || !node.alive() {
                    return;
                }
                let Some(data) = states.data_map.get::<RendererSurfaceStateUserData>() else {
                    return;
                };
                let state = data.lock().unwrap();
                let Some(view) = state.view() else {
                    return;
                };
                let position = add(*origin, view.offset);
                let Some(rect) = Rect::new(position, view.dst.w, view.dst.h) else {
                    return;
                };
                if this.targets.contains(&node)
                    && this
                        .uncovered
                        .iter()
                        .any(|r| r.intersection(rect).is_some())
                {
                    this.found = true;
                    return;
                }
                // Only opaque pixels occlude lower surfaces. Clip each region
                // to this surface's actual extent before subtraction.
                for opaque in state.opaque_regions().unwrap_or_default() {
                    if let Some(opaque) = rectangle(add(position, opaque.loc), *opaque)
                        .and_then(|o| o.intersection(rect))
                    {
                        this.cover(opaque);
                    }
                }
            },
            |_, _, _| !this.borrow().done(),
        );
    }
    fn window(&mut self, window: &Window, origin: Position) {
        let Some(root) = window.wl_surface() else {
            return;
        };
        if window.x11_surface().is_none() {
            // Match XDG popup offsets in the renderer. X11 override-redirect
            // windows are independent entries with their own stacking.
            for (popup, offset) in PopupManager::popups_for_surface(&root) {
                self.tree(
                    popup.wl_surface(),
                    sub(
                        add(add(origin, window.geometry().loc), offset),
                        popup.geometry().loc,
                    ),
                );
            }
        }
        self.tree(&root, origin);
    }
    fn layer(&mut self, layer: &LayerSurface, origin: Position) {
        let root = layer.wl_surface();
        for (popup, offset) in PopupManager::popups_for_surface(root) {
            self.tree(
                popup.wl_surface(),
                sub(add(origin, offset), popup.geometry().loc),
            );
        }
        self.tree(root, origin);
    }
}

fn add(position: Position, offset: Point<i32, Logical>) -> Position {
    (
        position.0.saturating_add(i64::from(offset.x)),
        position.1.saturating_add(i64::from(offset.y)),
    )
}
fn sub(position: Position, offset: Point<i32, Logical>) -> Position {
    (
        position.0.saturating_sub(i64::from(offset.x)),
        position.1.saturating_sub(i64::from(offset.y)),
    )
}
fn rectangle(position: Position, rectangle: Rectangle<i32, Logical>) -> Option<Rect> {
    Rect::new(position, rectangle.size.w, rectangle.size.h)
}

pub(crate) fn any_visible(server: &Server, targets: Vec<&WlSurface>) -> bool {
    let Some(output) = server.space.output_geometry(&server.output) else {
        return false;
    };
    let Some(bounds) = rectangle(add((0, 0), output.loc), output) else {
        return false;
    };
    let mut visible = Visibility::new(targets, bounds);
    if let Some(fullscreen) = server.fullscreen_window() {
        if let Some(location) = server.space.element_location(&fullscreen) {
            visible.window(
                &fullscreen,
                sub(add((0, 0), location), fullscreen.geometry().loc),
            );
        }
        return visible.found;
    }

    // Space's windows are iterated in reverse stacking order; layers use
    // their declared z-index and logical arrangement, not their claim alone.
    enum Root<'a> {
        Window(&'a Window),
        Layer(&'a LayerSurface),
    }
    let layers = layer_map_for_output(&server.output);
    let mut roots: Vec<(u8, Root<'_>)> = server
        .space
        .elements()
        .rev()
        .map(|window| (window.z_index(), Root::Window(window)))
        .collect();
    roots.extend(layers.layers().rev().map(|layer| {
        let z = match layer.layer() {
            Layer::Background => RenderZindex::Background,
            Layer::Bottom => RenderZindex::Bottom,
            Layer::Top => RenderZindex::Top,
            Layer::Overlay => RenderZindex::Overlay,
        };
        (z as u8, Root::Layer(layer))
    }));
    roots.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    for (_, root) in roots {
        if visible.done() {
            break;
        }
        match root {
            Root::Window(window) => {
                if let Some(location) = server.space.element_location(window) {
                    visible.window(window, sub(add((0, 0), location), window.geometry().loc));
                }
            }
            Root::Layer(layer) => {
                if let Some(geometry) = layers.layer_geometry(layer) {
                    visible.layer(layer, sub(add((0, 0), geometry.loc), layer.bbox().loc));
                }
            }
        }
    }
    visible.found && visible.bounded
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opaque_union_covers_and_partial_coverage_does_not() {
        let full = Rect::new((0, 0), 100, 80).unwrap();
        let mut visible = Visibility::new(vec![], full);
        visible.cover(Rect::new((0, 0), 50, 80).unwrap());
        assert_eq!(visible.uncovered, [Rect::new((50, 0), 50, 80).unwrap()]);
        visible.cover(Rect::new((50, 0), 50, 79).unwrap());
        assert_eq!(visible.uncovered, [Rect::new((50, 79), 50, 1).unwrap()]);
        visible.cover(Rect::new((50, 79), 51, 2).unwrap());
        assert!(visible.uncovered.is_empty());
    }
    #[test]
    fn clipped_and_overlapping_regions_are_bounded() {
        let mut visible = Visibility::new(vec![], Rect::new((0, 0), 100, 100).unwrap());
        visible.cover(Rect::new((-50, -50), 100, 100).unwrap());
        assert_eq!(visible.uncovered.len(), 2);
        visible.cover(Rect::new((100, 100), 1, 1).unwrap());
        assert_eq!(visible.uncovered.len(), 2);
        assert!(Rect::new((i64::MAX - 10, 0), 99, 99).is_some());
    }
}
