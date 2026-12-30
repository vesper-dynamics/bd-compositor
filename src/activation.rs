//! Explicit, short-lived activation grants from the most recent forwarded
//! input event. No cross-workspace raising, lock bypass, arbitrary serials or
//! reusable tokens. Token strings are never logged.
use crate::server::Server;
use smithay::{
    delegate_xdg_activation,
    desktop::{Window, layer_map_for_output},
    input::Seat,
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::IsAlive,
    wayland::{
        seat::WaylandFocus,
        xdg_activation::{
            XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
        },
    },
};
use std::time::{Duration, Instant};
const TTL: Duration = Duration::from_secs(5);
const MAX_TOKENS: usize = 64;

#[derive(Clone)]
struct Permit {
    workspace: usize,
}
pub(crate) struct PendingActivation {
    target: WlSurface,
    data: XdgActivationTokenData,
    permit: Permit,
}
/// One deliberate local process launch, scoped to its actual peer credentials
/// and the current workspace. No ordinary Wayland client can create this grant.
pub(crate) struct LaunchFocus {
    pid: u32,
    workspace: usize,
    at: Instant,
}
impl Server {
    fn launch_focus_allowed(&self) -> bool {
        !self.lock.active()
            && self.popup_grab.is_none()
            && self.data_drag.is_none()
            && self.drag.is_none()
    }
    fn window_pid(&self, window: &Window) -> Option<u32> {
        window
            .toplevel()?
            .wl_surface()
            .client()
            .and_then(|client| client.get_credentials(&self.dh).ok())
            .and_then(|credentials| u32::try_from(credentials.pid).ok())
    }
    pub(crate) fn grant_launch_focus(&mut self, pid: u32, workspace: usize) -> bool {
        if pid == 0 || workspace != self.workspace || !self.launch_focus_allowed() {
            return false;
        }
        self.launch_focus = Some(LaunchFocus {
            pid,
            workspace,
            at: Instant::now(),
        });
        if let Some(window) = self
            .windows
            .iter()
            .find(|e| {
                e.workspace == workspace
                    && e.handle.is_some()
                    && !e.minimized
                    && self.window_pid(&e.window) == Some(pid)
            })
            .map(|e| e.window.clone())
        {
            self.apply_launch_focus(&window);
        }
        true
    }
    pub(crate) fn apply_launch_focus(&mut self, window: &Window) {
        let Some(grant) = &self.launch_focus else {
            return;
        };
        if grant.at.elapsed() > TTL
            || grant.workspace != self.workspace
            || !self.launch_focus_allowed()
        {
            self.launch_focus = None;
            return;
        }
        if self.window_pid(window) != Some(grant.pid) {
            return;
        }
        if !self.windows.iter().any(|e| {
            &e.window == window
                && e.workspace == grant.workspace
                && !e.minimized
                && e.handle.is_some()
        }) {
            return;
        }
        self.launch_focus = None;
        self.focus_window(window);
    }
    fn activation_source(&self, data: &XdgActivationTokenData, workspace: usize) -> bool {
        if self.lock.active()
            || self.popup_grab.is_some()
            || self.data_drag.is_some()
            || self.drag.is_some()
            || workspace != self.workspace
            || data.timestamp.elapsed() > TTL
            || data.app_id.as_ref().is_some_and(|id| id.len() > 256)
        {
            return false;
        }
        let (Some(source), Some((serial, seat)), Some(client_id), Some(event)) = (
            &data.surface,
            &data.serial,
            &data.client_id,
            &self.input_authority,
        ) else {
            return false;
        };
        if !source.alive()
            || source
                .client()
                .is_none_or(|client| &client.id() != client_id)
            || Seat::<Self>::from_resource(seat).as_ref() != Some(&self.seat)
            || *serial != event.serial
            || event.at.elapsed() > TTL
        {
            return false;
        }
        let root = self.root_surface(source);
        if root != event.root {
            return false;
        }
        let Some(focus) = self.seat.get_keyboard().and_then(|k| k.current_focus()) else {
            return false;
        };
        if !focus.alive() || self.root_surface(focus.surface()) != root {
            return false;
        }
        self.window_for(&root)
            .is_some_and(|window| self.space.element_location(&window).is_some())
            || layer_map_for_output(&self.output).layers().any(|layer| {
                layer.wl_surface() == &root
                    && smithay::backend::renderer::utils::with_renderer_surface_state(
                        &root,
                        |state| state.buffer().is_some(),
                    )
                    .unwrap_or(false)
            })
    }
    pub(crate) fn refresh_activation(&mut self) {
        if self
            .launch_focus
            .as_ref()
            .is_some_and(|g| g.at.elapsed() > TTL || g.workspace != self.workspace)
        {
            self.launch_focus = None;
        }
        if self.lock.active() {
            self.clear_activation();
            return;
        }
        self.activation.retain_tokens(|_, data| {
            data.timestamp.elapsed() <= TTL && data.surface.as_ref().is_some_and(|s| s.alive())
        });
        if self.pending_activation.as_ref().is_some_and(|p| {
            !p.target.alive() || !self.activation_source(&p.data, p.permit.workspace)
        }) {
            self.pending_activation = None;
        }
    }
    pub(crate) fn clear_activation(&mut self) {
        self.launch_focus = None;
        self.activation.retain_tokens(|_, _| false);
        self.pending_activation = None;
        self.activation_serial = None;
    }
    fn activation_target(&self, window: &Window, data: &XdgActivationTokenData) -> bool {
        self.windows.iter().any(|entry| {
            &entry.window == window
                && entry.workspace == self.workspace
                && entry.handle.as_ref().is_some_and(|handle| {
                    data.app_id
                        .as_ref()
                        .is_none_or(|app| app == &handle.app_id())
                })
        })
    }
    /// Apply only when a registered, previously authorized target gets its
    /// first mapped foreign handle and the original user grant is still live.
    pub(crate) fn apply_pending_activation(&mut self, window: &Window) {
        let matches = self
            .pending_activation
            .as_ref()
            .is_some_and(|pending| window.wl_surface().as_deref() == Some(&pending.target));
        if !matches {
            return;
        }
        if let Some(pending) = self.pending_activation.take()
            && self.activation_source(&pending.data, pending.permit.workspace)
            && self.activation_target(window, &pending.data)
        {
            self.focus_window(window);
        }
    }
}
impl XdgActivationHandler for Server {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation
    }
    fn token_created(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        self.refresh_activation();
        if self.activation.tokens().count() >= MAX_TOKENS
            || !self.activation_source(&data, self.workspace)
        {
            return false;
        }
        let Some((serial, _)) = data.serial.as_ref() else {
            return false;
        };
        if self.activation_serial == Some(*serial) {
            return false;
        }
        self.activation_serial = Some(*serial);
        data.user_data.insert_if_missing(|| Permit {
            workspace: self.workspace,
        });
        true
    }
    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        // Even rejected targets consume the bearer; no guessing/replay.
        if !self.activation.remove_token(&token) {
            return;
        }
        let Some(permit) = data.user_data.get::<Permit>() else {
            return;
        };
        if !self.activation_source(&data, permit.workspace) || !surface.alive() {
            return;
        }
        let Some(window) = self.window_for(&surface) else {
            return;
        };
        if !self
            .windows
            .iter()
            .any(|entry| entry.window == window && entry.workspace == self.workspace)
        {
            return;
        }
        if self.activation_target(&window, &data) {
            self.focus_window(&window);
        } else if self
            .windows
            .iter()
            .any(|entry| entry.window == window && entry.handle.is_none())
        {
            self.pending_activation = Some(PendingActivation {
                target: surface,
                permit: permit.clone(),
                data,
            });
        }
    }
}
delegate_xdg_activation!(Server);
