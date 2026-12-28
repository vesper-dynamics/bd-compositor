//! Session-local clipboard and drag-and-drop policy. Payloads flow directly
//! between Wayland clients through protocol file descriptors, never via logs.
use crate::server::Server;
use smithay::{
    delegate_primary_selection,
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
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, DataDeviceUserData,
                DataSourceUserData, ServerDndGrabHandler, set_data_device_focus,
            },
            primary_selection::{
                PrimarySelectionHandler, PrimarySelectionState, set_primary_focus,
            },
        },
    },
};
use std::os::fd::OwnedFd;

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
impl SelectionHandler for Server {
    type SelectionUserData = ();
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
delegate_primary_selection!(Server);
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
