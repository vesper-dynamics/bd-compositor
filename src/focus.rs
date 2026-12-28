//! Keyboard focus includes the actual X11 target so Smithay sends ICCCM
//! input focus and WM_TAKE_FOCUS, not just Wayland keyboard events.
use crate::server::Server;
use smithay::{
    backend::input::KeyState,
    desktop::{PopupKind, Window},
    input::{
        Seat,
        keyboard::{KeyboardTarget, KeysymHandle, ModifiersState},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Serial},
    wayland::seat::WaylandFocus,
    xwayland::X11Surface,
};
use std::borrow::Cow;

/// A Wayland surface or its associated X11 window.
#[derive(Clone, Debug, PartialEq)]
pub enum KeyboardFocus {
    /// A native Wayland client.
    Wayland(WlSurface),
    /// An XWayland client with its paired surface.
    X11(Box<X11Surface>, WlSurface),
}
impl KeyboardFocus {
    pub(crate) fn from_window(window: &Window) -> Option<Self> {
        if let Some(x11) = window.x11_surface() {
            return x11
                .wl_surface()
                .map(|wl| Self::X11(Box::new(x11.clone()), wl));
        }
        window
            .toplevel()
            .map(|top| Self::Wayland(top.wl_surface().clone()))
    }
    pub(crate) fn surface(&self) -> &WlSurface {
        match self {
            Self::Wayland(wl) | Self::X11(_, wl) => wl,
        }
    }
}
impl From<WlSurface> for KeyboardFocus {
    fn from(value: WlSurface) -> Self {
        Self::Wayland(value)
    }
}
impl From<PopupKind> for KeyboardFocus {
    fn from(value: PopupKind) -> Self {
        Self::Wayland(value.wl_surface().clone())
    }
}
impl From<KeyboardFocus> for WlSurface {
    fn from(value: KeyboardFocus) -> Self {
        value.surface().clone()
    }
}
impl IsAlive for KeyboardFocus {
    fn alive(&self) -> bool {
        self.surface().alive()
            && match self {
                Self::Wayland(_) => true,
                Self::X11(x11, _) => x11.alive(),
            }
    }
}
impl WaylandFocus for KeyboardFocus {
    fn wl_surface(&self) -> Option<Cow<'_, WlSurface>> {
        Some(Cow::Borrowed(self.surface()))
    }
}
impl KeyboardTarget<Server> for KeyboardFocus {
    fn enter(
        &self,
        seat: &Seat<Server>,
        data: &mut Server,
        keys: Vec<KeysymHandle<'_>>,
        serial: Serial,
    ) {
        match self {
            Self::Wayland(wl) => KeyboardTarget::enter(wl, seat, data, keys, serial),
            Self::X11(x11, _) => KeyboardTarget::enter(x11.as_ref(), seat, data, keys, serial),
        }
    }
    fn leave(&self, seat: &Seat<Server>, data: &mut Server, serial: Serial) {
        match self {
            Self::Wayland(wl) => KeyboardTarget::leave(wl, seat, data, serial),
            Self::X11(x11, _) => KeyboardTarget::leave(x11.as_ref(), seat, data, serial),
        }
    }
    fn key(
        &self,
        seat: &Seat<Server>,
        data: &mut Server,
        key: KeysymHandle<'_>,
        state: KeyState,
        serial: Serial,
        time: u32,
    ) {
        match self {
            Self::Wayland(wl) => KeyboardTarget::key(wl, seat, data, key, state, serial, time),
            Self::X11(x11, _) => {
                KeyboardTarget::key(x11.as_ref(), seat, data, key, state, serial, time)
            }
        }
    }
    fn modifiers(
        &self,
        seat: &Seat<Server>,
        data: &mut Server,
        mods: ModifiersState,
        serial: Serial,
    ) {
        match self {
            Self::Wayland(wl) => KeyboardTarget::modifiers(wl, seat, data, mods, serial),
            Self::X11(x11, _) => KeyboardTarget::modifiers(x11.as_ref(), seat, data, mods, serial),
        }
    }
}
