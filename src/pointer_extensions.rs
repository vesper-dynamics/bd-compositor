//! Native-only pointer constraints and real relative motion. Winit's nested
//! backend emits only absolute cursor positions; no host grabs or invented
//! raw deltas are used there.
use crate::server::Server;
use smithay::{
    delegate_pointer_constraints, delegate_relative_pointer,
    input::pointer::{MotionEvent, PointerHandle, RelativeMotionEvent},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Logical, Point, SERIAL_COUNTER},
    wayland::pointer_constraints::{
        PointerConstraint, PointerConstraintsHandler, with_pointer_constraint,
    },
};

#[derive(Default)]
pub(crate) struct PointerExtensions {
    enabled: bool,
    suspended: bool,
    active: Option<Active>,
}
struct Active {
    surface: WlSurface,
    locked: bool,
    // Surface-local. Applied only when the client releases the lock while
    // the same focused, visible surface still owns the cursor.
    hint: Option<Point<f64, Logical>>,
}

impl Server {
    #[cfg(any(feature = "drm", test))]
    pub(crate) fn enable_pointer_extensions(&mut self) {
        if !self.pointer_extensions.enabled {
            let _ = smithay::wayland::pointer_constraints::PointerConstraintsState::new::<Self>(
                &self.dh,
            );
            let _ = smithay::wayland::relative_pointer::RelativePointerManagerState::new::<Self>(
                &self.dh,
            );
            self.pointer_extensions.enabled = true;
        }
    }
    #[cfg(feature = "drm")]
    pub(crate) fn suspend_pointer_extensions(&mut self, suspended: bool) {
        self.pointer_extensions.suspended = suspended;
        if suspended {
            // Native pause clears the physical seat focus and releases input.
            // Don't warp on a VT transition.
            self.pointer_extensions.active = None;
        }
    }
    fn pointer_policy(&self) -> bool {
        self.pointer_extensions.enabled
            && !self.pointer_extensions.suspended
            && !self.lock.active()
            && self.drag.is_none()
            && self.data_drag.is_none()
            && self.popup_grab.is_none()
    }

    fn constraint_origin(
        &self,
        surface: &WlSurface,
        at: Point<f64, Logical>,
    ) -> Option<Point<f64, Logical>> {
        if !self.pointer_policy() || !surface.alive() || !at.x.is_finite() || !at.y.is_finite() {
            return None;
        }
        let hit = self.hit(at)?;
        // Only the current keyboard-focused visible normal window may
        // confine/lock; hidden clients and layer/popup surfaces cannot.
        if hit.surface != *surface || hit.window.is_none() || hit.window != self.focused_window() {
            return None;
        }
        Some(hit.origin)
    }

    fn inside_constraint(
        &self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        at: Point<f64, Logical>,
    ) -> bool {
        let Some(origin) = self.constraint_origin(surface, at) else {
            return false;
        };
        let local = (at - origin).to_i32_floor();
        with_pointer_constraint(surface, pointer, |c| {
            c.is_some_and(|c| c.region().is_none_or(|r| r.contains(local)))
        })
    }

    /// Keep constraint lifetime synchronized with focus, grabs, visibility and
    /// committed region changes even if no new mouse event arrives.
    pub(crate) fn refresh_pointer_extensions(&mut self) {
        if !self.pointer_extensions.enabled {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let at = pointer.current_location();
        let focus = pointer.current_focus();
        if let Some(active) = self.pointer_extensions.active.take() {
            let same_focus = focus.as_ref() == Some(&active.surface);
            let is_active = active.surface.alive()
                && with_pointer_constraint(&active.surface, &pointer, |c| {
                    c.is_some_and(|c| c.is_active())
                });
            if is_active && same_focus && self.inside_constraint(&active.surface, &pointer, at) {
                self.pointer_extensions.active = Some(active);
                return;
            }
            if is_active && same_focus {
                // Smithay applies lifetime/unlock on pointer leave. Clearing
                // focus here avoids sending duplicate unconfined/unlocked
                // events and prevents an invalid lock leaking future input.
                pointer.motion(
                    self,
                    None,
                    &MotionEvent {
                        location: at,
                        serial: SERIAL_COUNTER.next_serial(),
                        time: 0,
                    },
                );
                pointer.frame(self);
                // An implicit button grab may retain focus even when asked
                // to leave. Explicitly deactivate in that case, only once.
                if active.surface.alive() {
                    with_pointer_constraint(&active.surface, &pointer, |constraint| {
                        if let Some(constraint) = constraint.filter(|c| c.is_active()) {
                            constraint.deactivate();
                        }
                    });
                }
                return;
            }
            if !is_active
                && same_focus
                && active.locked
                && let Some(hint) = active.hint
                && let Some(origin) = self.constraint_origin(&active.surface, at)
            {
                let target = origin + hint;
                if self.constraint_origin(&active.surface, target).is_some() {
                    // Only a still-visible, same focused surface, with a
                    // previously validated committed hint, may warp locally.
                    pointer.motion(
                        self,
                        Some((active.surface, origin)),
                        &MotionEvent {
                            location: target,
                            serial: SERIAL_COUNTER.next_serial(),
                            time: 0,
                        },
                    );
                    pointer.frame(self);
                }
                return;
            }
        }
        let Some(surface) = pointer.current_focus() else {
            return;
        };
        if !self.inside_constraint(&surface, &pointer, pointer.current_location()) {
            return;
        }
        let locked = with_pointer_constraint(&surface, &pointer, |constraint| {
            let constraint = constraint?;
            let locked = matches!(&*constraint, PointerConstraint::Locked(_));
            if !constraint.is_active() {
                constraint.activate();
            }
            Some(locked)
        });
        if let Some(locked) = locked {
            self.pointer_extensions.active = Some(Active {
                surface,
                locked,
                hint: None,
            });
        }
    }

    /// Filter absolute movement through an active constraint. A locked pointer
    /// never sends absolute motion; confined motion is clipped conservatively
    /// along the proposed movement and cannot target a different hit surface.
    pub(crate) fn constrain_motion(
        &mut self,
        proposed: Point<f64, Logical>,
    ) -> Option<Point<f64, Logical>> {
        self.refresh_pointer_extensions();
        let Some(active) = self.pointer_extensions.active.as_ref() else {
            return Some(proposed);
        };
        if active.locked {
            return None;
        }
        let pointer = self.seat.get_pointer()?;
        let at = pointer.current_location();
        if self.inside_constraint(&active.surface, &pointer, proposed) {
            return Some(proposed);
        }
        // Approximate boundary from the valid current point. Keep every
        // emitted coordinate in the region/input surface. If the region has
        // holes, a discrete valid endpoint remains allowed by the protocol.
        let mut low = 0.;
        let mut high = 1.;
        for _ in 0..16 {
            let middle = (low + high) / 2.;
            let candidate = at + (proposed - at).upscale(middle);
            if self.inside_constraint(&active.surface, &pointer, candidate) {
                low = middle;
            } else {
                high = middle;
            }
        }
        Some(at + (proposed - at).upscale(low))
    }

    pub(crate) fn pointer_locked(&self) -> bool {
        self.pointer_extensions
            .active
            .as_ref()
            .is_some_and(|active| active.locked)
            && self.pointer_policy()
    }

    /// Preserve backend accelerated AND unaccelerated microsecond deltas.
    pub(crate) fn relative_pointer_motion(
        &mut self,
        delta: Point<f64, Logical>,
        raw: Point<f64, Logical>,
        utime: u64,
    ) {
        if !self.pointer_extensions.enabled
            || self.pointer_extensions.suspended
            || self.lock.active()
        {
            return;
        }
        self.refresh_pointer_extensions();
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let at = pointer.current_location();
        let Some(focus) = pointer.current_focus().filter(IsAlive::alive) else {
            return;
        };
        let hit = self.hit(at);
        let under = hit.as_ref().is_some_and(|hit| hit.surface == focus);
        // An implicit click grab can keep delivering relative input to the
        // visible focused surface even while the cursor crosses another one.
        let root = self.root_surface(&focus);
        let grab_target_visible = pointer.is_grabbed()
            && self
                .window_for(&root)
                .is_some_and(|window| self.space.element_location(&window).is_some());
        if under || grab_target_visible {
            let target = hit.map(|hit| (hit.surface, hit.origin));
            pointer.relative_motion(
                self,
                target,
                &RelativeMotionEvent {
                    delta,
                    delta_unaccel: raw,
                    utime,
                },
            );
            if self.pointer_locked() {
                pointer.frame(self);
            }
        }
    }
}

impl PointerConstraintsHandler for Server {
    fn new_constraint(&mut self, _surface: &WlSurface, _pointer: &PointerHandle<Self>) {
        self.refresh_pointer_extensions();
    }
    fn cursor_position_hint(
        &mut self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        hint: Point<f64, Logical>,
    ) {
        if !self
            .pointer_extensions
            .active
            .as_ref()
            .is_some_and(|a| a.locked && &a.surface == surface)
        {
            return;
        }
        let valid = hint.x.is_finite()
            && hint.y.is_finite()
            && self
                .constraint_origin(surface, pointer.current_location())
                .is_some_and(|origin| self.inside_constraint(surface, pointer, origin + hint));
        if let Some(active) = self.pointer_extensions.active.as_mut() {
            active.hint = valid.then_some(hint);
        }
    }
}
delegate_pointer_constraints!(Server);
delegate_relative_pointer!(Server);
