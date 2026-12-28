//! Four nested virtual workspaces. Visibility is separate from window state;
//! switching never closes clients or erases their geometry.
use crate::{server::Server, window_state::Placement};
use smithay::utils::{IsAlive, SERIAL_COUNTER};
impl Server {
    pub(crate) fn switch_workspace(&mut self, next: usize) {
        if next >= self.workspace_focus.len() || next == self.workspace {
            return;
        }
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
            if placement != Placement::Floating {
                self.place(&window, placement);
            }
        }
        let next_focus = self.workspace_focus[next]
            .clone()
            .filter(|window| self.space.element_location(window).is_some())
            .or_else(|| self.space.elements().last().cloned());
        if let Some(window) = next_focus {
            self.focus_window(&window);
        } else if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
        }
    }
    pub(crate) fn move_focused_to_workspace(&mut self, next: usize) {
        if next >= self.workspace_focus.len() || next == self.workspace {
            return;
        }
        self.cancel_data_drag(0);
        if let Some(window) = self.focused_window() {
            self.remember_floating(&window);
            if let Some(entry) = self.windows.iter_mut().find(|entry| entry.window == window) {
                entry.workspace = next;
                self.workspace_focus[next] = Some(window.clone());
                self.workspace_focus[self.workspace] = None;
                self.space.unmap_elem(&window);
                self.input_authority = None;
                self.finish_drag();
                if let Some(next) = self.space.elements().last().cloned() {
                    self.focus_window(&next);
                } else if let Some(keyboard) = self.seat.get_keyboard() {
                    keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
                }
            }
        }
    }
}
