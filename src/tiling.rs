//! Workspace-local layout policy. Slot math is independent of clients,
//! protocol events, focus and stacking; additional policies can produce the
//! same ordered slot contract without changing window mechanics.
use crate::{server::Server, window_state::Placement};
use smithay::{
    desktop::{Window, layer_map_for_output},
    utils::{IsAlive, Logical, Rectangle, Size},
    wayland::{compositor::with_states, shell::xdg::SurfaceCachedState},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LayoutPolicy {
    #[default]
    Floating,
    Grid,
}
impl LayoutPolicy {
    pub(crate) fn enabled(self) -> bool {
        self == Self::Grid
    }
    /// Ordered disjoint rectangles, one per window in stable creation order.
    /// The final row fills the work area even if it contains fewer windows.
    fn slots(self, work: Rectangle<i32, Logical>, count: usize) -> Vec<Rectangle<i32, Logical>> {
        if !self.enabled() || count == 0 || count > 128 || work.size.w <= 0 || work.size.h <= 0 {
            return vec![];
        }
        let cols = (1..=count).find(|c| c * c >= count).unwrap_or(count);
        let rows = count.div_ceil(cols);
        if cols as i32 > work.size.w || rows as i32 > work.size.h {
            return vec![];
        }
        let mut slots = Vec::with_capacity(count);
        for row in 0..rows {
            let columns = (count - row * cols).min(cols);
            let y0 = work.loc.y + (work.size.h * row as i32 / rows as i32);
            let y1 = work.loc.y + (work.size.h * (row + 1) as i32 / rows as i32);
            for col in 0..columns {
                let x0 = work.loc.x + (work.size.w * col as i32 / columns as i32);
                let x1 = work.loc.x + (work.size.w * (col + 1) as i32 / columns as i32);
                slots.push(Rectangle::new((x0, y0).into(), (x1 - x0, y1 - y0).into()));
            }
        }
        slots
    }
}
type SizeLimits = (Size<i32, Logical>, Size<i32, Logical>);
fn size_limits(window: &Window, frame: i32) -> SizeLimits {
    if let Some(top) = window.toplevel() {
        with_states(top.wl_surface(), |states| {
            let mut cached = states.cached_state.get::<SurfaceCachedState>();
            let current = cached.current();
            (current.min_size, current.max_size)
        })
    } else if let Some(x11) = window.x11_surface() {
        let mut min = x11.min_size().unwrap_or_default();
        let mut max = x11.max_size().unwrap_or_default();
        min.h = min.h.max(1) + frame;
        if max.h > 0 {
            max.h += frame;
        }
        (min, max)
    } else {
        (Size::default(), Size::default())
    }
}
fn fitted(
    (min, max): SizeLimits,
    slot: Rectangle<i32, Logical>,
) -> Option<Rectangle<i32, Logical>> {
    if min.w > slot.size.w || min.h > slot.size.h {
        return None;
    }
    let width = if max.w > 0 {
        slot.size.w.min(max.w)
    } else {
        slot.size.w
    };
    let height = if max.h > 0 {
        slot.size.h.min(max.h)
    } else {
        slot.size.h
    };
    if width < min.w.max(1) || height < min.h.max(1) {
        return None;
    }
    Some(Rectangle::new(
        (
            slot.loc.x + (slot.size.w - width) / 2,
            slot.loc.y + (slot.size.h - height) / 2,
        )
            .into(),
        (width, height).into(),
    ))
}
// Prefer the largest balanced grid that can be populated while honoring
// minimum/maximum dimensions. Incompatible windows stay explicitly floating.
// At most 128 candidates enter this bounded layout planner.
fn compatible_slots(
    policy: LayoutPolicy,
    work: Rectangle<i32, Logical>,
    limits: &[SizeLimits],
) -> Vec<Option<Rectangle<i32, Logical>>> {
    let mut result = vec![None; limits.len()];
    for count in (1..=limits.len().min(128)).rev() {
        let slots = policy.slots(work, count);
        if slots.len() != count {
            continue;
        }
        let mut used = vec![false; limits.len()];
        let mut fits = Vec::with_capacity(count);
        for slot in slots {
            if let Some((index, rect)) = limits
                .iter()
                .take(128)
                .enumerate()
                .filter(|(i, _)| !used[*i])
                .find_map(|(i, limit)| fitted(*limit, slot).map(|rect| (i, rect)))
            {
                used[index] = true;
                fits.push((index, rect));
            } else {
                break;
            }
        }
        if fits.len() == count {
            for (index, rect) in fits {
                result[index] = Some(rect);
            }
            break;
        }
    }
    result
}
impl Server {
    pub(crate) fn tiled_rect(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        self.windows
            .iter()
            .find(|entry| &entry.window == window)
            .and_then(|entry| entry.tile)
    }

    pub(crate) fn set_tiling(&mut self, workspace: usize, enabled: bool) {
        if self.lock.active() || workspace >= self.workspace_layout.len() {
            return;
        }
        let policy = if enabled {
            LayoutPolicy::Grid
        } else {
            LayoutPolicy::Floating
        };
        if self.workspace_layout[workspace] == policy {
            return;
        }
        self.workspace_layout[workspace] = policy;
        if workspace == self.workspace {
            self.finish_drag();
            self.cancel_data_drag(0);
            self.reflow_windows();
        }
    }

    pub(crate) fn reflow_tiling(&mut self) {
        let policy = self.workspace_layout[self.workspace];
        let work = layer_map_for_output(&self.output).non_exclusive_zone();
        let windows: Vec<_> = self
            .windows
            .iter()
            .filter(|entry| {
                entry.workspace == self.workspace
                    && entry.handle.is_some()
                    && !entry.minimized
                    && entry.window.alive()
            })
            .map(|entry| (entry.window.clone(), entry.placement, entry.tile))
            .collect();
        let limits: Vec<_> = windows
            .iter()
            .filter(|(_, placement, _)| *placement != Placement::Fullscreen)
            .map(|(window, _, _)| size_limits(window, self.frame_height(window)))
            .collect();
        let mut slots = compatible_slots(policy, work, &limits).into_iter();
        for (window, placement, previous) in windows {
            let rect = if placement == Placement::Fullscreen {
                None
            } else {
                slots.next().flatten()
            };
            if let Some(rect) = rect {
                if previous.is_none() {
                    self.remember_floating(&window);
                }
                let changed = previous != Some(rect)
                    || self.space.element_location(&window)
                        != Some(crate::x11_frame::inner(rect, self.frame_height(&window)).loc);
                if let Some(entry) = self.windows.iter_mut().find(|entry| entry.window == window) {
                    entry.tile = Some(rect);
                }
                if changed {
                    self.apply_window_rect(&window, placement, rect, true);
                }
            } else {
                // Preserve manual placement preference and the pre-tile floating
                // geometry. Fullscreen or a size-constrained app is an explicit
                // exception to the grid.
                if let Some(entry) = self.windows.iter_mut().find(|entry| entry.window == window)
                    && entry.tile.take().is_some()
                {
                    entry.restoring_floating = true;
                }
                if previous.is_some() || placement != Placement::Floating {
                    self.apply_manual_placement(&window);
                }
            }
        }
    }
}

#[test]
fn grid_slots_cover_odd_work_area_without_overlap() {
    let work = Rectangle::new((10, 44).into(), (1199, 701).into());
    for count in 1..=128 {
        let slots = LayoutPolicy::Grid.slots(work, count);
        assert_eq!(slots.len(), count);
        assert_eq!(
            slots.iter().map(|r| r.size.w * r.size.h).sum::<i32>(),
            work.size.w * work.size.h
        );
        for (index, rect) in slots.iter().enumerate() {
            assert!(work.contains_rect(*rect));
            for other in &slots[..index] {
                assert!(rect.intersection(*other).is_none());
            }
        }
    }
    assert!(LayoutPolicy::Floating.slots(work, 1).is_empty());
    let limits = vec![((480, 400).into(), Size::default()); 3];
    let slots = compatible_slots(
        LayoutPolicy::Grid,
        Rectangle::from_size((1280, 756).into()),
        &limits,
    );
    assert_eq!(slots.iter().flatten().count(), 2);
    assert_eq!(slots[0].unwrap().size, (640, 756).into());
    assert!(slots[2].is_none());
    assert!(
        LayoutPolicy::Grid
            .slots(Rectangle::from_size((1, 1).into()), 2)
            .is_empty()
    );
}
