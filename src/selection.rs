//! Session-local clipboard and drag-and-drop policy. Payloads flow directly
//! between Wayland clients through protocol file descriptors, never via logs.
use crate::server::Server;
use smithay::reexports::wayland_protocols::wp::primary_selection::zv1::server::{
    zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1 as PrimaryManager,
    zwp_primary_selection_device_v1::{
        self as primary_device, ZwpPrimarySelectionDeviceV1 as PrimaryDevice,
    },
    zwp_primary_selection_source_v1::{
        self as primary_source, ZwpPrimarySelectionSourceV1 as PrimarySource,
    },
};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::{
    input::{Seat, pointer::MotionEvent},
    reexports::wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle, Resource, delegate_dispatch,
        delegate_global_dispatch,
        protocol::{
            wl_data_device::{self, WlDataDevice},
            wl_data_device_manager::WlDataDeviceManager,
            wl_data_source::WlDataSource,
            wl_surface::WlSurface,
        },
    },
    utils::{IsAlive, Logical, Point, SERIAL_COUNTER, Serial},
    wayland::{
        compositor::{SurfaceAttributes, with_states},
        selection::{
            SelectionTarget,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, DataDeviceUserData,
                DataSourceUserData, ServerDndGrabHandler, set_data_device_focus,
                with_source_metadata,
            },
            primary_selection::{
                PrimaryDeviceManagerGlobalData, PrimaryDeviceUserData, PrimarySelectionHandler,
                PrimarySelectionState, PrimarySourceUserData, set_primary_focus,
            },
        },
    },
};
use std::os::fd::OwnedFd;

mod gate;
pub(crate) use gate::SelectionGate;
use gate::{SelectionOwner, bounded_mimes};

pub(crate) struct DataDrag {
    origin: WlSurface,
    source: Option<WlDataSource>,
    pub icon: Option<WlSurface>,
    pub offset: Point<i32, Logical>,
}

impl Server {
    pub(crate) fn selection_focus(&self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused
            .filter(|surface| surface.alive())
            .and_then(Resource::client);
        set_data_device_focus(&self.dh, seat, client.clone());
        set_primary_focus(&self.dh, seat, client);
    }

    fn valid_data_drag(&self, origin: &WlSurface, serial: Serial) -> bool {
        // Smithay checks the grab serial; additionally require that the serial
        // belongs to the same surface tree/client and not another active grab.
        if self.lock.active()
            || self.data_drag.is_some()
            || self.drag.is_some()
            || self.popup_grab.is_some()
        {
            return false;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return false;
        };
        pointer.has_grab(serial)
            && pointer
                .grab_start_data()
                .and_then(|start| start.focus)
                .is_some_and(|(focus, _)| {
                    focus.alive()
                        && origin.alive()
                        && focus.id().same_client_as(&origin.id())
                        && self.root_surface(&focus) == self.root_surface(origin)
                })
    }

    pub(crate) fn commit_drag_icon(&mut self, surface: &WlSurface) {
        if let Some(drag) = &mut self.data_drag
            && drag.icon.as_ref() == Some(surface)
        {
            // wl_surface.offset/legacy attach offset are relative to last buffer.
            let delta = with_states(surface, |states| {
                states
                    .cached_state
                    .get::<SurfaceAttributes>()
                    .current()
                    .buffer_delta
                    .take()
            });
            if let Some(delta) = delta {
                drag.offset = (
                    drag.offset.x.saturating_add(delta.x).clamp(-32768, 32768),
                    drag.offset.y.saturating_add(delta.y).clamp(-32768, 32768),
                )
                    .into();
            }
        }
    }

    pub(crate) fn refresh_data_drag(&mut self) {
        if self.data_drag.as_ref().is_some_and(|drag| {
            !drag.origin.alive() || drag.source.as_ref().is_some_and(|source| !source.alive())
        }) {
            self.cancel_data_drag(0);
        }
        if let Some(drag) = &mut self.data_drag
            && drag.icon.as_ref().is_some_and(|icon| !icon.alive())
        {
            drag.icon = None;
        }
    }

    pub(crate) fn cancel_data_drag_from(&mut self, root: &WlSurface) {
        if self
            .data_drag
            .as_ref()
            .is_some_and(|drag| !drag.origin.alive() || self.root_surface(&drag.origin) == *root)
        {
            self.cancel_data_drag(0);
        }
    }

    pub(crate) fn cancel_data_drag(&mut self, time: u32) {
        if self.data_drag.is_none() {
            return;
        }
        if let Some(pointer) = self.seat.get_pointer() {
            let serial = SERIAL_COUNTER.next_serial();
            // Smithay's grab unset completes a negotiated drop. First move it
            // outside every surface so cancellation can NEVER perform a drop.
            pointer.motion(
                self,
                None,
                &MotionEvent {
                    location: pointer.current_location(),
                    serial,
                    time,
                },
            );
            pointer.unset_grab(self, serial, time);
            pointer.frame(self);
        }
        self.data_drag = None;
        self.input_authority = None;
    }
}
impl DataDeviceHandler for Server {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data
    }
}
impl PrimarySelectionHandler for Server {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary
    }
}
impl ClientDndGrabHandler for Server {
    fn started(&mut self, source: Option<WlDataSource>, icon: Option<WlSurface>, seat: Seat<Self>) {
        let Some((origin, _)) = seat
            .get_pointer()
            .and_then(|p| p.grab_start_data())
            .and_then(|s| s.focus)
        else {
            return;
        };
        self.data_drag = Some(DataDrag {
            origin,
            source,
            icon,
            offset: (0, 0).into(),
        });
        self.input_authority = None;
    }
    fn dropped(&mut self, _: Option<WlSurface>, _: bool, _: Seat<Self>) {
        self.data_drag = None;
        self.input_authority = None;
    }
}
impl ServerDndGrabHandler for Server {
    fn send(&mut self, _: String, _: OwnedFd, _: Seat<Self>) {}
}

// Delegate Smithay's other data-device requests and use its normal data
// transfer implementation. Interpose just the per-seat StartDrag permission.
delegate_global_dispatch!(Server: [WlDataDeviceManager: ()] => DataDeviceState);
delegate_dispatch!(Server: [WlDataDeviceManager: ()] => DataDeviceState);
delegate_dispatch!(Server: [WlDataSource: DataSourceUserData] => DataDeviceState);
delegate_global_dispatch!(Server: [PrimaryManager: PrimaryDeviceManagerGlobalData] => PrimarySelectionState);
delegate_dispatch!(Server: [PrimaryManager: ()] => PrimarySelectionState);
impl Dispatch<PrimarySource, PrimarySourceUserData> for Server {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &PrimarySource,
        request: primary_source::Request,
        data: &PrimarySourceUserData,
        dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let primary_source::Request::Offer { mime_type } = &request {
            let id = resource.id();
            if (!state.selection_gate.primary_mime.contains_key(&id)
                && state.selection_gate.primary_mime.len() >= 256)
                || mime_type.is_empty()
                || mime_type.len() > 512
                || mime_type.chars().any(char::is_control)
            {
                return;
            }
            let list = state.selection_gate.primary_mime.entry(id).or_default();
            if list.len() >= 128 {
                return;
            }
            list.push(mime_type.clone());
        }
        <PrimarySelectionState as Dispatch<PrimarySource, PrimarySourceUserData, Self>>::request(
            state, client, resource, request, data, dh, init,
        );
    }
    fn destroyed(
        state: &mut Self,
        client: ClientId,
        resource: &PrimarySource,
        data: &PrimarySourceUserData,
    ) {
        state.selection_gate.primary_mime.remove(&resource.id());
        <PrimarySelectionState as Dispatch<PrimarySource, PrimarySourceUserData, Self>>::destroyed(
            state, client, resource, data,
        );
    }
}
impl Dispatch<PrimaryDevice, PrimaryDeviceUserData> for Server {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &PrimaryDevice,
        request: primary_device::Request,
        data: &PrimaryDeviceUserData,
        dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let primary_device::Request::SetSelection { source, .. } = request {
            if !state.selection_authorized(&resource.id()) {
                return;
            }
            match source {
                Some(source) => {
                    let Some(mimes) = state
                        .selection_gate
                        .primary_mime
                        .get(&source.id())
                        .cloned()
                        .and_then(bounded_mimes)
                    else {
                        return;
                    };
                    state.set_revocable_selection(
                        SelectionTarget::Primary,
                        Some(SelectionOwner::Primary(source)),
                        mimes,
                    );
                }
                None => state.set_revocable_selection(SelectionTarget::Primary, None, vec![]),
            }
            return;
        }
        <PrimarySelectionState as Dispatch<PrimaryDevice, PrimaryDeviceUserData, Self>>::request(
            state, client, resource, request, data, dh, init,
        );
    }
}
impl Dispatch<WlDataDevice, DataDeviceUserData> for Server {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &WlDataDevice,
        request: wl_data_device::Request,
        data: &DataDeviceUserData,
        dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let wl_data_device::Request::SetSelection { source, .. } = request {
            if !state.selection_authorized(&resource.id()) {
                return;
            }
            match source {
                Some(source) => {
                    let Some(mimes) = with_source_metadata(&source, |m| m.mime_types.clone())
                        .ok()
                        .and_then(bounded_mimes)
                    else {
                        return;
                    };
                    state.set_revocable_selection(
                        SelectionTarget::Clipboard,
                        Some(SelectionOwner::Clipboard(source)),
                        mimes,
                    );
                }
                None => state.set_revocable_selection(SelectionTarget::Clipboard, None, vec![]),
            }
            return;
        }
        if let wl_data_device::Request::StartDrag { origin, serial, .. } = &request
            && !state.valid_data_drag(origin, (*serial).into())
        {
            return;
        }
        <DataDeviceState as Dispatch<WlDataDevice, DataDeviceUserData, Self>>::request(
            state, client, resource, request, data, dh, init,
        );
    }
}
