//! Authorize popup grabs using a recent actual seat event for the same root.
//! Smithay owns the nested popup stack and pointer/keyboard grab lifetimes.
use crate::server::Server;
use smithay::{
    desktop::{
        PopupGrab, PopupKeyboardGrab, PopupKind, PopupPointerGrab, find_popup_root_surface,
        get_popup_toplevel_coords, layer_map_for_output,
    },
    input::{Seat, pointer::Focus},
    reexports::wayland_server::protocol::{wl_seat::WlSeat, wl_surface::WlSurface},
    utils::{IsAlive, SERIAL_COUNTER, Serial},
    wayland::{
        compositor::get_parent,
        shell::xdg::{PopupSurface, PositionerState},
    },
};
use std::time::{Duration, Instant};

pub(crate) struct InputAuthority {
    pub serial: Serial,
    pub root: WlSurface,
    pub at: Instant,
}

impl Server {
    pub(crate) fn position_popup(&self, popup: &PopupSurface, positioner: PositionerState) {
        let kind = PopupKind::Xdg(popup.clone());
        let output = self.space.output_geometry(&self.output);
        let root = find_popup_root_surface(&kind).ok();
        let root_origin = root
            .as_ref()
            .and_then(|surface| self.window_for(surface))
            .and_then(|window| self.space.element_location(&window))
            .or_else(|| {
                root.as_ref().and_then(|surface| {
                    let map = layer_map_for_output(&self.output);
                    let layer = map.layers().find(|layer| layer.wl_surface() == surface)?;
                    map.layer_geometry(layer).map(|rect| rect.loc)
                })
            });
        let geometry = match (output, root_origin) {
            (Some(mut zone), Some(origin)) => {
                zone.loc -= origin + get_popup_toplevel_coords(&kind);
                positioner.get_unconstrained_geometry(zone)
            }
            _ => positioner.get_geometry(),
        };
        popup.with_pending_state(|state| state.geometry = geometry);
    }

    pub(crate) fn root_surface(&self, surface: &WlSurface) -> WlSurface {
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if let Some(popup) = self
            .xdg
            .popup_surfaces()
            .iter()
            .find(|popup| popup.wl_surface() == &root)
            && let Ok(parent) = find_popup_root_surface(&PopupKind::Xdg(popup.clone()))
        {
            root = parent;
        }
        root
    }

    pub(crate) fn note_input(&mut self, serial: Serial, surface: Option<WlSurface>) {
        self.input_authority =
            surface
                .filter(|surface| surface.alive())
                .map(|surface| InputAuthority {
                    serial,
                    root: self.root_surface(&surface),
                    at: Instant::now(),
                });
    }

    pub(crate) fn refresh_popup_grab(&mut self) {
        if self.popup_grab.as_ref().is_some_and(PopupGrab::has_ended) {
            let grab = self.popup_grab.take().expect("checked popup grab");
            let serial = SERIAL_COUNTER.next_serial();
            if let Some(keyboard) = self.seat.get_keyboard()
                && keyboard.has_grab(grab.serial())
            {
                keyboard.unset_grab(self);
                keyboard.set_focus(
                    self,
                    grab.current_grab().filter(|surface| surface.alive()),
                    serial,
                );
            }
            if let Some(pointer) = self.seat.get_pointer()
                && pointer.has_grab(grab.serial())
            {
                pointer.unset_grab(self, serial, 0);
            }
        }
    }
    pub(crate) fn request_popup_grab(
        &mut self,
        surface: PopupSurface,
        seat: &WlSeat,
        serial: Serial,
    ) {
        if self.lock.active() || self.data_drag.is_some() {
            surface.send_popup_done();
            return;
        }
        let popup = PopupKind::Xdg(surface.clone());
        let Ok(root) = find_popup_root_surface(&popup) else {
            surface.send_popup_done();
            return;
        };
        let authorized = Seat::<Self>::from_resource(seat) == Some(self.seat.clone())
            && self.input_authority.as_ref().is_some_and(|event| {
                event.serial == serial
                    && event.root == root
                    && event.at.elapsed() <= Duration::from_secs(5)
            });
        let mapped_root = self
            .window_for(&root)
            .is_some_and(|window| self.space.element_location(&window).is_some())
            || layer_map_for_output(&self.output)
                .layers()
                .any(|layer| layer.wl_surface() == &root);
        let (Some(keyboard), Some(pointer)) = (self.seat.get_keyboard(), self.seat.get_pointer())
        else {
            surface.send_popup_done();
            return;
        };
        let previous = self
            .popup_grab
            .as_ref()
            .filter(|grab| !grab.has_ended())
            .map(PopupGrab::serial);
        let valid_keyboard =
            !keyboard.is_grabbed() || previous.is_some_and(|old| keyboard.has_grab(old));
        let valid_pointer = !pointer.is_grabbed()
            || pointer.has_grab(serial)
            || previous.is_some_and(|old| pointer.has_grab(old));
        if !authorized || !mapped_root || !valid_keyboard || !valid_pointer {
            surface.send_popup_done();
            return;
        }
        // Consume the event once. A further nested menu needs its own event.
        self.input_authority = None;
        let Ok(grab) = self
            .popups
            .grab_popup(root.into(), popup, &self.seat, serial)
        else {
            surface.send_popup_done();
            return;
        };
        self.finish_drag();
        keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        keyboard.set_focus(self, grab.current_grab(), serial);
        pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        self.popup_grab = Some(grab);
    }
}
