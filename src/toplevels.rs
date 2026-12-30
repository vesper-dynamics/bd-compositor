//! Standard read-only toplevel list for the isolated nested display. A
//! handle exists only while the client has a mapped buffer, including hidden
//! workspaces and minimized windows. No host session is queried.
use crate::server::Server;
use smithay::{
    backend::renderer::utils::with_renderer_surface_state,
    delegate_foreign_toplevel_list,
    desktop::Window,
    utils::IsAlive,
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
        if entry.restoring_floating
            && entry.tile.is_none()
            && entry.placement == crate::window_state::Placement::Floating
            && window.geometry().size == entry.floating.size
        {
            entry.restoring_floating = false;
        }
        if mapped && entry.handle.is_none() {
            let (title, app_id) = if self.lock.active() {
                ("Window".into(), String::new())
            } else if let Some(top) = window.toplevel() {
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
                self.apply_pending_activation(window);
                self.apply_launch_focus(window);
            }
        } else if !mapped && entry.handle.is_some() {
            if let Some(handle) = entry.handle.take() {
                handle.send_closed();
            }
            self.remember_floating(window);
            self.space.unmap_elem(window);
            self.reflow_windows();
            self.clear_focus_if_hidden(window);
        }
    }
    pub(crate) fn publish_unlocked_metadata(&self) {
        if self.lock.active() {
            return;
        }
        for entry in &self.windows {
            let Some(handle) = entry.handle.as_ref() else {
                continue;
            };
            let (title, app_id) = if let Some(top) = entry.window.toplevel() {
                metadata(top)
            } else if let Some(x11) = entry.window.x11_surface() {
                (x11.title(), x11.class())
            } else {
                continue;
            };
            handle.send_title(&title);
            handle.send_app_id(&app_id);
            handle.send_done();
        }
    }
    pub(crate) fn update_toplevel_metadata(&mut self, top: &ToplevelSurface) {
        if self.lock.active() {
            return;
        }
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
    /// Every terminal window removal must explicitly close its public
    /// foreign handle. Observers own strong Smithay handles independently of
    /// this window, so dropping our reference alone never guarantees Closed.
    pub(crate) fn remove_window(&mut self, window: &Window) {
        use smithay::wayland::seat::WaylandFocus;
        let Some(index) = self
            .windows
            .iter()
            .position(|entry| &entry.window == window)
        else {
            return;
        };
        // Close before removing the entry, even if it is minimized or on an
        // inactive workspace. Taking the handle prevents a duplicate event
        // on the subsequent destroy/disconnect callback.
        if let Some(handle) = self.windows[index].handle.take() {
            handle.send_closed();
        }
        if let Some(root) = window.wl_surface() {
            if self
                .input_authority
                .as_ref()
                .is_some_and(|event| &event.root == root.as_ref())
            {
                self.input_authority = None;
            }
            self.cancel_data_drag_from(&root);
        }
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.window() == window)
        {
            // Do not send a resize configure to a destroyed role.
            self.drag = None;
        }
        self.space.unmap_elem(window);
        self.windows.remove(index);
        self.reflow_windows();
        self.clear_focus_if_hidden(window);
        self.toplevels.cleanup_closed_handles();
    }

    pub(crate) fn clear_focus_if_hidden(&mut self, window: &Window) {
        use smithay::wayland::seat::WaylandFocus;
        let keyboard = self.seat.get_keyboard();
        let focused = keyboard
            .as_ref()
            .and_then(|keyboard| keyboard.current_focus());
        let matched = focused.as_ref().is_some_and(|focus| {
            // The X11 surface can already have lost its Wayland association.
            if let crate::focus::KeyboardFocus::X11(x11, _) = focus
                && window.x11_surface() == Some(x11.as_ref())
            {
                return true;
            }
            window.wl_surface().is_some_and(|surface| {
                focus.surface() == surface.as_ref()
                    || (focus.alive() && self.root_surface(focus.surface()) == *surface)
            })
        });
        let remembered = self.workspace_focus[self.workspace].as_ref() == Some(window);
        for focus in &mut self.workspace_focus {
            if focus.as_ref() == Some(window) {
                *focus = None;
            }
        }
        // Never steal focus from an unrelated live panel or a lock surface.
        // Recover if our removed window was focused or was the remembered
        // current window and the actual focus has disappeared.
        if !self.lock.active()
            && (matched || (remembered && focused.as_ref().is_none_or(|focus| !focus.alive())))
        {
            if let Some(next) = self.topmost_window() {
                self.focus_window(&next);
            } else if !self.exclusive_focus_active()
                && let Some(keyboard) = keyboard
            {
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
