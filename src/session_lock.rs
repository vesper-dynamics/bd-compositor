//! Single-output lock state. Only explicitly designated private locker clients
//! can bind the global; native acknowledgement is gated on real DRM presentation.
use crate::server::{ClientState, Server};
use smithay::{
    backend::renderer::utils::with_renderer_surface_state,
    desktop::{PopupUngrabStrategy, WindowSurfaceType, utils::under_from_surface_tree},
    input::pointer::{CursorImageStatus, MotionEvent},
    output::Output,
    reexports::{
        wayland_protocols::ext::session_lock::v1::server::{
            ext_session_lock_manager_v1 as manager, ext_session_lock_surface_v1 as surface,
            ext_session_lock_v1 as lock,
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            protocol::wl_surface::WlSurface,
        },
    },
    utils::{IsAlive, Logical, Point, SERIAL_COUNTER, Size},
    wayland::compositor::{BufferAssignment, SurfaceAttributes, get_role, give_role, with_states},
};
use std::collections::VecDeque;
#[cfg(any(test, feature = "drm"))]
use std::sync::Arc;

const ROLE: &str = "ext_session_lock_surface_v1";
struct Committed;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Phase {
    #[default]
    Open,
    Blanking,
    Locked,
    Draining,
    Abandoned,
}

#[derive(Default)]
pub(crate) struct LockState {
    phase: Phase,
    owner: Option<lock::ExtSessionLockV1>,
    surface: Option<LockSurface>,
}

struct LockSurface {
    root: WlSurface,
    object: surface::ExtSessionLockSurfaceV1,
    pending: VecDeque<(u32, Size<i32, Logical>)>,
    ack: Option<Size<i32, Logical>>,
    committed: bool,
}

impl LockState {
    pub(crate) fn active(&self) -> bool {
        self.phase != Phase::Open
    }
    #[cfg(any(test, feature = "drm"))]
    pub(crate) fn awaiting_presentation(&self) -> bool {
        self.phase == Phase::Blanking
    }
    pub(crate) fn surface(&self) -> Option<&WlSurface> {
        let surface = self.surface.as_ref()?;
        (self.phase == Phase::Locked
            && surface.committed
            && surface.root.alive()
            && surface.object.is_alive()
            && self.owner.as_ref().is_some_and(Resource::is_alive))
        .then_some(&surface.root)
    }
    fn owns(&self, object: &lock::ExtSessionLockV1) -> bool {
        self.owner.as_ref() == Some(object)
    }
    fn abandon(&mut self) {
        self.phase = Phase::Abandoned;
        self.owner = None;
        self.surface = None;
    }
}

impl Server {
    #[cfg(test)]
    pub(crate) fn enable_session_lock(&self) {
        // Keep the original minimal protocol test fixture: no data/discovery
        // globals are exposed. Native uses the separately tested revocable data
        // relay and metadata suspension instead.
        self.dh.remove_global::<Self>(self.data.global());
        self.dh.remove_global::<Self>(self.primary.global());
        // Likewise omit toplevel discovery for the whole experimental session;
        // internal handles remain solely for ordinary window layout.
        self.dh.remove_global::<Self>(self.toplevels.global());
        self.register_lock_global();
    }
    #[cfg(any(test, feature = "drm"))]
    pub(crate) fn register_lock_global(&self) {
        self.dh
            .create_global::<Self, manager::ExtSessionLockManagerV1, _>(1, ());
    }
    #[cfg(any(test, feature = "drm"))]
    pub(crate) fn insert_locker(
        &self,
        stream: std::os::unix::net::UnixStream,
    ) -> std::io::Result<()> {
        self.dh.clone().insert_client(
            stream,
            Arc::new(ClientState {
                locker: true,
                ..Default::default()
            }),
        )?;
        Ok(())
    }
    fn begin_lock(&mut self, owner: lock::ExtSessionLockV1) {
        eprintln!("Experimental lock: blanking");
        self.lock_starting = false;
        self.lock_notice = None;
        self.lock.phase = Phase::Blanking;
        self.lock.owner = Some(owner);
        self.fail_pending_capture();
        self.revoke_selections();
        self.pending_launch = None;
        self.media_keys.clear();
        self.overview_requested = false;
        self.launcher_requested = false;
        self.input_authority = None;
        self.clear_activation();
        self.cancel_data_drag(0);
        self.finish_drag();
        if let Some(mut grab) = self.popup_grab.take() {
            grab.ungrab(PopupUngrabStrategy::All);
        }
        self.reset_lock_focus();
    }
    fn reset_lock_focus(&mut self) {
        let serial = SERIAL_COUNTER.next_serial();
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.unset_grab(self, serial, 0);
            pointer.motion(
                self,
                None,
                &MotionEvent {
                    location: pointer.current_location(),
                    serial,
                    time: 0,
                },
            );
            pointer.frame(self);
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.unset_grab(self);
            keyboard.set_focus(self, None, serial);
        }
        self.cursor = CursorImageStatus::Hidden;
    }
    #[cfg(any(test, feature = "drm"))]
    pub(crate) fn lock_presented(&mut self) {
        // Called by backend only after the opaque blank frame is presented.
        if self.lock.phase == Phase::Blanking {
            if let Some(owner) = self.lock.owner.as_ref().filter(|owner| owner.is_alive()) {
                eprintln!("Session lock: opaque blank frame presented");
                owner.locked();
                self.lock.phase = Phase::Locked;
                self.refresh_lock_focus();
            } else {
                self.abandon_lock();
            }
        }
    }
    fn abandon_lock(&mut self) {
        eprintln!("Session lock: abandoned; display remains black until session exit");
        self.lock.abandon();
        self.reset_lock_focus();
    }
    fn unlock(&mut self) {
        eprintln!("Experimental lock: authorized unlock");
        self.lock = LockState {
            phase: Phase::Draining,
            ..Default::default()
        };
        self.reset_lock_focus();
        self.input_authority = None;
        self.refresh_lock_focus();
    }
    fn finish_unlock(&mut self) {
        self.lock = LockState::default();
        self.publish_unlocked_metadata();
        self.cursor = CursorImageStatus::default_named();
        // No normal focus until a fresh click. All lock-held keys/buttons
        // have been released, so re-entry cannot disclose lock input.
    }
    pub(crate) fn refresh_lock_focus(&mut self) {
        if !self.lock.active() {
            return;
        }
        if self.lock.phase == Phase::Draining {
            if self
                .seat
                .get_keyboard()
                .is_none_or(|kbd| kbd.pressed_keys().is_empty())
                && self.lock_buttons.is_empty()
            {
                self.finish_unlock();
            }
            return;
        }
        if self
            .lock
            .surface
            .as_ref()
            .is_some_and(|s| !s.root.alive() || !s.object.is_alive())
        {
            self.lock.surface = None;
            self.reset_lock_focus();
        }
        if self
            .lock
            .owner
            .as_ref()
            .is_some_and(|owner| !owner.is_alive())
        {
            self.abandon_lock();
            return;
        }
        let target = self.lock.surface().cloned().map(Into::into);
        if let Some(keyboard) = self.seat.get_keyboard()
            && keyboard.current_focus() != target
        {
            keyboard.set_focus(self, target, SERIAL_COUNTER.next_serial());
        }
    }
    pub(crate) fn lock_hit(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<i32, Logical>)> {
        under_from_surface_tree(
            self.lock.surface()?,
            location,
            (0, 0),
            WindowSurfaceType::ALL,
        )
    }
    pub(crate) fn configure_lock(&mut self, size: Size<i32, Logical>) {
        let Some(surface) = self.lock.surface.as_mut() else {
            return;
        };
        surface.committed = false;
        if surface.pending.len() >= 32 {
            self.abandon_lock();
            return;
        }
        let serial = SERIAL_COUNTER.next_serial().into();
        surface.pending.push_back((serial, size));
        surface
            .object
            .configure(serial, size.w as u32, size.h as u32);
        self.refresh_lock_focus();
    }
    pub(crate) fn lock_commit(&mut self, root: &WlSurface) -> bool {
        // Track even empty commits to reject already-constructed surfaces.
        with_states(root, |states| {
            states.data_map.insert_if_missing(|| Committed);
        });
        if get_role(root) != Some(ROLE) {
            return false;
        }
        let Some(surface) = self.lock.surface.as_mut().filter(|s| s.root == *root) else {
            return true;
        };
        let Some(size) = surface.ack else {
            surface.object.post_error(
                surface::Error::CommitBeforeFirstAck,
                "Commit before first ack",
            );
            self.abandon_lock();
            return true;
        };
        let actual = with_renderer_surface_state(root, |state| state.surface_size()).flatten();
        if actual != Some(size) {
            let err = if actual.is_none() {
                surface::Error::NullBuffer
            } else {
                surface::Error::DimensionsMismatch
            };
            surface.object.post_error(
                err,
                "Lock surface buffer must match acknowledged dimensions",
            );
            self.abandon_lock();
            return true;
        }
        let current = self
            .space
            .output_geometry(&self.output)
            .map(|rect| rect.size);
        surface.committed = current == Some(size) && surface.pending.is_empty();
        self.refresh_lock_focus();
        true
    }
}

impl GlobalDispatch<manager::ExtSessionLockManagerV1, ()> for Server {
    fn can_view(client: Client, _: &()) -> bool {
        client
            .get_data::<ClientState>()
            .is_some_and(|data| data.locker)
    }
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<manager::ExtSessionLockManagerV1>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}

impl Dispatch<manager::ExtSessionLockManagerV1, ()> for Server {
    fn request(
        state: &mut Self,
        client: &Client,
        _: &manager::ExtSessionLockManagerV1,
        request: manager::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let manager::Request::Lock { id } = request {
            let lock = init.init(id, ());
            if state.lock.active()
                || !client
                    .get_data::<ClientState>()
                    .is_some_and(|data| data.locker)
            {
                lock.finished();
            } else {
                state.begin_lock(lock);
            }
        }
    }
}

impl Dispatch<lock::ExtSessionLockV1, ()> for Server {
    fn request(
        state: &mut Self,
        _: &Client,
        object: &lock::ExtSessionLockV1,
        request: lock::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            lock::Request::UnlockAndDestroy => {
                if state.lock.owns(object) && state.lock.phase == Phase::Locked {
                    state.unlock();
                } else {
                    object.post_error(
                        lock::Error::InvalidUnlock,
                        "Lock has not been presented or is not yours",
                    );
                }
            }
            lock::Request::Destroy => {
                if state.lock.owns(object) {
                    if state.lock.phase == Phase::Locked {
                        object.post_error(
                            lock::Error::InvalidDestroy,
                            "Locked session requires unlock_and_destroy",
                        );
                    }
                    state.abandon_lock();
                }
            }
            lock::Request::GetLockSurface {
                id,
                surface,
                output,
            } => {
                if !state.lock.owns(object) {
                    // Denied locks can still have in-flight surface requests;
                    // initialize but never render or focus such a surface.
                    init.init(id, ());
                    return;
                }
                if Output::from_resource(&output).as_ref() != Some(&state.output)
                    || state
                        .lock
                        .surface
                        .as_ref()
                        .is_some_and(|s| s.object.is_alive() && s.root.alive())
                {
                    object.post_error(
                        lock::Error::DuplicateOutput,
                        "Unknown or duplicate lock output",
                    );
                    return;
                }
                let has_buffer = with_states(&surface, |states| {
                    let mut attrs = states.cached_state.get::<SurfaceAttributes>();
                    states.data_map.get::<Committed>().is_some()
                        || matches!(attrs.current().buffer, Some(BufferAssignment::NewBuffer(_)))
                        || matches!(attrs.pending().buffer, Some(BufferAssignment::NewBuffer(_)))
                });
                if has_buffer {
                    object.post_error(
                        lock::Error::AlreadyConstructed,
                        "Surface already committed or has a buffer",
                    );
                    return;
                }
                if give_role(&surface, ROLE).is_err() {
                    object.post_error(lock::Error::Role, "Surface already has a role");
                    return;
                }
                let resource = init.init(id, ());
                state.lock.surface = Some(LockSurface {
                    root: surface,
                    object: resource,
                    pending: VecDeque::new(),
                    ack: None,
                    committed: false,
                });
                if let Some(rect) = state.space.output_geometry(&state.output) {
                    state.configure_lock(rect.size);
                }
            }
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _: smithay::reexports::wayland_server::backend::ClientId,
        object: &lock::ExtSessionLockV1,
        _: &(),
    ) {
        if state.lock.owns(object) {
            state.abandon_lock();
        }
    }
}

impl Dispatch<surface::ExtSessionLockSurfaceV1, ()> for Server {
    fn request(
        state: &mut Self,
        _: &Client,
        object: &surface::ExtSessionLockSurfaceV1,
        request: surface::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let Some(surface) = state.lock.surface.as_mut().filter(|s| s.object == *object) else {
            return;
        };
        match request {
            surface::Request::AckConfigure { serial } => {
                if let Some(index) = surface.pending.iter().position(|entry| entry.0 == serial) {
                    let (_, size) = surface.pending[index];
                    surface.pending.drain(..=index);
                    surface.ack = Some(size);
                    surface.committed = false;
                    state.refresh_lock_focus();
                } else {
                    object.post_error(surface::Error::InvalidSerial, "Invalid configure serial");
                    state.abandon_lock();
                }
            }
            surface::Request::Destroy => {
                state.lock.surface = None;
                state.reset_lock_focus();
            }
            _ => {}
        }
    }
    fn destroyed(
        state: &mut Self,
        _: smithay::reexports::wayland_server::backend::ClientId,
        object: &surface::ExtSessionLockSurfaceV1,
        _: &(),
    ) {
        if state
            .lock
            .surface
            .as_ref()
            .is_some_and(|s| s.object.id() == object.id())
        {
            state.lock.surface = None;
            state.reset_lock_focus();
        }
    }
}
