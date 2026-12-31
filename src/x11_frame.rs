//! Compositor-owned title strip for ordinary X11 clients that request WM
//! decorations. Space and X11 always retain client coordinates; frame geometry
//! is converted at the policy boundary so snap/grid never overlap.
use crate::{server::Server, window_state::Placement};
use smithay::{
    desktop::Window,
    utils::{Logical, Point, Rectangle, Size},
    xwayland::{X11Surface, xwm::WmWindowType},
};

pub(crate) const HEIGHT: i32 = 30;
const BUTTON: i32 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameAction {
    Move,
    Minimize,
    Maximize,
    Close,
}

pub(crate) fn ordinary(surface: &X11Surface) -> bool {
    !surface.is_override_redirect()
        && matches!(
            surface.window_type(),
            None | Some(WmWindowType::Normal | WmWindowType::Dialog | WmWindowType::Utility)
        )
}

pub(crate) fn wanted(surface: &X11Surface) -> bool {
    ordinary(surface) && !surface.is_decorated()
}

/// Bound client-requested floating geometry to the usable output. Preserve
/// an application's hard minimum; if it physically cannot fit, align the
/// right edge (window actions) and top edge (drag region) inside the output.
pub(crate) fn constrain_floating(
    rect: Rectangle<i32, Logical>,
    zone: Rectangle<i32, Logical>,
    frame: i32,
    min: Size<i32, Logical>,
    max: Size<i32, Logical>,
) -> Rectangle<i32, Logical> {
    let dimension = |requested: i32, available: i32, min: i32, max: i32| {
        let min = min.clamp(1, 32768);
        let max = if max > 0 {
            max.clamp(min, 32768)
        } else {
            32768
        };
        requested.clamp(min, available.max(min).min(max))
    };
    let frame = frame.min((zone.size.h - 1).max(0));
    let w = dimension(rect.size.w, zone.size.w, min.w, max.w);
    let h = dimension(rect.size.h, zone.size.h - frame, min.h, max.h);
    let right = zone.loc.x + zone.size.w;
    let top = zone.loc.y + frame;
    let left = if w > zone.size.w {
        right - w
    } else {
        rect.loc.x.clamp(zone.loc.x, right - w)
    };
    let y = rect
        .loc
        .y
        .clamp(top, (zone.loc.y + zone.size.h - h).max(top));
    Rectangle::new((left, y).into(), (w, h).into())
}

pub(crate) fn constrain_surface(
    surface: &X11Surface,
    rect: Rectangle<i32, Logical>,
    zone: Rectangle<i32, Logical>,
) -> Rectangle<i32, Logical> {
    constrain_floating(
        rect,
        zone,
        if wanted(surface) { HEIGHT } else { 0 },
        surface.min_size().unwrap_or_default(),
        surface.max_size().unwrap_or_default(),
    )
}

pub(crate) fn outer(mut client: Rectangle<i32, Logical>, height: i32) -> Rectangle<i32, Logical> {
    client.loc.y -= height;
    client.size.h += height;
    client
}

pub(crate) fn inner(mut frame: Rectangle<i32, Logical>, height: i32) -> Rectangle<i32, Logical> {
    let height = height.min((frame.size.h - 1).max(0));
    frame.loc.y += height;
    frame.size.h -= height;
    frame
}

impl Server {
    pub(crate) fn frame_height(&self, window: &Window) -> i32 {
        if self.placement(window) != Some(Placement::Fullscreen)
            && window.x11_surface().is_some_and(wanted)
        {
            HEIGHT
        } else {
            0
        }
    }

    pub(crate) fn frame_rect(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let height = self.frame_height(window);
        let client = self.space.element_geometry(window)?;
        (height > 0 && client.size.w > 0).then(|| {
            Rectangle::new(
                (client.loc.x, client.loc.y - height).into(),
                (client.size.w, height).into(),
            )
        })
    }
}

pub(crate) fn action(
    rect: Rectangle<i32, Logical>,
    at: Point<f64, Logical>,
) -> Option<FrameAction> {
    if !rect.to_f64().contains(at) {
        return None;
    }
    let distance = f64::from(rect.loc.x + rect.size.w) - at.x;
    Some(if distance <= f64::from(BUTTON) {
        FrameAction::Close
    } else if distance <= f64::from(2 * BUTTON) {
        FrameAction::Maximize
    } else if distance <= f64::from(3 * BUTTON) {
        FrameAction::Minimize
    } else {
        FrameAction::Move
    })
}

/// Simple pixel-aligned control glyphs; no new font/rendering dependencies.
pub(crate) fn glyphs(
    rect: Rectangle<i32, Logical>,
    maximized: bool,
) -> Vec<Rectangle<i32, Logical>> {
    let y = rect.loc.y + rect.size.h / 2 - 5;
    let mut result = Vec::new();
    let mut add = |x: i32, y: i32, w: i32, h: i32| {
        if let Some(r) = Rectangle::new((x, y).into(), (w, h).into()).intersection(rect) {
            result.push(r);
        }
    };
    let right = rect.loc.x + rect.size.w;
    let close = right - BUTTON / 2 - 5;
    for i in 0..10 {
        add(close + i, y + i, 2, 2);
        add(close + 9 - i, y + i, 2, 2);
    }
    let max = close - BUTTON;
    add(max, y, 11, 2);
    add(max, y + 9, 11, 2);
    add(max, y, 2, 11);
    add(max + 9, y, 2, 11);
    if maximized {
        add(max + 3, y - 3, 11, 1);
        add(max + 13, y - 3, 1, 11);
    }
    add(max - BUTTON, y + 9, 11, 2);
    result
}

#[test]
fn frame_geometry_round_trip_and_buttons() {
    let rect = Rectangle::new((20, 40).into(), (500, 300).into());
    assert_eq!(inner(outer(rect, HEIGHT), HEIGHT), rect);
    let bar = Rectangle::new((0, 0).into(), (500, HEIGHT).into());
    assert_eq!(action(bar, (485., 15.).into()), Some(FrameAction::Close));
    assert_eq!(action(bar, (455., 15.).into()), Some(FrameAction::Maximize));
    assert_eq!(action(bar, (425., 15.).into()), Some(FrameAction::Minimize));
    assert_eq!(action(bar, (200., 15.).into()), Some(FrameAction::Move));
    assert_eq!(action(bar, (200., 40.).into()), None);
}

#[test]
fn floating_video_fits_work_area_and_minimum_keeps_title_actions_reachable() {
    let zone = Rectangle::new((0, 46).into(), (1280, 700).into());
    let oversized = Rectangle::new((300, 200).into(), (1920, 1040).into());
    let fitted = constrain_floating(oversized, zone, HEIGHT, Size::default(), Size::default());
    assert_eq!(outer(fitted, HEIGHT), zone);
    let constrained =
        constrain_floating(oversized, zone, HEIGHT, (1500, 900).into(), Size::default());
    assert_eq!(constrained.size, (1500, 900).into());
    assert_eq!(constrained.loc.x + constrained.size.w, 1280);
    assert_eq!(constrained.loc.y - HEIGHT, 46);
    let small = Rectangle::new((1100, 600).into(), (300, 200).into());
    assert!(zone.contains_rect(outer(
        constrain_floating(small, zone, HEIGHT, Size::default(), Size::default()),
        HEIGHT
    )));
}
