//! Four nested virtual workspaces. Visibility is separate from window state;
//! switching never closes clients or erases their geometry.
use crate::{server::Server, window_state::Placement};
use smithay::utils::{IsAlive, SERIAL_COUNTER};
impl Server {
    pub(crate) fn switch_workspace(&mut self, next: usize) {
        if self.lock.active() || next >= self.workspace_focus.len() || next == self.workspace {
            return;
        }
        self.launch_focus = None;
        self.cancel_data_drag(0);
        if let Some(focused) = self.focused_window() {
            self.workspace_focus[self.workspace] = Some(focused);
        }
        self.input_authority = None;
        self.finish_drag();
        let old: Vec<_> = self.space.elements().cloned().collect();
        for window in old {
            self.remember_floating(&window);
            self.space.unmap_elem(&window);
        }
        self.fullscreen_edges = Default::default();
        self.workspace = next;
        let visible: Vec<_> = self
            .windows
            .iter()
            .filter(|entry| {
                entry.handle.is_some()
                    && entry.workspace == next
                    && !entry.minimized
                    && entry.window.alive()
            })
            .map(|entry| (entry.window.clone(), entry.floating.loc, entry.placement))
            .collect();
        for (window, origin, placement) in visible {
            self.space.map_element(window.clone(), origin, false);
            if placement != Placement::Floating && !self.workspace_layout[next].enabled() {
                self.apply_manual_placement(&window);
            }
        }
        self.reflow_windows();
        let next_focus = self.workspace_focus[next]
            .clone()
            .filter(|window| self.space.element_location(window).is_some())
            .or_else(|| self.topmost_window());
        if let Some(window) = next_focus {
            self.focus_window(&window);
        } else if !self.exclusive_focus_active()
            && let Some(keyboard) = self.seat.get_keyboard()
        {
            keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
        }
    }
    pub(crate) fn move_focused_to_workspace(&mut self, next: usize) {
        if let Some(window) = self.focused_window() {
            self.move_window_to_workspace(&window, next);
        }
    }
    pub(crate) fn move_window_to_workspace(
        &mut self,
        window: &smithay::desktop::Window,
        next: usize,
    ) {
        if self.lock.active() || next >= self.workspace_focus.len() {
            return;
        }
        let Some(old) = self
            .windows
            .iter()
            .find(|entry| &entry.window == window)
            .map(|entry| entry.workspace)
        else {
            return;
        };
        if old == next {
            return;
        }
        self.cancel_data_drag(0);
        self.remember_floating(window);
        let was_focused = self.focused_window().as_ref() == Some(window);
        let Some(entry) = self
            .windows
            .iter_mut()
            .find(|entry| &entry.window == window)
        else {
            return;
        };
        entry.workspace = next;
        let was_tiled = entry.tile.take().is_some();
        if was_tiled {
            entry.restoring_floating = true;
        }
        let (origin, visible) = (
            entry.floating.loc,
            entry.handle.is_some() && !entry.minimized,
        );
        if self.workspace_focus[old].as_ref() == Some(window) {
            self.workspace_focus[old] = None;
        }
        if old == self.workspace {
            self.space.unmap_elem(window);
            self.input_authority = None;
            self.finish_drag();
        }
        if next == self.workspace && visible {
            self.space.map_element(window.clone(), origin, false);
            if !self.workspace_layout[next].enabled() {
                self.apply_manual_placement(window);
            }
        } else if was_tiled {
            self.apply_manual_placement(window);
        }
        self.reflow_windows();
        if old == self.workspace && was_focused {
            if let Some(next) = self.topmost_window() {
                self.focus_window(&next);
            } else if !self.exclusive_focus_active()
                && let Some(keyboard) = self.seat.get_keyboard()
            {
                keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
            }
        }
        if next != self.workspace {
            self.workspace_focus[next] = Some(window.clone());
        }
    }
}
