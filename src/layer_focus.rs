//! Keyboard ownership for mapped exclusive top/overlay layer surfaces.
//! Never acquire during a session lock or popup/keyboard grab; restore the
//! remembered workspace window when the last exclusive surface disappears.
use crate::server::Server;
use smithay::{
    backend::renderer::utils::with_renderer_surface_state,
    desktop::layer_map_for_output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, SERIAL_COUNTER},
    wayland::{
        compositor::{SurfaceAttributes, with_states},
        shell::wlr_layer::{KeyboardInteractivity, Layer},
    },
};
use std::time::Duration;
/// How long a popover may take to leave before it is closed outright.
const LEAVE: Duration = Duration::from_millis(500);

/// A surface that gave up all pointer input is on its way out.
fn takes_no_input(surface: &WlSurface) -> bool {
    with_states(surface, |states| {
        states
            .cached_state
            .get::<SurfaceAttributes>()
            .current()
            .input_region
            .as_ref()
            .is_some_and(|region| region.rects.is_empty())
    })
}

impl Server {
    /// Whether this popover was asked to leave, or is already leaving. The
    /// keyboard belongs to what is underneath from that moment.
    fn is_leaving(&self, surface: &WlSurface) -> bool {
        self.leaving.iter().any(|(known, _)| known == surface) || takes_no_input(surface)
    }

    /// Forget popovers that are leaving by themselves; close those that are not.
    fn settle_leaving(&mut self) {
        let map = layer_map_for_output(&self.output);
        self.leaving.retain(|(surface, since)| {
            if !surface.alive() || takes_no_input(surface) {
                return false;
            }
            if since.elapsed() < LEAVE {
                return true;
            }
            if let Some(layer) = map.layers().find(|layer| layer.wl_surface() == surface) {
                layer.layer_surface().send_close();
            }
            false
        });
    }

    pub(crate) fn exclusive_focus_active(&self) -> bool {
        self.exclusive_layer_focus.as_ref().is_some_and(|surface| {
            surface.alive()
                && !self.is_leaving(surface)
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
        self.settle_leaving();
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
                    self.shell_layer_visible(layer, &map, fullscreen)
                        && (fullscreen || matches!(layer.layer(), Layer::Overlay | Layer::Top))
                })
                .filter(|layer| {
                    layer.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive
                })
                .filter(|layer| !self.is_leaving(layer.wl_surface()))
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
