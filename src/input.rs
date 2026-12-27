//! Route nested pointer and keyboard events to the actual topmost hit surface.
//! No global shortcuts or physical input ownership are installed.
use crate::server::Server;
use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, ButtonState, Event, InputEvent, KeyboardKeyEvent,
        PointerAxisEvent, PointerButtonEvent,
    },
    backend::winit::WinitInput,
    desktop::{Window, WindowSurfaceType, layer_map_for_output},
    input::{
        keyboard::FilterResult,
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Logical, Point, SERIAL_COUNTER, Size},
    wayland::shell::wlr_layer::Layer,
};

pub(crate) struct MoveDrag {
    pub window: Window,
    pub start: Point<f64, Logical>,
    pub origin: Point<i32, Logical>,
}

struct Hit {
    surface: WlSurface,
    origin: Point<f64, Logical>,
    keyboard: Option<WlSurface>,
    window: Option<smithay::desktop::Window>,
}
impl Server {
    fn layer_hit(&self, location: Point<f64, Logical>, layers: &[Layer]) -> Option<Hit> {
        let map = layer_map_for_output(&self.output);
        for &kind in layers {
            if let Some(layer) = map.layer_under(kind, location)
                && let Some(origin) = map
                    .layer_geometry(layer)
                    .map(|geometry| geometry.loc - layer.bbox().loc)
                && let Some((surface, offset)) =
                    layer.surface_under(location - origin.to_f64(), WindowSurfaceType::ALL)
            {
                return Some(Hit {
                    surface,
                    origin: (origin + offset).to_f64(),
                    keyboard: layer
                        .can_receive_keyboard_focus()
                        .then(|| layer.wl_surface().clone()),
                    window: None,
                });
            }
        }
        None
    }
    fn hit(&self, location: Point<f64, Logical>) -> Option<Hit> {
        if let Some(hit) = self.layer_hit(location, &[Layer::Overlay, Layer::Top]) {
            return Some(hit);
        }
        if let Some((window, origin)) = self.space.element_under(location)
            && let Some((surface, offset)) =
                window.surface_under(location - origin.to_f64(), WindowSurfaceType::ALL)
        {
            return Some(Hit {
                surface,
                origin: (origin + offset).to_f64(),
                keyboard: window.toplevel().map(|top| top.wl_surface().clone()),
                window: Some(window.clone()),
            });
        }
        self.layer_hit(location, &[Layer::Bottom, Layer::Background])
    }
    fn motion(&mut self, location: Point<f64, Logical>, time: u32) {
        let pointer = self.seat.get_pointer().expect("registered nested pointer");
        if let Some(drag) = &self.drag {
            if pointer.is_grabbed() && drag.window.alive() {
                let zone = layer_map_for_output(&self.output).non_exclusive_zone();
                let delta = (location - drag.start).to_i32_round();
                let target = drag.origin + delta;
                let at = (
                    target
                        .x
                        .clamp(zone.loc.x, zone.loc.x + zone.size.w.max(1) - 1),
                    target
                        .y
                        .clamp(zone.loc.y, zone.loc.y + zone.size.h.max(1) - 1),
                );
                self.space.map_element(drag.window.clone(), at, true);
            } else {
                self.drag = None;
            }
        }
        let hit = self.hit(location).map(|hit| (hit.surface, hit.origin));
        pointer.motion(
            self,
            hit,
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.frame(self);
    }
    pub(crate) fn input(&mut self, event: InputEvent<WinitInput>, size: Size<i32, Logical>) {
        match event {
            InputEvent::Keyboard { event } => {
                let keyboard = self
                    .seat
                    .get_keyboard()
                    .expect("registered nested keyboard");
                keyboard.input::<(), _>(
                    self,
                    event.key_code(),
                    event.state(),
                    SERIAL_COUNTER.next_serial(),
                    event.time_msec(),
                    |_, _, _| FilterResult::Forward,
                );
            }
            InputEvent::PointerMotionAbsolute { event } => {
                self.motion(event.position_transformed(size), event.time_msec())
            }
            InputEvent::PointerButton { event } => {
                let pointer = self.seat.get_pointer().expect("registered nested pointer");
                let serial = SERIAL_COUNTER.next_serial();
                if event.state() == ButtonState::Pressed
                    && let Some(hit) = self.hit(pointer.current_location())
                {
                    if let Some(window) = hit.window {
                        self.space.raise_element(&window, true);
                    }
                    if let Some(focus) = hit.keyboard {
                        self.seat
                            .get_keyboard()
                            .expect("registered nested keyboard")
                            .set_focus(self, Some(focus), serial);
                    }
                }
                pointer.button(
                    self,
                    &ButtonEvent {
                        button: event.button_code(),
                        state: event.state(),
                        serial,
                        time: event.time_msec(),
                    },
                );
                pointer.frame(self);
                if !pointer.is_grabbed() {
                    self.drag = None;
                }
            }
            InputEvent::PointerAxis { event } => {
                let pointer = self.seat.get_pointer().expect("registered nested pointer");
                let mut frame = AxisFrame::new(event.time_msec()).source(event.source());
                for axis in [Axis::Horizontal, Axis::Vertical] {
                    frame = frame.relative_direction(axis, event.relative_direction(axis));
                    if let Some(amount) = event.amount(axis) {
                        frame = frame.value(axis, amount);
                    }
                    if let Some(discrete) = event.amount_v120(axis) {
                        frame = frame.v120(axis, discrete as i32);
                    }
                    if event.amount(axis) == Some(0.) {
                        frame = frame.stop(axis);
                    }
                }
                pointer.axis(self, frame);
                pointer.frame(self);
            }
            _ => {}
        }
    }
}
