//! Standard read-only toplevel list for the isolated nested display. A
//! handle exists only while the client has a mapped buffer, including hidden
//! workspaces and minimized windows. No host session is queried.
use crate::server::Server;
use smithay::{
    backend::renderer::utils::with_renderer_surface_state,
    delegate_foreign_toplevel_list,
    desktop::Window,
    wayland::{
        compositor::with_states,
        foreign_toplevel_list::{ForeignToplevelListHandler, ForeignToplevelListState},
        shell::xdg::{ToplevelSurface, XdgToplevelSurfaceData},
    },
};

fn metadata(top: &ToplevelSurface) -> (String, String) {
    with_states(top.wl_surface(), |states| {
        let Some(data) = states.data_map.get::<XdgToplevelSurfaceData>() else {
            return Default::default();
        };
        let data = data.lock().unwrap();
        (
            data.title.clone().unwrap_or_default(),
            data.app_id.clone().unwrap_or_default(),
        )
    })
}
impl Server {
    pub(crate) fn update_toplevel(&mut self, window: &Window) {
        use smithay::wayland::seat::WaylandFocus;
        let Some(surface) = window.wl_surface() else {
            return;
        };
        let mapped = with_renderer_surface_state(&surface, |state| state.buffer().is_some())
            .unwrap_or(false);
        if window
            .x11_surface()
            .is_some_and(|x| x.is_override_redirect())
        {
            if let Some(entry) = self.windows.iter().find(|e| &e.window == window) {
                if mapped && entry.workspace == self.workspace {
                    self.space
                        .map_element(window.clone(), entry.floating.loc, false);
                } else {
                    self.space.unmap_elem(window);
                }
            }
            return;
        }
        let Some(entry) = self
            .windows
            .iter_mut()
            .find(|entry| &entry.window == window)
        else {
            return;
        };
        if mapped && entry.handle.is_none() {
            let (title, app_id) = if let Some(top) = window.toplevel() {
                metadata(top)
            } else if let Some(x11) = window.x11_surface() {
                (x11.title(), x11.class())
            } else {
                return;
            };
            entry.handle = Some(self.toplevels.new_toplevel::<Self>(title, app_id));
            if !entry.minimized && entry.workspace == self.workspace {
                self.space
                    .map_element(window.clone(), entry.floating.loc, false);
                let placement = entry.placement;
                self.place(window, placement);
            }
        } else if !mapped && entry.handle.is_some() {
            if let Some(handle) = entry.handle.take() {
                handle.send_closed();
            }
            self.remember_floating(window);
            self.space.unmap_elem(window);
            self.clear_focus_if_hidden(window);
        }
    }
    pub(crate) fn update_toplevel_metadata(&mut self, top: &ToplevelSurface) {
        let Some(window) = self.window_for(top.wl_surface()) else {
            return;
        };
        if let Some(handle) = self
            .windows
            .iter()
            .find(|entry| entry.window == window)
            .and_then(|entry| entry.handle.as_ref())
        {
            let (title, app_id) = metadata(top);
            handle.send_title(&title);
            handle.send_app_id(&app_id);
            handle.send_done();
        }
    }
    pub(crate) fn clear_focus_if_hidden(&mut self, window: &Window) {
        if self.focused_window().as_ref() == Some(window) {
            if let Some(next) = self.topmost_window() {
                self.focus_window(&next);
            } else if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.set_focus(self, None, smithay::utils::SERIAL_COUNTER.next_serial());
            }
        }
    }
}
impl ForeignToplevelListHandler for Server {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.toplevels
    }
}
delegate_foreign_toplevel_list!(Server);
