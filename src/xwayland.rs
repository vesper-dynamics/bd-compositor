//! Rootless X11 window management for the explicit session-local X server.
mod runtime;
#[cfg(feature = "drm")]
pub(crate) use runtime::start_or_continue;
pub(crate) use runtime::{XEvents, XRuntime, dispatch, start};

use crate::{server::Server, window_state::Placement};
use smithay::{
    delegate_xwayland_shell,
    desktop::{Window, layer_map_for_output},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Rectangle},
    wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    xwayland::{
        X11Surface, X11Wm, XwmHandler,
        xwm::{Reorder, ResizeEdge, WmWindowProperty, XwmId},
    },
};

impl Server {
    fn xwindow(&self, surface: &X11Surface) -> Option<Window> {
        self.windows
            .iter()
            .find(|w| w.window.x11_surface() == Some(surface))
            .map(|w| w.window.clone())
    }
    fn associate_xwindow(&mut self, surface: X11Surface) {
        if surface.wl_surface().is_none() || !surface.alive() || self.xwindow(&surface).is_some() {
            return;
        }
        let window = Window::new_x11_window(surface.clone());
        let rect = surface.geometry();
        self.register_window(window.clone(), rect.loc);
        if let Some(entry) = self.windows.last_mut() {
            entry.floating = rect;
            if !surface.is_override_redirect() {
                let before = if surface.is_maximized() {
                    Placement::Maximized
                } else {
                    Placement::Floating
                };
                entry.before_fullscreen = before;
                entry.placement = if surface.is_fullscreen() {
                    Placement::Fullscreen
                } else {
                    before
                };
            }
        }
        window.on_commit();
        self.update_toplevel(&window);
    }
    fn remove_xwindow(&mut self, surface: &X11Surface) {
        if let Some(window) = self.xwindow(surface) {
            self.remove_window(&window);
        }
    }
    /// Forget the X server and its windows; the Wayland session carries on.
    fn abandon_x11(&mut self) {
        self.x11.xwm = None;
        self.x11.display = None;
        self.x11.failed = false;
        let windows: Vec<_> = self
            .windows
            .iter()
            .filter(|w| w.window.x11_surface().is_some())
            .map(|w| w.window.clone())
            .collect();
        for window in windows {
            self.remove_window(&window);
        }
    }
    fn place_xwindow(&mut self, surface: &X11Surface, placement: Placement) {
        if surface.is_override_redirect() {
            return;
        }
        if let Some(window) = self.xwindow(surface) {
            if self.placement(&window) == Some(Placement::Fullscreen)
                && matches!(placement, Placement::Maximized | Placement::Floating)
            {
                // A client may change underlying maximize state while in
                // fullscreen; only an explicit unfullscreen request exits.
                if let Some(entry) = self.windows.iter_mut().find(|entry| entry.window == window) {
                    entry.before_fullscreen = placement;
                }
            } else {
                self.place(&window, placement);
            }
        } else {
            // _NET_WM_STATE requests may precede Wayland association.
            // Acknowledge them now; associate_xwindow will apply the geometry.
            match placement {
                Placement::Fullscreen => {
                    let _ = surface.set_fullscreen(true);
                }
                Placement::Maximized => {
                    let _ = surface.set_maximized(true);
                }
                Placement::Floating => {
                    let _ = surface.set_maximized(false);
                }
                _ => {}
            }
        }
    }
    pub(crate) fn raise_xwindow(&mut self, window: &Window) {
        if let Some(surface) = window.x11_surface().filter(|s| !s.is_override_redirect())
            && let Some(wm) = self.x11.xwm.as_mut()
        {
            let _ = wm.raise_window(surface);
        }
    }
}
impl XWaylandShellHandler for Server {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        self.x11
            .shell
            .as_mut()
            .expect("only XWayland has this global")
    }
    fn surface_associated(&mut self, _: XwmId, _: WlSurface, surface: X11Surface) {
        self.associate_xwindow(surface);
    }
}
impl XwmHandler for Server {
    fn xwm_state(&mut self, _: XwmId) -> &mut X11Wm {
        self.x11.xwm.as_mut().expect("registered XWM")
    }
    fn new_window(&mut self, _: XwmId, _: X11Surface) {}
    fn new_override_redirect_window(&mut self, _: XwmId, _: X11Surface) {}
    fn map_window_request(&mut self, _: XwmId, surface: X11Surface) {
        // Avoid unbounded or off-screen initial geometry from X clients.
        let zone = layer_map_for_output(&self.output).non_exclusive_zone();
        let rect = surface.geometry();
        let frame = if crate::x11_frame::wanted(&surface) {
            crate::x11_frame::HEIGHT
        } else {
            0
        };
        let offset = self.sequence.rem_euclid(8) * 32;
        self.sequence = self.sequence.wrapping_add(1);
        let rect = Rectangle::new(
            (zone.loc.x + offset, zone.loc.y + frame + offset).into(),
            rect.size,
        );
        let rect = if crate::x11_frame::ordinary(&surface) {
            crate::x11_frame::constrain_surface(&surface, rect, zone)
        } else {
            crate::x11_frame::constrain_floating(
                rect,
                zone,
                0,
                Default::default(),
                Default::default(),
            )
        };
        if let Err(error) = surface
            .configure(rect)
            .and_then(|_| surface.set_mapped(true))
        {
            eprintln!("X11 map request failed: {error}");
        }
    }
    fn map_window_notify(&mut self, _: XwmId, surface: X11Surface) {
        self.associate_xwindow(surface);
    }
    fn mapped_override_redirect_window(&mut self, _: XwmId, surface: X11Surface) {
        self.associate_xwindow(surface);
    }
    fn unmapped_window(&mut self, _: XwmId, surface: X11Surface) {
        self.remove_xwindow(&surface);
    }
    fn destroyed_window(&mut self, _: XwmId, surface: X11Surface) {
        self.remove_xwindow(&surface);
    }
    fn configure_request(
        &mut self,
        _: XwmId,
        surface: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _: Option<Reorder>,
    ) {
        if surface.is_override_redirect() {
            return;
        }
        let old = surface.geometry();
        if self.xwindow(&surface).is_some_and(|window| {
            self.placement(&window) != Some(Placement::Floating)
                || self.tiled_rect(&window).is_some()
        }) {
            let _ = surface.configure(None);
            return;
        }
        let zone = layer_map_for_output(&self.output).non_exclusive_zone();
        let frame = if crate::x11_frame::wanted(&surface) {
            crate::x11_frame::HEIGHT
        } else {
            0
        };
        let rect = Rectangle::new(
            (
                x.unwrap_or(old.loc.x)
                    .clamp(zone.loc.x, zone.loc.x + zone.size.w.max(1) - 1),
                y.unwrap_or(old.loc.y).clamp(
                    zone.loc.y + frame.min(zone.size.h.max(1) - 1),
                    zone.loc.y + zone.size.h.max(1) - 1,
                ),
            )
                .into(),
            (
                w.map(|n| n.clamp(1, 32768) as i32)
                    .unwrap_or(old.size.w)
                    .clamp(1, 32768),
                h.map(|n| n.clamp(1, 32768) as i32)
                    .unwrap_or(old.size.h)
                    .clamp(1, 32768),
            )
                .into(),
        );
        let rect = if crate::x11_frame::ordinary(&surface) {
            crate::x11_frame::constrain_surface(&surface, rect, zone)
        } else {
            rect
        };
        let _ = surface.configure(rect);
    }
    fn configure_notify(
        &mut self,
        _: XwmId,
        surface: X11Surface,
        geometry: Rectangle<i32, Logical>,
        _: Option<u32>,
    ) {
        if let Some(window) = self.xwindow(&surface)
            && self.placement(&window) == Some(Placement::Floating)
            && self.tiled_rect(&window).is_none()
        {
            if let Some(entry) = self.windows.iter_mut().find(|w| w.window == window)
                && (!entry.restoring_floating || geometry.size == entry.floating.size)
            {
                entry.floating = geometry;
                entry.restoring_floating = false;
            }
            if self
                .space
                .element_location(&window)
                .is_some_and(|loc| loc != geometry.loc)
            {
                let order: Vec<_> = self.space.elements().cloned().collect();
                self.space.map_element(window, geometry.loc, false);
                for previous in order {
                    self.space.raise_element(&previous, false);
                }
            }
        }
    }
    fn property_notify(&mut self, _: XwmId, surface: X11Surface, property: WmWindowProperty) {
        if matches!(
            property,
            WmWindowProperty::MotifHints
                | WmWindowProperty::WindowType
                | WmWindowProperty::NormalHints
        ) && let Some(window) = self.xwindow(&surface)
            && !surface.is_override_redirect()
        {
            if self.tiled_rect(&window).is_some() {
                self.reflow_tiling();
            } else if self.placement(&window) != Some(Placement::Floating) {
                self.apply_manual_placement(&window);
            } else {
                // A floating client opting into decorations must leave its
                // new titlebar reachable even at the work-area top edge.
                let zone = layer_map_for_output(&self.output).non_exclusive_zone();
                let old = surface.geometry();
                if crate::x11_frame::ordinary(&surface) {
                    let rect = crate::x11_frame::constrain_surface(&surface, old, zone);
                    if rect != old {
                        let _ = surface.configure(rect);
                    }
                }
            }
        }
        if let Some(handle) = self
            .xwindow(&surface)
            .and_then(|window| self.windows.iter().find(|w| w.window == window))
            .and_then(|w| w.handle.as_ref())
        {
            if self.lock.active() {
                return;
            }
            handle.send_title(&surface.title());
            handle.send_app_id(&surface.class());
            handle.send_done();
        }
    }
    fn maximize_request(&mut self, _: XwmId, surface: X11Surface) {
        self.place_xwindow(&surface, Placement::Maximized);
    }
    fn unmaximize_request(&mut self, _: XwmId, surface: X11Surface) {
        self.place_xwindow(&surface, Placement::Floating);
    }
    fn fullscreen_request(&mut self, _: XwmId, surface: X11Surface) {
        self.place_xwindow(&surface, Placement::Fullscreen);
    }
    fn unfullscreen_request(&mut self, _: XwmId, surface: X11Surface) {
        if let Some(window) = self.xwindow(&surface) {
            self.leave_fullscreen(&window);
        } else if !surface.is_override_redirect() {
            let _ = surface.set_fullscreen(false);
        }
    }
    fn minimize_request(&mut self, _: XwmId, surface: X11Surface) {
        if let Some(window) = self.xwindow(&surface) {
            self.minimize(&window);
        }
    }
    fn unminimize_request(&mut self, _: XwmId, surface: X11Surface) {
        if let Some(window) = self.xwindow(&surface) {
            self.focus_window(&window);
        }
    }
    fn move_request(&mut self, _: XwmId, surface: X11Surface, _: u32) {
        if let Some((window, start, rect)) = self.valid_x11_drag(&surface, true) {
            self.start_move(window, start, rect);
        }
    }
    fn resize_request(&mut self, _: XwmId, surface: X11Surface, _: u32, edge: ResizeEdge) {
        use ResizeEdge::*;
        let edges = match edge {
            Top => (false, false, true, false),
            Bottom => (false, false, false, true),
            Left => (true, false, false, false),
            Right => (false, true, false, false),
            TopLeft => (true, false, true, false),
            TopRight => (false, true, true, false),
            BottomLeft => (true, false, false, true),
            BottomRight => (false, true, false, true),
        };
        if let Some((window, start, rect)) = self.valid_x11_drag(&surface, false) {
            self.drag = Some(crate::input::Drag::Resize {
                window,
                start,
                rect,
                edges,
            });
        }
    }
    fn disconnected(&mut self, _: XwmId) {
        self.x11.failed = true;
    }
}
delegate_xwayland_shell!(Server);
