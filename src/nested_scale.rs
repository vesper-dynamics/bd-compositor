//! Explicit nested output scale, expressed as bounded 120ths (the
//! fractional-scale protocol's units). No native or host setting is changed.
use smithay::{
    output::Scale,
    utils::{Logical, Point, Size},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NestedScale(u16);
impl Default for NestedScale {
    fn default() -> Self {
        Self(120)
    }
}
impl NestedScale {
    pub(crate) fn parse(text: &str) -> Result<Self, &'static str> {
        // Decimal only, no nonfinite values, arbitrary exponents or signs.
        if text.is_empty()
            || text.len() > 16
            || !text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'.')
        {
            return Err("scale must be a decimal from 1 to 3 in steps of 1/120");
        }
        let value = text.parse::<f64>().map_err(|_| "invalid scale")?;
        let units = value * 120.;
        let rounded = units.round();
        if !value.is_finite()
            || !(1. ..=3.).contains(&value)
            || !(120. ..=360.).contains(&rounded)
            || (units - rounded).abs() > 0.000_001
        {
            return Err("scale must be a decimal from 1 to 3 in steps of 1/120");
        }
        Ok(Self(rounded as u16))
    }
    pub(crate) fn output_scale(self) -> Scale {
        if self.0.is_multiple_of(120) {
            Scale::Integer(i32::from(self.0 / 120))
        } else {
            Scale::Fractional(f64::from(self.0) / 120.)
        }
    }
}
#[test]
fn validates_rational_scales() {
    assert_eq!(NestedScale::parse("1").unwrap(), NestedScale::default());
    assert_eq!(NestedScale::parse("1.25").unwrap().0, 150);
    assert_eq!(NestedScale::parse("1.333333333").unwrap().0, 160);
    assert_eq!(NestedScale::parse("3").unwrap().0, 360);
    for invalid in [
        "0.99", "3.01", "1.123456", "NaN", "inf", "1e0", "", "+1", "1.2.5",
    ] {
        assert!(NestedScale::parse(invalid).is_err(), "{invalid}");
    }
}

/// Absolute backend position is in physical framebuffer pixels. The
/// compositor's seat uses logical units, including fractional positions.
pub(crate) fn pointer_from_physical(
    pixels: Point<f64, Logical>,
    physical: Size<i32, Logical>,
    scale: f64,
) -> Point<f64, Logical> {
    (
        (pixels.x / scale).clamp(0., logical_last_pixel(physical.w, scale)),
        (pixels.y / scale).clamp(0., logical_last_pixel(physical.h, scale)),
    )
        .into()
}
#[test]
fn pointer_transform_uses_fractional_scale_not_rounded_logical_extent() {
    let size = (1280, 764).into();
    let position = pointer_from_physical((100., 250.).into(), size, 1.25);
    assert_eq!(position, (80., 200.).into());
    let edge = pointer_from_physical((1280., 764.).into(), size, 1.25);
    assert_eq!(edge, (1023.2, 610.4).into());
}

pub(crate) fn logical_last_pixel(physical: i32, scale: f64) -> f64 {
    let last_physical = f64::from((physical - 1).max(0)) / scale;
    let logical_extent = (f64::from(physical) / scale).round();
    last_physical.min((logical_extent - 0.000_001).max(0.))
}
