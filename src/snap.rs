//! Deliberate edge snapping for floating workspaces. Policy is independent of
//! pointer delivery, configure requests and rendering.
use crate::window_state::Placement;
use smithay::utils::{Logical, Point, Rectangle};

/// Physical screen edge in logical coordinates; placement always fits the
/// usable work area (panels and docks may reserve space).
pub(crate) fn target(
    pointer: Point<f64, Logical>,
    output: Rectangle<i32, Logical>,
) -> Option<Placement> {
    let x = pointer.x - f64::from(output.loc.x);
    let y = pointer.y - f64::from(output.loc.y);
    let w = f64::from(output.size.w);
    let h = f64::from(output.size.h);
    if w < 2. || h < 2. || x < 0. || y < 0. || x >= w || y >= h {
        return None;
    }
    // Corners win over halves. Reaching the top centre maximizes.
    let edge = 12.;
    let corner = 32.;
    let left = x < edge;
    let right = x >= w - edge;
    let top = y < edge;
    let bottom = y >= h - edge;
    if (left && y < corner) || (top && x < corner) {
        Some(Placement::TopLeft)
    } else if (right && y < corner) || (top && x >= w - corner) {
        Some(Placement::TopRight)
    } else if (left && y >= h - corner) || (bottom && x < corner) {
        Some(Placement::BottomLeft)
    } else if (right && y >= h - corner) || (bottom && x >= w - corner) {
        Some(Placement::BottomRight)
    } else if left {
        Some(Placement::Left)
    } else if right {
        Some(Placement::Right)
    } else if top {
        Some(Placement::Maximized)
    } else {
        None
    }
}
/// Exact odd-pixel-safe zone partition.
pub(crate) fn rectangle(
    placement: Placement,
    work: Rectangle<i32, Logical>,
) -> Option<Rectangle<i32, Logical>> {
    use Placement::*;
    if placement == Maximized {
        return Some(work);
    }
    let half_w = (work.size.w / 2).max(1);
    let half_h = (work.size.h / 2).max(1);
    let left = matches!(placement, Left | TopLeft | BottomLeft);
    let right = matches!(placement, Right | TopRight | BottomRight);
    if !left && !right {
        return None;
    }
    let top = matches!(placement, TopLeft | TopRight);
    let bottom = matches!(placement, BottomLeft | BottomRight);
    let x = work.loc.x + if right { half_w } else { 0 };
    let y = work.loc.y + if bottom { half_h } else { 0 };
    let w = if left {
        half_w
    } else {
        (work.size.w - half_w).max(1)
    };
    let h = if top {
        half_h
    } else if bottom {
        (work.size.h - half_h).max(1)
    } else {
        work.size.h
    };
    Some(Rectangle::new((x, y).into(), (w, h).into()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn half_quarter_maximize_and_reserved_area() {
        let output = Rectangle::new((0, 0).into(), (3441, 1441).into());
        let work = Rectangle::new((0, 52).into(), (3441, 1331).into());
        for (point, expected) in [
            ((0., 720.), Placement::Left),
            ((3440., 700.), Placement::Right),
            ((0., 0.), Placement::TopLeft),
            ((3440., 0.), Placement::TopRight),
            ((0., 1440.), Placement::BottomLeft),
            ((3440., 1440.), Placement::BottomRight),
            ((1700., 0.), Placement::Maximized),
        ] {
            assert_eq!(target(point.into(), output), Some(expected));
        }
        assert_eq!(target((1700., 700.).into(), output), None);
        let right_top = rectangle(Placement::TopRight, work).unwrap();
        let right_bottom = rectangle(Placement::BottomRight, work).unwrap();
        assert_eq!(right_top.loc, (1720, 52).into());
        assert_eq!(right_top.size.w, 1721);
        assert_eq!(right_top.size.h + right_bottom.size.h, work.size.h);
        assert_eq!(right_bottom.loc.y, right_top.loc.y + right_top.size.h);
        assert_eq!(rectangle(Placement::Maximized, work), Some(work));
    }
}
