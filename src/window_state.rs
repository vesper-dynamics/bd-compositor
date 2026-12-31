//! Window placement policy, separate from Wayland request validation and rendering.
use crate::server::Server;
use smithay::{
    desktop::{Window, layer_map_for_output},
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State,
    utils::{IsAlive, Logical, Point, Rectangle, SERIAL_COUNTER, Size},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placement {
    Floating,
    Maximized,
    Fullscreen,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

pub(crate) struct ManagedWindow {
    pub window: Window,
    pub placement: Placement,
    pub floating: Rectangle<i32, Logical>,
    pub before_fullscreen: Placement,
    pub tile: Option<Rectangle<i32, Logical>>,
    pub restoring_floating: bool,
    pub minimized: bool,
    pub workspace: usize,
    pub handle: Option<smithay::wayland::foreign_toplevel_list::ForeignToplevelHandle>,
}

impl Server {
    pub(crate) fn register_window(&mut self, window: Window, origin: Point<i32, Logical>) {
        self.windows.push(ManagedWindow {
            window: window.clone(),
            placement: Placement::Floating,
            floating: Rectangle::new(origin, (0, 0).into()),
            before_fullscreen: Placement::Floating,
            tile: None,
            restoring_floating: false,
            minimized: false,
            workspace: self.workspace,
            handle: None,
        });
    }
    pub(crate) fn placement(&self, window: &Window) -> Option<Placement> {
        self.windows
            .iter()
            .find(|entry| &entry.window == window)
            .map(|entry| entry.placement)
    }
    pub(crate) fn remember_floating(&mut self, window: &Window) {
        if let Some(rect) = self.space.element_geometry(window)
            && let Some(entry) = self
                .windows
                .iter_mut()
                .find(|entry| &entry.window == window)
            && entry.placement == Placement::Floating
            && entry.tile.is_none()
            && (!entry.restoring_floating || rect.size == entry.floating.size)
        {
            entry.floating = rect;
            entry.restoring_floating = false;
        }
    }
    pub(crate) fn place(&mut self, window: &Window, next: Placement) {
        self.cancel_data_drag(0);
        self.remember_floating(window);
        let Some(entry) = self
            .windows
            .iter_mut()
            .find(|entry| &entry.window == window)
        else {
            return;
        };
        if next == Placement::Fullscreen && entry.placement != Placement::Fullscreen {
            entry.before_fullscreen = entry.placement;
            self.fullscreen_edges = Default::default();
        } else if entry.placement == Placement::Fullscreen && next != Placement::Fullscreen {
            self.fullscreen_edges = Default::default();
        }
        entry.placement = next;
        if entry.workspace == self.workspace
            && self.workspace_layout[self.workspace].enabled()
            && entry.handle.is_some()
            && !entry.minimized
        {
            // Grid owns geometry for all mapped non-fullscreen windows.
            if next == Placement::Fullscreen {
                self.apply_manual_placement(window);
            }
            self.reflow_tiling();
            if self.tiled_rect(window).is_none() && next != Placement::Fullscreen {
                self.apply_manual_placement(window);
            }
        } else {
            if entry.tile.take().is_some() {
                entry.restoring_floating = true;
            }
            self.apply_manual_placement(window);
        }
    }
    pub(crate) fn apply_manual_placement(&mut self, window: &Window) {
        let work = layer_map_for_output(&self.output).non_exclusive_zone();
        let output = self.logical_output_geometry().unwrap_or(work);
        let Some(entry) = self.windows.iter().find(|entry| &entry.window == window) else {
            return;
        };
        let next = entry.placement;
        let rect = match next {
            Placement::Floating => entry.floating,
            Placement::Fullscreen => output,
            Placement::Maximized => work,
            _ => crate::snap::rectangle(next, work).unwrap_or(work),
        };
        self.apply_window_rect(window, next, rect, false);
    }
    pub(crate) fn apply_window_rect(
        &mut self,
        window: &Window,
        next: Placement,
        rect: Rectangle<i32, Logical>,
        tiled: bool,
    ) {
        let rect = if tiled || next != Placement::Floating {
            crate::x11_frame::inner(rect, self.frame_height(window))
        } else if let Some(surface) = window
            .x11_surface()
            .filter(|s| crate::x11_frame::ordinary(s))
        {
            let zone = layer_map_for_output(&self.output).non_exclusive_zone();
            let clamped = crate::x11_frame::constrain_surface(surface, rect, zone);
            if clamped != rect
                && let Some(entry) = self
                    .windows
                    .iter_mut()
                    .find(|entry| &entry.window == window)
            {
                entry.floating = clamped;
                entry.restoring_floating = true;
            }
            clamped
        } else {
            rect
        };
        let stacking: Vec<_> = self.space.elements().cloned().collect();
        let Some(entry) = self.windows.iter().find(|entry| &entry.window == window) else {
            return;
        };
        if entry.handle.is_some() && !entry.minimized && entry.workspace == self.workspace {
            self.space.map_element(window.clone(), rect.loc, false);
            for previous in stacking {
                self.space.raise_element(&previous, false);
            }
        }
        if let Some(x11) = window.x11_surface()
            && !x11.is_override_redirect()
        {
            let _ = x11.set_maximized(!tiled && next == Placement::Maximized);
            let _ = x11.set_fullscreen(!tiled && next == Placement::Fullscreen);
            if rect.size.w > 0 && rect.size.h > 0 {
                let _ = x11.configure(rect);
            }
        }
        if let Some(top) = window.toplevel() {
            use smithay::reexports::wayland_server::Resource;
            let fullscreen_output = if !tiled && next == Placement::Fullscreen {
                top.wl_surface()
                    .client()
                    .and_then(|client| self.output.client_outputs(&client).next())
            } else {
                None
            };
            top.with_pending_state(|state| {
                for flag in [
                    State::Maximized,
                    State::Fullscreen,
                    State::TiledLeft,
                    State::TiledRight,
                    State::TiledTop,
                    State::TiledBottom,
                    State::Resizing,
                ] {
                    state.states.unset(flag);
                }
                state.fullscreen_output = fullscreen_output;
                if tiled {
                    for flag in [
                        State::TiledLeft,
                        State::TiledRight,
                        State::TiledTop,
                        State::TiledBottom,
                    ] {
                        state.states.set(flag);
                    }
                } else {
                    match next {
                        Placement::Fullscreen => {
                            state.states.set(State::Fullscreen);
                        }
                        Placement::Maximized => {
                            state.states.set(State::Maximized);
                        }
                        Placement::Left => {
                            for flag in [State::TiledLeft, State::TiledTop, State::TiledBottom] {
                                state.states.set(flag);
                            }
                        }
                        Placement::Right => {
                            for flag in [State::TiledRight, State::TiledTop, State::TiledBottom] {
                                state.states.set(flag);
                            }
                        }
                        Placement::TopLeft => {
                            for flag in [State::TiledLeft, State::TiledTop] {
                                state.states.set(flag);
                            }
                        }
                        Placement::TopRight => {
                            for flag in [State::TiledRight, State::TiledTop] {
                                state.states.set(flag);
                            }
                        }
                        Placement::BottomLeft => {
                            for flag in [State::TiledLeft, State::TiledBottom] {
                                state.states.set(flag);
                            }
                        }
                        Placement::BottomRight => {
                            for flag in [State::TiledRight, State::TiledBottom] {
                                state.states.set(flag);
                            }
                        }
                        Placement::Floating => {}
                    }
                }
                state.size = (rect.size.w > 0 && rect.size.h > 0).then_some(rect.size);
            });
            if top.is_initial_configure_sent() {
                top.send_pending_configure();
            }
        }
    }
    pub(crate) fn leave_fullscreen(&mut self, window: &Window) {
        if let Some(entry) = self
            .windows
            .iter()
            .find(|entry| &entry.window == window && entry.placement == Placement::Fullscreen)
        {
            self.place(window, entry.before_fullscreen);
        }
    }
    pub(crate) fn reflow_windows(&mut self) {
        if self.workspace_layout[self.workspace].enabled()
            || self
                .windows
                .iter()
                .any(|entry| entry.workspace == self.workspace && entry.tile.is_some())
        {
            self.reflow_tiling();
        } else {
            let layouts: Vec<_> = self
                .windows
                .iter()
                .filter(|entry| {
                    entry.workspace == self.workspace
                        && !entry.minimized
                        && entry.placement != Placement::Floating
                })
                .map(|entry| entry.window.clone())
                .collect();
            for window in layouts {
                self.apply_manual_placement(&window);
            }
        }
        // Shell reservations and output geometry can change after initial
        // X11 map. Reconfigure only actual outliers, never every layer frame.
        let zone = layer_map_for_output(&self.output).non_exclusive_zone();
        let outliers: Vec<_> = self
            .windows
            .iter()
            .filter(|entry| {
                entry.workspace == self.workspace
                    && entry.handle.is_some()
                    && !entry.minimized
                    && entry.placement == Placement::Floating
                    && entry.tile.is_none()
            })
            .filter(|entry| {
                entry.window.x11_surface().is_some_and(|surface| {
                    crate::x11_frame::ordinary(surface)
                        && crate::x11_frame::constrain_surface(surface, entry.floating, zone)
                            != entry.floating
                })
            })
            .map(|entry| entry.window.clone())
            .collect();
        for window in outliers {
            self.apply_manual_placement(&window);
        }
    }
    pub(crate) fn fullscreen_window(&self) -> Option<Window> {
        let window = self.focused_window().or_else(|| self.topmost_window())?;
        if self.placement(&window) == Some(Placement::Fullscreen)
            && self.space.element_location(&window).is_some()
        {
            return Some(window);
        }
        // X11 can give focus to a separate transient controller or modal
        // window while its owner remains fullscreen. Do not mistake that
        // for leaving fullscreen and suddenly expose the desktop.
        self.space
            .elements()
            .rev()
            .find(|parent| {
                self.placement(parent) == Some(Placement::Fullscreen)
                    && Self::fullscreen_companion(parent, &window)
            })
            .cloned()
    }
    fn fullscreen_companion(parent: &Window, child: &Window) -> bool {
        let (Some(parent), Some(child)) = (parent.x11_surface(), child.x11_surface()) else {
            return false;
        };
        child.is_transient_for() == Some(parent.window_id())
            || (child.is_override_redirect()
                && (parent.pid().is_some_and(|pid| child.pid() == Some(pid))
                    || (!parent.class().is_empty() && child.class() == parent.class())))
    }
    /// Match the fullscreen scene's rendering and input order. Client-owned
    /// X11 transient windows and override-redirect controllers belong with
    /// the fullscreen client, not to the desktop behind it.
    pub(crate) fn fullscreen_scene_windows(&self, fullscreen: &Window) -> Vec<Window> {
        let mut windows: Vec<_> = self
            .space
            .elements()
            .rev()
            .filter(|window| {
                *window != fullscreen && Self::fullscreen_companion(fullscreen, window)
            })
            .cloned()
            .collect();
        windows.push(fullscreen.clone());
        windows
    }
    pub(crate) fn topmost_window(&self) -> Option<Window> {
        self.space
            .elements()
            .rev()
            .find(|w| w.alive() && !w.x11_surface().is_some_and(|x| x.is_override_redirect()))
            .cloned()
    }
    pub(crate) fn focused_window(&self) -> Option<Window> {
        let surface = self.seat.get_keyboard()?.current_focus()?;
        self.window_for(&self.root_surface(surface.surface()))
    }
    pub(crate) fn focus_window(&mut self, window: &Window) {
        if self.lock.active() {
            return;
        }
        if window
            .x11_surface()
            .is_some_and(|x| x.is_override_redirect())
        {
            return;
        }
        self.cancel_data_drag(0);
        if let Some(entry) = self
            .windows
            .iter_mut()
            .find(|entry| &entry.window == window)
            && entry.minimized
            && entry.handle.is_some()
            && entry.workspace == self.workspace
        {
            entry.minimized = false;
            if let Some(x11) = window.x11_surface() {
                let _ = x11.set_suspended(false);
            }
            self.space
                .map_element(window.clone(), entry.floating.loc, false);
            let placement = entry.placement;
            self.place(window, placement);
        }
        if self.space.element_location(window).is_none() {
            return;
        }
        self.show_desktop_saved[self.workspace].clear();
        self.workspace_focus[self.workspace] = Some(window.clone());
        self.space.raise_element(window, true);
        self.raise_xwindow(window);
        if !self.exclusive_focus_active()
            && let Some(keyboard) = self.seat.get_keyboard()
        {
            keyboard.set_focus(
                self,
                crate::focus::KeyboardFocus::from_window(window),
                SERIAL_COUNTER.next_serial(),
            );
        }
    }
    pub(crate) fn minimize(&mut self, window: &Window) {
        self.cancel_data_drag(0);
        self.remember_floating(window);
        if let Some(entry) = self
            .windows
            .iter_mut()
            .find(|entry| &entry.window == window)
        {
            entry.minimized = true;
            if let Some(x11) = window.x11_surface() {
                let _ = x11.set_suspended(true);
            }
            self.space.unmap_elem(window);
        }
        self.reflow_windows();
        if self.focused_window().as_ref() == Some(window)
            || self.workspace_focus[self.workspace].as_ref() == Some(window)
        {
            self.workspace_focus[self.workspace] = None;
            if let Some(next) = self.topmost_window() {
                self.focus_window(&next);
            } else if !self.exclusive_focus_active()
                && let Some(keyboard) = self.seat.get_keyboard()
            {
                keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
            }
        }
    }
    pub(crate) fn close_window(&self, window: &Window) {
        if let Some(top) = window.toplevel() {
            top.send_close();
        } else if let Some(x11) = window.x11_surface() {
            let _ = x11.close();
        }
    }
    pub(crate) fn show_desktop_active(&self) -> bool {
        let any_visible = self.windows.iter().any(|entry| {
            entry.window.alive()
                && entry.handle.is_some()
                && entry.workspace == self.workspace
                && !entry.minimized
        });
        !any_visible && !self.show_desktop_saved[self.workspace].is_empty()
    }
    pub(crate) fn toggle_show_desktop(&mut self) {
        let ws = self.workspace;
        let visible: Vec<(String, Window)> = self
            .windows
            .iter()
            .filter_map(|entry| {
                let handle = entry.handle.as_ref()?;
                if entry.window.alive() && entry.workspace == ws && !entry.minimized {
                    Some((handle.identifier(), entry.window.clone()))
                } else {
                    None
                }
            })
            .collect();
        if !visible.is_empty() {
            let ids: Vec<String> = visible.iter().map(|(id, _)| id.clone()).collect();
            for (_, window) in visible {
                self.minimize(&window);
            }
            self.show_desktop_saved[ws] = ids;
        } else {
            let saved = std::mem::take(&mut self.show_desktop_saved[ws]);
            let mut restored = Vec::new();
            for id in saved {
                if let Some(window) = self
                    .windows
                    .iter()
                    .find(|entry| {
                        entry.window.alive()
                            && entry.workspace == ws
                            && entry.minimized
                            && entry
                                .handle
                                .as_ref()
                                .is_some_and(|handle| handle.identifier() == id)
                    })
                    .map(|entry| entry.window.clone())
                {
                    restored.push(window);
                }
            }
            for window in restored {
                self.focus_window(&window);
            }
        }
    }
    pub(crate) fn cycle_windows(&mut self) {
        let visible: Vec<_> = self
            .windows
            .iter()
            .filter(|entry| {
                entry.handle.is_some() && entry.workspace == self.workspace && entry.window.alive()
            })
            .map(|entry| entry.window.clone())
            .collect();
        let index = self
            .focused_window()
            .and_then(|focused| visible.iter().position(|window| *window == focused));
        if let Some(window) = visible.get(index.map_or(0, |i| (i + 1) % visible.len())) {
            self.focus_window(window);
        }
    }
}

/// Calculate a resize in anchored logical coordinates. The opposite edge stays fixed.
pub(crate) fn resize_rect(
    start: Rectangle<i32, Logical>,
    delta: Point<i32, Logical>,
    edges: (bool, bool, bool, bool),
    min: Size<i32, Logical>,
    max: Size<i32, Logical>,
) -> Rectangle<i32, Logical> {
    let (left, right, top, bottom) = edges;
    let size = |initial: i32, change: i32, low: i32, high: i32| {
        let low = low.clamp(1, 32768);
        let high = if high <= 0 {
            32768
        } else {
            high.clamp(low, 32768)
        };
        initial.saturating_add(change).clamp(low, high)
    };
    let w = size(
        start.size.w,
        if left {
            delta.x.saturating_neg()
        } else if right {
            delta.x
        } else {
            0
        },
        min.w,
        max.w,
    );
    let h = size(
        start.size.h,
        if top {
            delta.y.saturating_neg()
        } else if bottom {
            delta.y
        } else {
            0
        },
        min.h,
        max.h,
    );
    Rectangle::new(
        (
            if left {
                start.loc.x.saturating_add(start.size.w - w)
            } else {
                start.loc.x
            },
            if top {
                start.loc.y.saturating_add(start.size.h - h)
            } else {
                start.loc.y
            },
        )
            .into(),
        (w, h).into(),
    )
}

#[test]
fn resize_respects_opposite_corner_and_constraints() {
    let start = Rectangle::new((100, 100).into(), (400, 300).into());
    let rect = resize_rect(
        start,
        (350, -100).into(),
        (true, false, true, false),
        (120, 80).into(),
        (500, 350).into(),
    );
    assert_eq!(rect, Rectangle::new((380, 50).into(), (120, 350).into()));
}
