//! Select a connected display's advertised preferred resolution and refresh.
use smithay::reexports::drm::control::{Mode, ModeTypeFlags};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Timing {
    pub size: (u16, u16),
    pub millihertz: i32,
    pub preferred: bool,
}

fn pick(timings: &[Timing]) -> Option<usize> {
    let preferred = timings
        .iter()
        .find(|t| t.preferred)
        .or_else(|| timings.first())?;
    timings
        .iter()
        .enumerate()
        .filter(|(_, t)| t.size == preferred.size && t.millihertz > 0)
        .max_by_key(|(_, t)| t.millihertz)
        .map(|(index, _)| index)
}

pub(super) fn select(modes: &[Mode]) -> Option<Mode> {
    let timings: Vec<_> = modes
        .iter()
        .map(|mode| {
            let safe = mode.hsync().2 != 0 && mode.vsync().2 != 0;
            Timing {
                size: mode.size(),
                millihertz: if safe {
                    smithay::output::Mode::from(*mode).refresh
                } else {
                    0
                },
                preferred: mode.mode_type().contains(ModeTypeFlags::PREFERRED),
            }
        })
        .collect();
    pick(&timings).map(|index| modes[index])
}

#[test]
fn preferred_resolution_fastest_advertised_mode() {
    let timing = |size, millihertz, preferred| Timing {
        size,
        millihertz,
        preferred,
    };
    assert_eq!(
        pick(&[
            timing((3440, 1440), 60_000, true),
            timing((1920, 1080), 240_000, false),
            timing((3440, 1440), 143_970, false),
            timing((3440, 1440), 120_000, false),
        ]),
        Some(2)
    );
    assert_eq!(pick(&[]), None);
    assert_eq!(pick(&[timing((1920, 1080), 0, true)]), None);
}
