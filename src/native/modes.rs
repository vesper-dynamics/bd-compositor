//! Select a connected display's advertised preferred resolution and refresh.
use smithay::reexports::drm::control::{Mode, ModeTypeFlags};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Timing {
    pub size: (u16, u16),
    pub millihertz: i32,
    pub preferred: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RequestedMode {
    size: (u16, u16),
    millihertz: i32,
    nominal: bool,
}
impl RequestedMode {
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        let invalid = "invalid --mode; expected WIDTHxHEIGHT@HZ (e.g. 3440x1440@144 or @143.970)";
        let (size, hz) = value.split_once('@').ok_or(invalid)?;
        let (w, h) = size.split_once('x').ok_or(invalid)?;
        let dimension = |n: &str| n.parse::<u16>().ok().filter(|v| (1..=32768).contains(v));
        let size = (dimension(w).ok_or(invalid)?, dimension(h).ok_or(invalid)?);
        let (whole, frac) = hz.split_once('.').unwrap_or((hz, ""));
        let nominal = !hz.contains('.');
        if whole.is_empty()
            || !whole.bytes().all(|b| b.is_ascii_digit())
            || (!nominal
                && (frac.is_empty() || frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit())))
        {
            return Err(invalid);
        }
        let milli = whole
            .parse::<i32>()
            .ok()
            .and_then(|n| n.checked_mul(1000))
            .ok_or(invalid)?;
        let fraction = if nominal {
            0
        } else {
            frac.parse::<i32>().map_err(|_| invalid)? * 10_i32.pow(3 - frac.len() as u32)
        };
        let millihertz = milli
            .checked_add(fraction)
            .filter(|r| *r > 0)
            .ok_or(invalid)?;
        Ok(Self {
            size,
            millihertz,
            nominal,
        })
    }
}
fn pick(timings: &[Timing], requested: Option<RequestedMode>) -> Option<usize> {
    if let Some(req) = requested {
        return timings
            .iter()
            .enumerate()
            .filter(|(_, t)| t.size == req.size && t.millihertz > 0)
            .filter_map(|(i, t)| {
                let diff = t.millihertz.abs_diff(req.millihertz);
                (diff == 0 || (req.nominal && diff < 500)).then_some((i, diff, t.preferred))
            })
            .min_by_key(|(_, diff, preferred)| (*diff, !*preferred))
            .map(|(i, _, _)| i);
    }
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

pub(super) fn select(modes: &[Mode], requested: Option<RequestedMode>) -> Option<Mode> {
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
    pick(&timings, requested).map(|index| modes[index])
}

#[test]
fn preferred_resolution_fastest_advertised_mode() {
    let timing = |size, millihertz, preferred| Timing {
        size,
        millihertz,
        preferred,
    };
    assert_eq!(
        pick(
            &[
                timing((3440, 1440), 60_000, true),
                timing((1920, 1080), 240_000, false),
                timing((3440, 1440), 143_970, false),
                timing((3440, 1440), 120_000, false),
            ],
            None
        ),
        Some(2)
    );
    assert_eq!(pick(&[], None), None);
    assert_eq!(pick(&[timing((1920, 1080), 0, true)], None), None);
}

#[test]
fn explicit_modes_never_fall_back() {
    let timings = [
        Timing {
            size: (3440, 1440),
            millihertz: 143970,
            preferred: false,
        },
        Timing {
            size: (3440, 1440),
            millihertz: 120000,
            preferred: true,
        },
        Timing {
            size: (1920, 1080),
            millihertz: 144000,
            preferred: false,
        },
    ];
    let pick_mode = |value| pick(&timings, Some(RequestedMode::parse(value).unwrap()));
    assert_eq!(pick_mode("3440x1440@144"), Some(0));
    assert_eq!(pick_mode("3440x1440@143.970"), Some(0));
    assert_eq!(pick_mode("3440x1440@144.000"), None);
    assert_eq!(pick_mode("3440x1440@75"), None);
    assert_eq!(pick_mode("1920x1080@144"), Some(2));
    for bad in [
        "x1440@144",
        "3440x0@144",
        "3440x1440@0",
        "3440x1440@-144",
        "3440x1440@144.",
        "3440x1440@144.0001",
        "3440x1440@144Hz",
    ] {
        assert!(RequestedMode::parse(bad).is_err(), "{bad}");
    }
}
