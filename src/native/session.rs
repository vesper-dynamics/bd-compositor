//! Native seat transition state and input release on VT loss.
use super::scanout::Scanout;
use crate::server::Server;
use smithay::{
    backend::session::libseat::LibSeatSession,
    input::{
        keyboard::FilterResult,
        pointer::{ButtonEvent, MotionEvent},
    },
    reexports::input::Libinput,
    utils::SERIAL_COUNTER,
};
use std::time::{Duration, Instant};
pub(super) struct Runtime {
    pub(super) server: Server,
    pub(super) scanout: Scanout,
    pub(super) input: Libinput,
    pub(super) session: LibSeatSession,
    pub(super) error: Option<String>,
    pub(super) active: bool,
    pub(super) stop: bool,
    pub(super) start: Instant,
    pub(super) frame_interval: Duration,
    pub(super) pending_since: Option<Instant>,
    pub(super) blank_lock_pending: bool,
    pub(super) refusal: super::refusal::Refusal,
    pub(super) buttons: std::collections::BTreeSet<u32>,
}
impl Runtime {
    pub(super) fn fail(&mut self, error: impl std::fmt::Display) {
        self.error = Some(error.to_string());
        self.stop = true;
    }
    /// Drop the frame if another console took the screen; false for any other error.
    pub(super) fn screen_refused(&mut self, error: &(dyn std::error::Error + 'static)) -> bool {
        if !super::refusal::refused(error) {
            return false;
        }
        self.refusal.note(error, Instant::now());
        true
    }
    pub(super) fn pause(&mut self) {
        self.refusal.settle();
        if !self.active {
            // A return to this console was itself interrupted.
            self.scanout.pause();
            return;
        }
        self.active = false;
        self.server.idle.set_output_active(false);
        self.server.suspend_pointer_extensions(true);
        self.server.clear_activation();
        self.server.fail_pending_capture();
        self.input.suspend();
        self.scanout.pause();
        self.server.pending_launch = None;
        self.server.media_keys.clear();
        self.server.overview_requested = false;
        self.server.launcher_requested = false;
        self.server.native_vt = None;

        self.pending_since = None;
        self.blank_lock_pending = false;
        self.server.lock_requested = false;
        self.server
            .cancel_data_drag(self.start.elapsed().as_millis() as u32);
        let serial = SERIAL_COUNTER.next_serial();
        let time = self.start.elapsed().as_millis() as u32;
        if let Some(mut grab) = self.server.popup_grab.take() {
            grab.ungrab(smithay::desktop::PopupUngrabStrategy::All);
        }
        if let Some(keyboard) = self.server.seat.get_keyboard() {
            keyboard.unset_grab(&mut self.server);
            for key in keyboard.pressed_keys() {
                let intercepted = self.server.intercepted.remove(&key.raw());
                keyboard.input::<(), _>(
                    &mut self.server,
                    key,
                    smithay::backend::input::KeyState::Released,
                    serial,
                    time,
                    |_, _, _| {
                        if intercepted {
                            FilterResult::Intercept(())
                        } else {
                            FilterResult::Forward
                        }
                    },
                );
            }
        }
        if let Some(pointer) = self.server.seat.get_pointer() {
            for button in std::mem::take(&mut self.buttons) {
                pointer.button(
                    &mut self.server,
                    &ButtonEvent {
                        button,
                        state: smithay::backend::input::ButtonState::Released,
                        serial,
                        time,
                    },
                );
            }
            pointer.unset_grab(&mut self.server, serial, time);
            pointer.motion(
                &mut self.server,
                None,
                &MotionEvent {
                    location: pointer.current_location(),
                    serial,
                    time,
                },
            );
            pointer.frame(&mut self.server);
        }
        self.server.finish_drag();
        self.server.input_authority = None;
    }
    pub(super) fn resume(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        self.scanout.resume()?;
        self.input.resume().map_err(|_| "libinput resume failed")?;
        self.active = true;
        self.refusal.settle();
        self.server.idle.set_output_active(true);
        self.server.suspend_pointer_extensions(false);
        Ok(())
    }
}
