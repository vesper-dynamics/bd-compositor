//! Route backend input to the actual topmost hit surface.
//! Native VT shortcuts are enabled only by the explicit native backend.
use crate::{
    server::Server,
    window_state::{Placement, resize_rect},
};
use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, ButtonState, Event, InputBackend, InputEvent,
        KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    desktop::{Window, WindowSurfaceType, layer_map_for_output},
    input::{
        keyboard::{FilterResult, keysyms},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{IsAlive, Logical, Point, Rectangle, SERIAL_COUNTER, Serial, Size},
    wayland::{
        compositor::{get_parent, with_states},
        shell::{
            wlr_layer::Layer,
            xdg::{SurfaceCachedState, ToplevelSurface},
        },
    },
};

type DragStart = (Window, Point<f64, Logical>, Rectangle<i32, Logical>);

#[derive(Clone)]
pub(crate) enum Drag {
    Move {
        window: Window,
        start: Point<f64, Logical>,
        origin: Point<i32, Logical>,
        restore_from: Option<Rectangle<i32, Logical>>,
    },
    Resize {
        window: Window,
        start: Point<f64, Logical>,
        rect: Rectangle<i32, Logical>,
        edges: (bool, bool, bool, bool),
    },
}
impl Drag {
    pub(crate) fn window(&self) -> &Window {
        match self {
            Self::Move { window, .. } | Self::Resize { window, .. } => window,
        }
    }
}
enum Shortcut {
    Close,
    CancelDataDrag,
    Media(crate::media_keys::MediaKey),
    Fullscreen,
    Cycle,
    ToggleTiling,
    Overview,
    ShellLauncher,
    SnapLeft,
    SnapRight,
    Maximize,
    Minimize,
    Workspace(usize, bool),
    Launch(crate::launch::LaunchKind),
    #[cfg(feature = "drm")]
    NativeExit,
    #[cfg(feature = "drm")]
    NativeVt(i32),
}

// Conventional desktop close alias, deliberately not a configurable or
// globally injected command. Exact Alt-only modifier matching.
fn standard_close(modifiers: &smithay::input::keyboard::ModifiersState, symbol: u32) -> bool {
    symbol == keysyms::KEY_F4
        && modifiers.alt
        && !modifiers.logo
        && !modifiers.ctrl
        && !modifiers.shift
        && !modifiers.iso_level3_shift
        && !modifiers.iso_level5_shift
}

/// Translate configured keys only after lock, grabs, drag and reserved
/// native/media/workspace paths have been evaluated. Unconfigured launch
/// actions are forwarded to the client.
fn configured_shortcut(
    launch: &crate::launch::LaunchConfig,
    modifiers: &smithay::input::keyboard::ModifiersState,
    symbol: u32,
) -> Option<Shortcut> {
    use crate::{launch::LaunchKind, shortcuts::Action};
    match launch.shortcuts.match_key(modifiers, symbol)? {
        Action::Close => Some(Shortcut::Close),
        Action::Launcher if launch.has_shell() => Some(Shortcut::ShellLauncher),
        Action::Launcher if launch.enabled(LaunchKind::Launcher) => {
            Some(Shortcut::Launch(LaunchKind::Launcher))
        }
        Action::Terminal if launch.enabled(LaunchKind::Terminal) => {
            Some(Shortcut::Launch(LaunchKind::Terminal))
        }
        Action::Launcher | Action::Terminal => None,
        Action::Fullscreen => Some(Shortcut::Fullscreen),
        Action::Cycle => Some(Shortcut::Cycle),
        Action::SnapLeft => Some(Shortcut::SnapLeft),
        Action::SnapRight => Some(Shortcut::SnapRight),
        Action::Maximize => Some(Shortcut::Maximize),
        Action::Minimize => Some(Shortcut::Minimize),
    }
}

pub(crate) struct Hit {
    pub(crate) surface: WlSurface,
    pub(crate) origin: Point<f64, Logical>,
    keyboard: Option<WlSurface>,
    pub(crate) window: Option<smithay::desktop::Window>,
}
use crate::fullscreen::{shell_anchor, shell_popover};
use crate::x11_frame::FrameAction;
enum Target {
    Client(Hit),
    Frame(Window, FrameAction),
}
impl Server {
    fn layer_hit(&self, location: Point<f64, Logical>, layers: &[Layer]) -> Option<Hit> {
        let map = layer_map_for_output(&self.output);
        for &kind in layers {
            let fullscreen = self.fullscreen_window().is_some();
            for layer in map.layers_on(kind).rev() {
                if !self.shell_layer_visible(layer, &map, fullscreen) {
                    continue;
                }
                if let Some(origin) = map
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
        }
        None
    }
    pub(crate) fn valid_drag(
        &self,
        surface: &ToplevelSurface,
        seat: &smithay::reexports::wayland_server::protocol::wl_seat::WlSeat,
        serial: Serial,
        moving: bool,
    ) -> Option<DragStart> {
        if self.lock.active()
            || self.data_drag.is_some()
            || self.popup_grab.is_some()
            || smithay::input::Seat::<Self>::from_resource(seat)? != self.seat
        {
            return None;
        }
        let pointer = self.seat.get_pointer()?;
        if !pointer.has_grab(serial) {
            return None;
        }
        let start = pointer.grab_start_data()?;
        let (mut root, _) = start.focus?;
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        let pulled_out = || {
            self.own_popover(surface.wl_surface())
                .is_some_and(|(popover, _)| popover == root)
        };
        if &root != surface.wl_surface() && !(moving && pulled_out()) {
            return None;
        }
        let window = self.window_for(surface.wl_surface())?;
        let placement = self.placement(&window)?;
        if placement == Placement::Fullscreen
            || (!moving && placement != Placement::Floating)
            || self.tiled_rect(&window).is_some()
        {
            return None;
        }
        let rect = self.space.element_geometry(&window)?;
        Some((window, start.location, rect))
    }
    pub(crate) fn valid_x11_drag(
        &self,
        surface: &smithay::xwayland::X11Surface,
        moving: bool,
    ) -> Option<DragStart> {
        if self.lock.active()
            || self.data_drag.is_some()
            || self.popup_grab.is_some()
            || surface.is_override_redirect()
        {
            return None;
        }
        let pointer = self.seat.get_pointer()?;
        if !pointer.is_grabbed() {
            return None;
        }
        let start = pointer.grab_start_data()?;
        let (root, _) = start.focus?;
        let root = self.root_surface(&root);
        if surface.wl_surface().as_ref() != Some(&root) {
            return None;
        }
        let window = self.window_for(&root)?;
        let placement = self.placement(&window)?;
        if placement == Placement::Fullscreen
            || (!moving && placement != Placement::Floating)
            || self.tiled_rect(&window).is_some()
        {
            return None;
        }
        let rect = self.space.element_geometry(&window)?;
        Some((window, start.location, rect))
    }
    pub(crate) fn start_move(
        &mut self,
        window: Window,
        start: Point<f64, Logical>,
        rect: Rectangle<i32, Logical>,
    ) {
        self.snap_preview = None;
        let restore_from = (self.placement(&window) != Some(Placement::Floating)).then_some(rect);
        self.drag = Some(Drag::Move {
            window,
            start,
            origin: rect.loc,
            restore_from,
        });
    }
    pub(crate) fn finish_drag(&mut self) {
        self.snap_preview = None;
        if let Some(Drag::Resize { window, .. }) = self.drag.take()
            && let Some(top) = window.toplevel()
        {
            top.with_pending_state(|state| { state.states.unset(smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State::Resizing); });
            top.send_pending_configure();
        }
    }
    fn complete_drag(&mut self) {
        let snap = self.snap_preview;
        let window = match self.drag.as_ref() {
            Some(Drag::Move { window, .. }) => Some(window.clone()),
            _ => None,
        };
        self.finish_drag();
        if let (Some(next), Some(window)) = (snap, window)
            && !self.lock.active()
            && window.alive()
            && self.placement(&window) == Some(Placement::Floating)
        {
            self.place(&window, next);
        }
    }
    pub(crate) fn hit(&self, location: Point<f64, Logical>) -> Option<Hit> {
        match self.target(location)? {
            Target::Client(hit) => Some(hit),
            Target::Frame(..) => None,
        }
    }
    fn target(&self, location: Point<f64, Logical>) -> Option<Target> {
        if self.lock.active() {
            return self.lock_hit(location).map(|(surface, origin)| {
                Target::Client(Hit {
                    surface,
                    origin: origin.to_f64(),
                    keyboard: self.lock.surface().cloned(),
                    window: None,
                })
            });
        }
        if let Some(window) = self.fullscreen_window() {
            if let Some(hit) =
                self.layer_hit(location, &[Layer::Overlay, Layer::Top, Layer::Bottom])
            {
                return Some(Target::Client(hit));
            }
            for window in self.fullscreen_scene_windows(&window) {
                if let Some(action) = self
                    .frame_rect(&window)
                    .and_then(|r| crate::x11_frame::action(r, location))
                {
                    return Some(Target::Frame(window, action));
                }
                let Some(origin) = self
                    .space
                    .element_location(&window)
                    .map(|location| location - window.geometry().loc)
                else {
                    continue;
                };
                if let Some((surface, offset)) =
                    window.surface_under(location - origin.to_f64(), WindowSurfaceType::ALL)
                {
                    return Some(Target::Client(Hit {
                        surface,
                        origin: (origin + offset).to_f64(),
                        keyboard: window.toplevel().map(|top| top.wl_surface().clone()),
                        window: Some(window),
                    }));
                }
            }
            return None;
        }
        if let Some(hit) = self.layer_hit(location, &[Layer::Overlay, Layer::Top]) {
            return Some(Target::Client(hit));
        }
        for window in self.space.elements().rev() {
            if let Some(action) = self
                .frame_rect(window)
                .and_then(|r| crate::x11_frame::action(r, location))
            {
                return Some(Target::Frame(window.clone(), action));
            }
            let Some(origin) = self
                .space
                .element_location(window)
                .map(|location| location - window.geometry().loc)
            else {
                continue;
            };
            let surface_type = if self
                .tiled_rect(window)
                .is_some_and(|rect| !rect.to_f64().contains(location))
            {
                WindowSurfaceType::POPUP | WindowSurfaceType::SUBSURFACE
            } else {
                WindowSurfaceType::ALL
            };
            if let Some((surface, offset)) =
                window.surface_under(location - origin.to_f64(), surface_type)
            {
                return Some(Target::Client(Hit {
                    surface,
                    origin: (origin + offset).to_f64(),
                    keyboard: window.toplevel().map(|top| top.wl_surface().clone()),
                    window: Some(window.clone()),
                }));
            }
        }
        self.layer_hit(location, &[Layer::Bottom, Layer::Background])
            .map(Target::Client)
    }
    pub(crate) fn motion(&mut self, location: Point<f64, Logical>, time: u32) {
        let Some(location) = self.constrain_motion(location) else {
            return;
        };
        let pointer = self.seat.get_pointer().expect("registered nested pointer");
        if let Some(drag) = self.drag.clone() {
            if (pointer.is_grabbed() || self.frame_press.is_some())
                && drag.window().alive()
                && !self.lock.active()
            {
                match drag {
                    Drag::Move {
                        window,
                        start,
                        origin,
                        restore_from,
                    } => {
                        let zone = layer_map_for_output(&self.output).non_exclusive_zone();
                        let mut target = origin + (location - start).to_i32_round();
                        if let Some(old) = restore_from {
                            let delta = location - start;
                            if delta.x.abs() < 4. && delta.y.abs() < 4. {
                                return;
                            }
                            let Some(entry) = self.windows.iter_mut().find(|e| e.window == window)
                            else {
                                return;
                            };
                            let w = entry.floating.size.w.max(1);
                            let anchor = ((start.x - f64::from(old.loc.x))
                                / f64::from(old.size.w.max(1)))
                            .clamp(0., 1.);
                            let x = location.x - anchor * f64::from(w);
                            let frame = if self.frame_press.is_some() {
                                crate::x11_frame::HEIGHT as f64
                            } else {
                                0.
                            };
                            let y =
                                location.y - (start.y - f64::from(old.loc.y)).clamp(-frame, 32.);
                            target = (x.round() as i32, y.round() as i32).into();
                            entry.floating.loc = target;
                            entry.restoring_floating = true;
                            self.place(&window, Placement::Floating);
                            self.drag = Some(Drag::Move {
                                window: window.clone(),
                                start: location,
                                origin: target,
                                restore_from: None,
                            });
                        }
                        let frame = self.frame_height(&window);
                        let size = self
                            .windows
                            .iter()
                            .find(|e| e.window == window)
                            .map(|entry| entry.floating.size)
                            .filter(|size| size.w > 0 && size.h > 0)
                            .unwrap_or_else(|| window.geometry().size);
                        let at: Point<i32, Logical> = (
                            target
                                .x
                                .clamp(zone.loc.x, zone.loc.x + zone.size.w.max(1) - 1),
                            target.y.clamp(
                                zone.loc.y + frame.min(zone.size.h.max(1) - 1),
                                zone.loc.y + zone.size.h.max(1) - 1,
                            ),
                        )
                            .into();
                        let rect = if let Some(x11) = window
                            .x11_surface()
                            .filter(|s| crate::x11_frame::ordinary(s))
                        {
                            crate::x11_frame::constrain_surface(
                                x11,
                                Rectangle::new(target, size),
                                zone,
                            )
                        } else {
                            Rectangle::new(at, size)
                        };
                        self.space.map_element(window.clone(), rect.loc, true);
                        if let Some(entry) = self.windows.iter_mut().find(|e| e.window == window) {
                            entry.floating.loc = rect.loc;
                            if window.x11_surface().is_some() {
                                entry.floating.size = rect.size;
                            }
                        }
                        if let Some(x11) = window.x11_surface() {
                            let _ = x11.configure(rect);
                        }
                        self.snap_preview = self
                            .logical_output_geometry()
                            .and_then(|out| crate::snap::target(location, out));
                    }
                    Drag::Resize {
                        window,
                        start,
                        rect,
                        edges,
                    } => {
                        if let Some(entry) = self.windows.iter_mut().find(|e| e.window == window) {
                            entry.restoring_floating = false;
                        }
                        if let Some(top) = window.toplevel() {
                            let (min, max) = with_states(top.wl_surface(), |states| {
                                let mut cached = states.cached_state.get::<SurfaceCachedState>();
                                let current = cached.current();
                                (current.min_size, current.max_size)
                            });
                            let target = resize_rect(
                                rect,
                                (location - start).to_i32_round(),
                                edges,
                                min,
                                max,
                            );
                            self.space.map_element(window.clone(), target.loc, true);
                            top.with_pending_state(|state| state.size = Some(target.size));
                            top.send_pending_configure();
                        } else if let Some(x11) = window.x11_surface() {
                            let target = resize_rect(
                                rect,
                                (location - start).to_i32_round(),
                                edges,
                                x11.min_size().unwrap_or((1, 1).into()),
                                x11.max_size().unwrap_or_default(),
                            );
                            let target = if crate::x11_frame::ordinary(x11) {
                                let zone = layer_map_for_output(&self.output).non_exclusive_zone();
                                crate::x11_frame::constrain_surface(x11, target, zone)
                            } else {
                                target
                            };
                            self.space.map_element(window.clone(), target.loc, true);
                            let _ = x11.configure(target);
                        }
                    }
                }
            } else {
                self.finish_drag();
            }
        }
        self.update_shell_edges(location);
        let hit = if self.frame_press.is_some() && !self.lock.active() {
            None
        } else {
            self.hit(location).map(|hit| (hit.surface, hit.origin))
        };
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
        self.refresh_pointer_extensions();
    }
    /// Dismiss an already mapped transient shell layer when a deliberate
    /// pointer press lands outside it and its anchor surfaces. Use the actual
    /// input hit, not a bounding box (transparent gaps are ordinary desktop).
    /// The clicked target still receives its original button event.
    fn dismiss_shell_popovers(&mut self, hit: Option<&Hit>) {
        if self.lock.active()
            || self.popup_grab.is_some()
            || self.data_drag.is_some()
            || self.drag.is_some()
        {
            return;
        }
        let root = hit.map(|h| self.root_surface(&h.surface));
        let map = layer_map_for_output(&self.output);
        if map.layers().any(|layer| {
            root.as_ref() == Some(layer.wl_surface())
                && (shell_anchor(layer.namespace()) || shell_popover(layer.namespace()))
        }) {
            return;
        }
        // Close exact mapped layers, not a delayed shell-wide flag that
        // could accidentally close a subsequently opened popover.
        for layer in map
            .layers()
            .filter(|layer| shell_popover(layer.namespace()))
        {
            if smithay::backend::renderer::utils::with_renderer_surface_state(
                layer.wl_surface(),
                |state| state.buffer().is_some(),
            )
            .unwrap_or(false)
            {
                // The shell's own popovers animate out when they lose the
                // keyboard. Any other can only be closed outright.
                let surface = layer.wl_surface();
                if self.exclusive_layer_focus.as_ref() == Some(surface)
                    && map.layers().any(|anchor| {
                        shell_anchor(anchor.namespace())
                            && anchor.wl_surface().client() == surface.client()
                    })
                    && crate::fullscreen::leaves_by_itself(layer.namespace())
                {
                    if !self.leaving.iter().any(|(known, _)| known == surface) {
                        self.leaving
                            .push((surface.clone(), std::time::Instant::now()));
                    }
                } else {
                    layer.layer_surface().send_close();
                }
            }
        }
        drop(map);
        self.refresh_layer_focus();
    }

    pub(crate) fn button(&mut self, button: u32, state: ButtonState, time: u32) {
        if state == ButtonState::Pressed {
            self.lock_buttons.insert(button);
        } else {
            self.lock_buttons.remove(&button);
        }

        let pointer = self.seat.get_pointer().expect("registered nested pointer");
        let mut serial = SERIAL_COUNTER.next_serial();
        if state == ButtonState::Released && self.frame_buttons.remove(&button) {
            if button != 0x110 {
                return;
            }
            let Some((window, pressed)) = self.frame_press.take() else {
                return;
            };
            if !self.lock.active() && window.alive() {
                if pressed == FrameAction::Move {
                    self.complete_drag();
                } else if matches!(self.target(pointer.current_location()), Some(Target::Frame(w, action)) if w == window && action == pressed)
                {
                    match pressed {
                        FrameAction::Close => self.close_window(&window),
                        FrameAction::Minimize => self.minimize(&window),
                        FrameAction::Maximize => {
                            let next = if self.placement(&window) == Some(Placement::Maximized) {
                                Placement::Floating
                            } else {
                                Placement::Maximized
                            };
                            self.place(&window, next);
                        }
                        FrameAction::Move => {}
                    }
                }
            } else {
                self.finish_drag();
            }
            self.motion(pointer.current_location(), time);
            return;
        }
        if self.frame_press.is_some() && !self.lock.active() && state == ButtonState::Pressed {
            self.frame_buttons.insert(button);
            return;
        }
        if state == ButtonState::Pressed && !pointer.is_grabbed() {
            if let Some(Target::Frame(window, action)) = self.target(pointer.current_location()) {
                self.dismiss_shell_popovers(None);
                self.focus_window(&window);
                self.frame_buttons.insert(button);
                if button == 0x110 {
                    self.frame_press = Some((window.clone(), action));
                    if action == FrameAction::Move
                        && self.tiled_rect(&window).is_none()
                        && let Some(rect) = self.space.element_geometry(&window)
                    {
                        self.start_move(window, pointer.current_location(), rect);
                    }
                    self.motion(pointer.current_location(), time);
                }
                return;
            }

            let location = pointer.current_location();
            let hit = self.hit(location);
            // A window may cover an island between pointer motion and click.
            // Reconcile the actual target before sending a press; do not
            // treat this as an edge-revealing physical pointer motion.
            let target = hit.as_ref().map(|hit| (hit.surface.clone(), hit.origin));
            if pointer.current_focus().as_ref() != target.as_ref().map(|(surface, _)| surface) {
                pointer.motion(
                    self,
                    target,
                    &MotionEvent {
                        location,
                        serial,
                        time,
                    },
                );
                pointer.frame(self);
                serial = SERIAL_COUNTER.next_serial();
                self.refresh_pointer_extensions();
            }
            self.dismiss_shell_popovers(hit.as_ref());
            if let Some(hit) = hit {
                if let Some(window) = hit.window {
                    self.focus_window(&window);
                } else if let Some(focus) = hit.keyboard
                    && (!self.exclusive_focus_active()
                        || self.exclusive_layer_focus.as_ref() == Some(&focus))
                {
                    self.seat
                        .get_keyboard()
                        .expect("registered nested keyboard")
                        .set_focus(self, Some(focus.into()), serial);
                }
            }
        }
        if !self.lock.active() && state == ButtonState::Pressed {
            self.note_input(serial, pointer.current_focus());
        }
        pointer.button(
            self,
            &ButtonEvent {
                button,
                state,
                serial,
                time,
            },
        );
        pointer.frame(self);
        if !pointer.is_grabbed() {
            if state == ButtonState::Released {
                self.complete_drag();
            } else {
                self.finish_drag();
            }
        }
    }
    pub(crate) fn input<B: InputBackend>(
        &mut self,
        event: InputEvent<B>,
        size: Size<i32, Logical>,
    ) {
        match event {
            InputEvent::Keyboard { event } => {
                self.idle.activity(std::time::Instant::now());
                let keyboard = self
                    .seat
                    .get_keyboard()
                    .expect("registered nested keyboard");
                let key = event.key_code().raw();
                let pressed = event.state() == smithay::backend::input::KeyState::Pressed;
                if pressed {
                    self.launch_focus = None;
                }
                let grabbed = keyboard.is_grabbed();
                let serial = SERIAL_COUNTER.next_serial();
                let focus = keyboard.current_focus();
                let result = keyboard.input::<Option<Shortcut>, _>(
                    self,
                    event.key_code(),
                    event.state(),
                    serial,
                    event.time_msec(),
                    |server, modifiers, handle| {
                        if pressed && server.intercepted.contains(&key) {
                            return FilterResult::Intercept(None);
                        }
                        if !pressed && server.intercepted.remove(&key) {
                            return FilterResult::Intercept(None);
                        }
                        if server.lock.active() {
                            return FilterResult::Forward;
                        }
                        if !pressed {
                            return FilterResult::Forward;
                        }
                        #[cfg(feature = "drm")]
                        if server.native && modifiers.ctrl && modifiers.alt {
                            let sym = handle.modified_sym().raw();
                            let raw = handle.raw_syms();
                            let action = if sym == keysyms::KEY_Escape {
                                Some(Shortcut::NativeExit)
                            } else if (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12)
                                .contains(&sym)
                            {
                                Some(Shortcut::NativeVt(
                                    (sym - keysyms::KEY_XF86Switch_VT_1 + 1) as i32,
                                ))
                            } else {
                                raw.iter().find_map(|sym| {
                                    (keysyms::KEY_F1..=keysyms::KEY_F12)
                                        .contains(&sym.raw())
                                        .then(|| {
                                            Shortcut::NativeVt(
                                                (sym.raw() - keysyms::KEY_F1 + 1) as i32,
                                            )
                                        })
                                })
                            };
                            if action.is_some() {
                                server.intercepted.insert(key);
                                return FilterResult::Intercept(action);
                            }
                        }
                        if server.launch_config.media_keys {
                            use crate::media_keys::MediaKey;
                            let media = match handle.modified_sym().raw() {
                                keysyms::KEY_XF86AudioPlay => Some(MediaKey::Toggle),
                                keysyms::KEY_XF86AudioPause => Some(MediaKey::Pause),
                                keysyms::KEY_XF86AudioPrev => Some(MediaKey::Previous),
                                keysyms::KEY_XF86AudioNext => Some(MediaKey::Next),
                                keysyms::KEY_XF86AudioStop => Some(MediaKey::Stop),
                                keysyms::KEY_XF86AudioRaiseVolume => Some(MediaKey::VolumeUp),
                                keysyms::KEY_XF86AudioLowerVolume => Some(MediaKey::VolumeDown),
                                keysyms::KEY_XF86AudioMute => Some(MediaKey::VolumeMute),
                                _ => None,
                            };
                            if let Some(media) = media {
                                server.intercepted.insert(key);
                                return FilterResult::Intercept(Some(Shortcut::Media(media)));
                            }
                        }
                        if server.data_drag.is_some() {
                            if handle.modified_sym().raw() == keysyms::KEY_Escape {
                                server.intercepted.insert(key);
                                return FilterResult::Intercept(Some(Shortcut::CancelDataDrag));
                            }
                            return FilterResult::Forward;
                        }
                        if grabbed {
                            return FilterResult::Forward;
                        }
                        let workspace_key = handle.raw_syms().into_iter().find_map(|sym| match sym
                            .raw()
                        {
                            keysyms::KEY_1 => Some(0),
                            keysyms::KEY_2 => Some(1),
                            keysyms::KEY_3 => Some(2),
                            keysyms::KEY_4 => Some(3),
                            _ => None,
                        });
                        let action = if modifiers.logo
                            && !modifiers.alt
                            && !modifiers.ctrl
                            && workspace_key.is_some()
                        {
                            workspace_key.map(|index| Shortcut::Workspace(index, modifiers.shift))
                        } else if modifiers.logo
                            && modifiers.shift
                            && !modifiers.alt
                            && !modifiers.ctrl
                            && !server.seat.get_pointer().is_some_and(|p| p.is_grabbed())
                            && !modifiers.iso_level3_shift
                            && !modifiers.iso_level5_shift
                        {
                            match handle.modified_sym().raw() {
                                keysyms::KEY_T | keysyms::KEY_t => Some(Shortcut::ToggleTiling),
                                keysyms::KEY_W | keysyms::KEY_w
                                    if server.launch_config.has_shell() =>
                                {
                                    Some(Shortcut::Overview)
                                }
                                _ => None,
                            }
                        } else if standard_close(modifiers, handle.modified_sym().raw())
                            && server.focused_window().is_some()
                        {
                            Some(Shortcut::Close)
                        } else {
                            configured_shortcut(
                                &server.launch_config,
                                modifiers,
                                handle.modified_sym().raw(),
                            )
                        };
                        if action.is_some() {
                            server.intercepted.insert(key);
                            FilterResult::Intercept(action)
                        } else {
                            FilterResult::Forward
                        }
                    },
                );
                if !self.lock.active() && pressed && result.is_none() {
                    self.note_input(serial, focus.map(Into::into));
                }
                if let Some(action) = result.flatten() {
                    if let Shortcut::Media(key) = action {
                        self.media_keys.push(key);
                        return;
                    }
                    if matches!(action, Shortcut::CancelDataDrag) {
                        self.cancel_data_drag(event.time_msec());
                        return;
                    }
                    #[cfg(feature = "drm")]
                    match action {
                        Shortcut::NativeExit => {
                            self.native_exit = true;
                            return;
                        }
                        Shortcut::NativeVt(vt) => {
                            self.native_vt = Some(vt);
                            return;
                        }
                        _ => {}
                    }
                    if let Shortcut::Launch(kind) = action {
                        self.pending_launch = Some(kind);
                    } else if let Shortcut::Workspace(index, moving) = action {
                        if moving {
                            self.move_focused_to_workspace(index);
                        } else {
                            self.switch_workspace(index);
                        }
                    } else if matches!(action, Shortcut::ToggleTiling) {
                        self.set_tiling(
                            self.workspace,
                            !self.workspace_layout[self.workspace].enabled(),
                        );
                    } else if matches!(action, Shortcut::Overview) {
                        self.overview_requested = !self.overview_requested;
                    } else if matches!(action, Shortcut::ShellLauncher) {
                        self.launcher_requested = !self.launcher_requested;
                    } else if matches!(action, Shortcut::Cycle) {
                        self.cycle_windows();
                    } else if let Some(window) = self.focused_window() {
                        match action {
                            Shortcut::Close => self.close_window(&window),
                            Shortcut::Fullscreen => {
                                if self.placement(&window) == Some(Placement::Fullscreen) {
                                    self.leave_fullscreen(&window);
                                } else {
                                    self.place(&window, Placement::Fullscreen);
                                }
                            }
                            Shortcut::SnapLeft => self.place(&window, Placement::Left),
                            Shortcut::SnapRight => self.place(&window, Placement::Right),
                            Shortcut::Maximize => self.place(&window, Placement::Maximized),
                            Shortcut::Minimize => self.minimize(&window),
                            Shortcut::ToggleTiling
                            | Shortcut::Overview
                            | Shortcut::ShellLauncher
                            | Shortcut::Cycle
                            | Shortcut::Workspace(_, _)
                            | Shortcut::Launch(_)
                            | Shortcut::CancelDataDrag
                            | Shortcut::Media(_) => {}
                            #[cfg(feature = "drm")]
                            Shortcut::NativeExit | Shortcut::NativeVt(_) => {}
                        }
                    }
                }
            }
            InputEvent::PointerMotion { event } => {
                let pointer = self.seat.get_pointer().expect("registered pointer");
                let delta = event.delta();
                let raw = event.delta_unaccel();
                if delta.x != 0. || delta.y != 0. || raw.x != 0. || raw.y != 0. {
                    self.idle.activity(std::time::Instant::now());
                }
                let scale = self.output.current_scale().fractional_scale();
                let delta: Point<f64, Logical> = (delta.x / scale, delta.y / scale).into();
                let raw: Point<f64, Logical> = (raw.x / scale, raw.y / scale).into();
                self.relative_pointer_motion(delta, raw, event.time());
                let p = pointer.current_location() + delta;
                self.motion(
                    (
                        p.x.clamp(0., crate::nested_scale::logical_last_pixel(size.w, scale)),
                        p.y.clamp(0., crate::nested_scale::logical_last_pixel(size.h, scale)),
                    )
                        .into(),
                    event.time_msec(),
                );
            }
            InputEvent::PointerMotionAbsolute { event } => {
                // Backend absolute coordinates are transformed against the
                // physical framebuffer and divided by the actual output scale.
                let pixels = event.position_transformed(size);
                let scale = self.output.current_scale().fractional_scale();
                let position = crate::nested_scale::pointer_from_physical(pixels, size, scale);
                if self
                    .seat
                    .get_pointer()
                    .is_some_and(|pointer| pointer.current_location() != position)
                {
                    self.idle.activity(std::time::Instant::now());
                }
                self.motion(position, event.time_msec())
            }
            InputEvent::PointerButton { event } => {
                if event.state() == ButtonState::Pressed {
                    self.launch_focus = None;
                }
                self.idle.activity(std::time::Instant::now());
                self.button(event.button_code(), event.state(), event.time_msec())
            }
            InputEvent::PointerAxis { event } => {
                if [Axis::Horizontal, Axis::Vertical].into_iter().any(|axis| {
                    event.amount(axis).is_some_and(|v| v.is_finite() && v != 0.)
                        || event
                            .amount_v120(axis)
                            .is_some_and(|v| v.is_finite() && v != 0.)
                }) {
                    self.idle.activity(std::time::Instant::now());
                }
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

#[cfg(test)]
mod configurable_tests {
    use super::*;
    use smithay::input::keyboard::ModifiersState;
    #[test]
    fn conventional_close_is_exact_alt_f4() {
        let alt = ModifiersState {
            alt: true,
            ..Default::default()
        };
        assert!(standard_close(&alt, keysyms::KEY_F4));
        assert!(!standard_close(&alt, keysyms::KEY_F3));
        assert!(!standard_close(&ModifiersState::default(), keysyms::KEY_F4));
        for modifiers in [
            ModifiersState { ctrl: true, ..alt },
            ModifiersState { shift: true, ..alt },
            ModifiersState { logo: true, ..alt },
            ModifiersState {
                iso_level3_shift: true,
                ..alt
            },
            ModifiersState {
                iso_level5_shift: true,
                ..alt
            },
        ] {
            assert!(!standard_close(&modifiers, keysyms::KEY_F4));
        }
    }
    #[test]
    fn launch_gates_remain_explicit_and_extra_modifiers_forward() {
        let logo = ModifiersState {
            logo: true,
            ..Default::default()
        };
        let alt = ModifiersState {
            alt: true,
            ..Default::default()
        };
        let ctrl_alt = ModifiersState { ctrl: true, ..alt };
        let default = crate::launch::LaunchConfig::default();
        assert!(configured_shortcut(&default, &logo, keysyms::KEY_space).is_none());
        assert!(configured_shortcut(&default, &ctrl_alt, keysyms::KEY_t).is_none());
        assert!(matches!(
            configured_shortcut(&default, &logo, keysyms::KEY_q),
            Some(Shortcut::Close)
        ));
        assert!(matches!(
            configured_shortcut(&default, &alt, keysyms::KEY_Tab),
            Some(Shortcut::Cycle)
        ));
        assert!(
            configured_shortcut(
                &default,
                &ModifiersState {
                    shift: true,
                    ..logo
                },
                keysyms::KEY_Left
            )
            .is_none()
        );
        let config = crate::launch::LaunchConfig::parse(
            &[
                "--launcher-program",
                "/usr/bin/false",
                "--terminal-program",
                "/usr/bin/false",
            ]
            .map(String::from),
        )
        .unwrap();
        assert!(matches!(
            configured_shortcut(&config, &logo, keysyms::KEY_space),
            Some(Shortcut::Launch(crate::launch::LaunchKind::Launcher))
        ));
        assert!(matches!(
            configured_shortcut(&config, &ctrl_alt, keysyms::KEY_t),
            Some(Shortcut::Launch(crate::launch::LaunchKind::Terminal))
        ));
        let managed = crate::launch::LaunchConfig::parse(
            &[
                "--shell-program",
                "/usr/bin/false",
                "--launcher-program",
                "/usr/bin/false",
            ]
            .map(String::from),
        )
        .unwrap();
        assert!(matches!(
            configured_shortcut(&managed, &logo, keysyms::KEY_space),
            Some(Shortcut::ShellLauncher)
        ));
    }
}
