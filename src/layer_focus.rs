//! Keyboard ownership for mapped exclusive top/overlay layer surfaces.
//! Never acquire during a session lock or popup/keyboard grab; restore the
//! remembered workspace window when the last exclusive surface disappears.
use crate::server::Server;
use smithay::utils::IsAlive;
use smithay::{
    backend::renderer::utils::with_renderer_surface_state,
    desktop::layer_map_for_output,
    utils::SERIAL_COUNTER,
    wayland::shell::wlr_layer::{KeyboardInteractivity, Layer},
};
impl Server {
    pub(crate) fn exclusive_focus_active(&self) -> bool {
        self.exclusive_layer_focus.as_ref().is_some_and(|surface| {
            surface.alive()
                && with_renderer_surface_state(surface, |s| s.buffer().is_some()).unwrap_or(false)
        })
    }
    pub(crate) fn exclusive_layer_is_focused(&self) -> bool {
        self.exclusive_focus_active()
            && self
                .seat
                .get_keyboard()
                .and_then(|k| k.current_focus())
                .is_some_and(|focus| self.exclusive_layer_focus.as_ref() == Some(focus.surface()))
    }

    pub(crate) fn refresh_layer_focus(&mut self) {
        if self.lock.active() {
            self.exclusive_layer_focus = None;
            return;
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        if keyboard.is_grabbed()
            || self.drag.is_some()
            || self.data_drag.is_some()
            || self.popup_grab.is_some()
            || self.seat.get_pointer().is_some_and(|p| p.is_grabbed())
        {
            return;
        }
        let desired = {
            let map = layer_map_for_output(&self.output);
            let fullscreen = self.fullscreen_window().is_some();
            map.layers()
                .filter(|layer| {
                    if fullscreen {
                        self.fullscreen_layer_visible(layer, &map)
                    } else {
                        matches!(layer.layer(), Layer::Overlay | Layer::Top)
                    }
                })
                .filter(|layer| {
                    layer.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive
                })
                .filter(|layer| {
                    with_renderer_surface_state(layer.wl_surface(), |s| s.buffer().is_some())
                        .unwrap_or(false)
                })
                .max_by_key(|layer| match layer.layer() {
                    Layer::Overlay => 1,
                    _ => 0,
                })
                .map(|layer| layer.wl_surface().clone())
        };
        if let Some(surface) = desired {
            if let Some(window) = self.focused_window() {
                self.workspace_focus[self.workspace] = Some(window);
            }
            if keyboard
                .current_focus()
                .as_ref()
                .is_none_or(|f| f.surface() != &surface)
            {
                keyboard.set_focus(
                    self,
                    Some(surface.clone().into()),
                    SERIAL_COUNTER.next_serial(),
                );
            }
            self.exclusive_layer_focus = Some(surface);
        } else if let Some(old) = self.exclusive_layer_focus.take()
            && keyboard
                .current_focus()
                .as_ref()
                .is_none_or(|f| f.surface() == &old)
        {
            if let Some(window) = self.workspace_focus[self.workspace]
                .clone()
                .filter(|w| {
                    w.alive()
                        && self.space.element_location(w).is_some()
                        && self.windows.iter().any(|entry| {
                            entry.window == *w
                                && !entry.minimized
                                && entry.workspace == self.workspace
                        })
                })
                .or_else(|| self.topmost_window())
            {
                self.focus_window(&window);
            } else {
                keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
            }
        }
    }
}
