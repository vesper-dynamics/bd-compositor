//! Losing the screen to another console. The kernel takes the display away
//! before libseat tells us, so a frame can be refused while we still look
//! active. That frame is dropped and the pause that follows settles it.
use std::{
    error::Error,
    io,
    time::{Duration, Instant},
};

use smithay::backend::drm::DrmError;

/// A refusal without a console switch behind it is a real failure.
const PATIENCE: Duration = Duration::from_secs(3);

/// Whether the display was refused because we no longer own it.
pub(super) fn refused(error: &(dyn Error + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        if matches!(error.downcast_ref(), Some(DrmError::DeviceInactive))
            || error
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
        {
            return true;
        }
        next = error.source();
    }
    false
}

/// The first refusal still waiting for its pause.
#[derive(Default)]
pub(super) struct Refusal(Option<(Instant, String)>);

impl Refusal {
    pub(super) fn note(&mut self, error: &dyn Error, now: Instant) {
        self.0.get_or_insert_with(|| (now, error.to_string()));
    }
    pub(super) fn settle(&mut self) {
        self.0 = None;
    }
    pub(super) fn waiting(&self) -> bool {
        self.0.is_some()
    }
    /// The original error, once no console switch has explained it in time.
    pub(super) fn unexplained(&self, now: Instant) -> Option<&str> {
        self.0
            .as_ref()
            .filter(|(since, _)| now.saturating_duration_since(*since) > PATIENCE)
            .map(|(_, error)| error.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::backend::drm::GbmBufferedSurfaceError;

    type SurfaceError = GbmBufferedSurfaceError<io::Error>;

    #[test]
    fn only_a_lost_screen_is_a_refusal() {
        assert!(refused(&SurfaceError::DrmError(DrmError::DeviceInactive)));
        // EACCES is what the kernel answers a frame sent after the switch.
        assert!(refused(&SurfaceError::GbmError(
            io::Error::from_raw_os_error(13)
        )));
        for errno in [5, 12, 19, 22] {
            assert!(!refused(&SurfaceError::GbmError(
                io::Error::from_raw_os_error(errno)
            )));
        }
        assert!(!refused(&SurfaceError::DrmError(DrmError::DrmMasterFailed)));
        assert!(!refused(&SurfaceError::NoBuffer));
    }

    #[test]
    fn a_pause_settles_a_refusal_and_silence_reports_the_first_error() {
        let start = Instant::now();
        let mut refusal = Refusal::default();
        refusal.note(&io::Error::other("first"), start);
        refusal.note(&io::Error::other("second"), start + PATIENCE);
        assert!(refusal.waiting());
        assert_eq!(refusal.unexplained(start + PATIENCE), None);
        let late = start + PATIENCE + Duration::from_millis(1);
        assert_eq!(refusal.unexplained(late), Some("first"));
        refusal.settle();
        assert!(!refusal.waiting());
        assert_eq!(refusal.unexplained(late), None);
    }
}
