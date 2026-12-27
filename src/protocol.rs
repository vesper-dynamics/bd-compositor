//! Smithay protocol delegation, derived from the API pattern in Smithay's MIT
//! minimal example (see docs/SMITHAY-LICENSE.txt). Window placement, layer
//! arrangement and explicit focus policy belong to Baby Dragon.
use crate::{
    server::{ClientState, Server},
    window_state::Placement,
};
use smithay::{
    backend::{allocator::dmabuf::Dmabuf, renderer::utils::on_commit_buffer_handler},
    delegate_compositor, delegate_data_device, delegate_dmabuf, delegate_layer_shell,
    delegate_output, delegate_seat, delegate_shm, delegate_xdg_shell,
    desktop::{LayerSurface as DesktopLayer, PopupKind, Window, layer_map_for_output},
    input::{Seat, SeatHandler, SeatState},
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            Client, Resource,
            protocol::{wl_buffer, wl_output, wl_seat, wl_surface::WlSurface},
        },
    },
    utils::{IsAlive, Serial},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, get_parent,
            is_sync_subsurface,
        },
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        output::OutputHandler,
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
                set_data_device_focus,
            },
        },
        shell::{
            wlr_layer::{Layer, LayerSurface, WlrLayerShellHandler, WlrLayerShellState},
            xdg::{PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState},
        },
        shm::{ShmHandler, ShmState},
    },
};
use std::os::fd::OwnedFd;

impl BufferHandler for Server {
    fn buffer_destroyed(&mut self, _: &wl_buffer::WlBuffer) {}
}
impl CompositorHandler for Server {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client
            .get_data::<ClientState>()
            .expect("registered client")
            .compositor_state
    }
    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.popups.commit(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            if let Some(window) = self.window_for(&root) {
                window.on_commit();
                self.update_toplevel(&window);
                if let Some(top) = window.toplevel()
                    && !top.is_initial_configure_sent()
                {
                    top.send_configure();
                }
            }
        }
        let mut layer_changed = false;
        {
            let mut map = layer_map_for_output(&self.output);
            let layer = map
                .layer_for_surface(surface, smithay::desktop::WindowSurfaceType::ALL)
                .cloned();
            if let Some(layer) = layer {
                map.arrange();
                layer_changed = true;
                // LayerMap deliberately does not send initial configure until
                // after the client has committed its requested anchors/size.
                if layer.wl_surface() == surface {
                    let _ = layer.layer_surface().send_pending_configure();
                }
            }
        }
        if layer_changed {
            self.reflow_windows();
        }
        for popup in self.xdg.popup_surfaces() {
            if popup.wl_surface() == surface && !popup.is_initial_configure_sent() {
                let _ = popup.send_configure();
            }
        }
    }
}
impl XdgShellHandler for Server {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg
    }
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let zone = layer_map_for_output(&self.output).non_exclusive_zone();
        let offset = (self.sequence % 8) * 32;
        self.sequence = self.sequence.wrapping_add(1);
        let pos = (zone.loc.x + offset, zone.loc.y + offset);
        let window = Window::new_wayland_window(surface);
        self.register_window(window, pos.into());
    }
    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        self.position_popup(&surface, positioner);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }
    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        self.request_popup_grab(surface, &seat, serial);
    }
    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        self.position_popup(&surface, positioner);
        surface.send_repositioned(token);
    }
    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        if let Some((window, start, rect)) = self.valid_drag(&surface, &seat, serial) {
            self.drag = Some(crate::input::Drag::Move {
                window,
                start,
                origin: rect.loc,
            });
        }
    }
    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        use xdg_toplevel::ResizeEdge::*;
        let flags = match edges {
            Top => (false, false, true, false),
            Bottom => (false, false, false, true),
            Left => (true, false, false, false),
            Right => (false, true, false, false),
            TopLeft => (true, false, true, false),
            TopRight => (false, true, true, false),
            BottomLeft => (true, false, false, true),
            BottomRight => (false, true, false, true),
            _ => return,
        };
        if let Some((window, start, rect)) = self.valid_drag(&surface, &seat, serial) {
            if rect.size.w <= 0 || rect.size.h <= 0 {
                return;
            }
            surface.with_pending_state(|state| {
                state.states.set(xdg_toplevel::State::Resizing);
            });
            surface.send_pending_configure();
            self.drag = Some(crate::input::Drag::Resize {
                window,
                start,
                rect,
                edges: flags,
            });
        }
    }
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.place(&window, Placement::Maximized);
        }
    }
    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface())
            && self.placement(&window) == Some(Placement::Maximized)
        {
            self.place(&window, Placement::Floating);
        }
    }
    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        _output: Option<wl_output::WlOutput>,
    ) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.place(&window, Placement::Fullscreen);
        }
    }
    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.leave_fullscreen(&window);
        }
    }
    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.minimize(&window);
        }
    }
    fn title_changed(&mut self, surface: ToplevelSurface) {
        self.update_toplevel_metadata(&surface);
    }
    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        self.update_toplevel_metadata(&surface);
    }
    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.space.unmap_elem(&window);
            self.clear_focus_if_hidden(&window);
            self.windows.retain(|entry| entry.window != window);
        }
    }
}
impl WlrLayerShellHandler for Server {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layers
    }
    fn new_layer_surface(
        &mut self,
        surface: LayerSurface,
        _: Option<wl_output::WlOutput>,
        _: Layer,
        namespace: String,
    ) {
        let layer = DesktopLayer::new(surface, namespace);
        let _ = layer_map_for_output(&self.output).map_layer(&layer);
    }
    fn layer_destroyed(&mut self, surface: LayerSurface) {
        let mut map = layer_map_for_output(&self.output);
        let layer = map
            .layers()
            .find(|layer| layer.layer_surface() == &surface)
            .cloned();
        if let Some(layer) = layer {
            map.unmap_layer(&layer);
        }
        drop(map);
        self.reflow_windows();
    }
    fn new_popup(&mut self, _: LayerSurface, popup: PopupSurface) {
        let _ = self.popups.track_popup(PopupKind::Xdg(popup));
    }
}
impl DmabufHandler for Server {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf
    }
    fn dmabuf_imported(&mut self, _: &DmabufGlobal, buffer: Dmabuf, notifier: ImportNotifier) {
        if self.imports.len() < 64 {
            self.imports.push((buffer, notifier));
        } else {
            notifier.failed();
        }
    }
}
impl ShmHandler for Server {
    fn shm_state(&self) -> &ShmState {
        &self.shm
    }
}
impl OutputHandler for Server {}
impl SeatHandler for Server {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seats
    }
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let root = focused.map(|surface| self.root_surface(surface));
        for window in &self.windows {
            if let Some(top) = window.window.toplevel() {
                window
                    .window
                    .set_activated(root.as_ref() == Some(top.wl_surface()));
                if top.is_initial_configure_sent() {
                    top.send_pending_configure();
                }
            }
        }
        set_data_device_focus(
            &self.dh,
            seat,
            focused
                .filter(|surface| surface.alive())
                .and_then(Resource::client),
        );
    }
    fn cursor_image(&mut self, _: &Seat<Self>, status: smithay::input::pointer::CursorImageStatus) {
        self.cursor = status;
    }
}
impl SelectionHandler for Server {
    type SelectionUserData = ();
}
impl DataDeviceHandler for Server {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data
    }
}
impl ClientDndGrabHandler for Server {}
impl ServerDndGrabHandler for Server {
    fn send(&mut self, _: String, _: OwnedFd, _: Seat<Self>) {}
}
delegate_compositor!(Server);
delegate_xdg_shell!(Server);
delegate_layer_shell!(Server);
delegate_output!(Server);
delegate_shm!(Server);
delegate_seat!(Server);
delegate_data_device!(Server);

delegate_dmabuf!(Server);
