//! Session-local idle notification and visible-surface inhibition. No host
//! power action, lock, DPMS, or application launch is performed here.
use crate::server::Server;
use smithay::{
    input::Seat,
    reexports::{
        wayland_protocols::{
            ext::idle_notify::v1::server::{
                ext_idle_notification_v1 as notification, ext_idle_notifier_v1 as notifier,
            },
            wp::idle_inhibit::zv1::server::{
                zwp_idle_inhibit_manager_v1 as manager, zwp_idle_inhibitor_v1 as inhibitor,
            },
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            backend::ClientId, protocol::wl_surface::WlSurface,
        },
    },
    utils::IsAlive,
};
use std::time::{Duration, Instant};

const MAX_NOTIFICATIONS: usize = 256;
const MAX_INHIBITORS: usize = 256;
const MAX_PER_CLIENT: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Transition {
    Idled,
    Resumed,
}

/// Monotonic state independent of a particular backend or event loop.
struct Clock {
    since: Instant,
    timeout: Duration,
    ignore_inhibitor: bool,
    inhibited: bool,
    idle: bool,
}
impl Clock {
    fn new(now: Instant, timeout_ms: u32, ignore_inhibitor: bool) -> Self {
        // The protocol's uint32 milliseconds is bounded (about 49.7 days).
        Self {
            since: now,
            timeout: Duration::from_millis(u64::from(timeout_ms)),
            ignore_inhibitor,
            inhibited: false,
            idle: false,
        }
    }

    fn activity(&mut self, now: Instant) -> Option<Transition> {
        self.since = now;
        if std::mem::take(&mut self.idle) {
            Some(Transition::Resumed)
        } else {
            None
        }
    }

    fn tick(&mut self, now: Instant, visible_inhibitor: bool) -> Option<Transition> {
        let inhibited = visible_inhibitor && !self.ignore_inhibitor;
        if self.idle {
            // A newly created inhibitor is not a user activity or wake event.
            // Already-idled objects resume only on legitimate input.
            self.inhibited = inhibited;
            return None;
        }
        if self.inhibited && !inhibited {
            // Removing the last visible inhibitor starts a fresh timeout rather
            // than immediately idling after a long video playback interval.
            self.since = now;
        }
        self.inhibited = inhibited;
        if !inhibited && now.saturating_duration_since(self.since) >= self.timeout {
            self.idle = true;
            return Some(Transition::Idled);
        }
        None
    }
}

struct Notification {
    resource: notification::ExtIdleNotificationV1,
    client: ClientId,
    clock: Clock,
}
impl Notification {
    fn send(&self, transition: Option<Transition>) {
        match transition {
            Some(Transition::Idled) => self.resource.idled(),
            Some(Transition::Resumed) => self.resource.resumed(),
            None => {}
        }
    }
}

struct Inhibitor {
    resource: inhibitor::ZwpIdleInhibitorV1,
    client: ClientId,
    surface: WlSurface,
}

pub(crate) struct IdleState {
    notifications: Vec<Notification>,
    inhibitors: Vec<Inhibitor>,
    output_active: bool,
}
impl Default for IdleState {
    fn default() -> Self {
        Self {
            notifications: Vec::new(),
            inhibitors: Vec::new(),
            output_active: true,
        }
    }
}
impl IdleState {
    pub(crate) fn register_globals(dh: &DisplayHandle) {
        // v2 also supports the input-only request; both variants are tested.
        dh.create_global::<Server, notifier::ExtIdleNotifierV1, _>(2, ());
        dh.create_global::<Server, manager::ZwpIdleInhibitManagerV1, _>(1, ());
    }

    #[cfg(test)]
    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.notifications.len(), self.inhibitors.len())
    }

    fn prune(&mut self) {
        self.notifications.retain(|item| item.resource.is_alive());
        self.inhibitors
            .retain(|item| item.resource.is_alive() && item.surface.alive());
    }

    #[cfg(any(feature = "drm", test))]
    pub(crate) fn set_output_active(&mut self, active: bool) {
        self.output_active = active;
    }

    pub(crate) fn activity(&mut self, now: Instant) {
        self.notifications.retain(|item| item.resource.is_alive());
        for item in &mut self.notifications {
            let change = item.clock.activity(now);
            item.send(change);
        }
    }

    fn tick(&mut self, now: Instant, visible_inhibitor: bool) {
        for item in &mut self.notifications {
            let change = item.clock.tick(now, visible_inhibitor);
            item.send(change);
        }
    }
}

impl Server {
    pub(crate) fn refresh_idle(&mut self, now: Instant) {
        self.idle.prune();
        if self.idle.notifications.is_empty() {
            return;
        }
        let inhibited = self.idle.output_active
            && !self.lock.active()
            && !self.idle.inhibitors.is_empty()
            && crate::idle_visibility::any_visible(
                self,
                self.idle
                    .inhibitors
                    .iter()
                    .map(|item| &item.surface)
                    .collect(),
            );
        self.idle.tick(now, inhibited);
    }
}

impl GlobalDispatch<notifier::ExtIdleNotifierV1, ()> for Server {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<notifier::ExtIdleNotifierV1>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}
impl Dispatch<notifier::ExtIdleNotifierV1, ()> for Server {
    fn request(
        state: &mut Self,
        client: &Client,
        _: &notifier::ExtIdleNotifierV1,
        request: notifier::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        let (id, timeout, seat, ignore_inhibitor) = match request {
            notifier::Request::GetIdleNotification { id, timeout, seat } => {
                (id, timeout, seat, false)
            }
            notifier::Request::GetInputIdleNotification { id, timeout, seat } => {
                (id, timeout, seat, true)
            }
            _ => return,
        };
        state.idle.prune();
        let client = client.id();
        let resource = init.init(id, ());
        if Seat::<Server>::from_resource(&seat).as_ref() != Some(&state.seat)
            || state.idle.notifications.len() >= MAX_NOTIFICATIONS
            || state
                .idle
                .notifications
                .iter()
                .filter(|entry| entry.client == client)
                .count()
                >= MAX_PER_CLIENT
        {
            // Protocol has no declared manager errors; use a fatal, explicit
            // implementation error rather than silently returning a dead handle.
            resource.post_error(0u32, "Unknown seat or idle notification limit exceeded");
            return;
        }
        state.idle.notifications.push(Notification {
            resource,
            client,
            clock: Clock::new(Instant::now(), timeout, ignore_inhibitor),
        });
    }
}
impl Dispatch<notification::ExtIdleNotificationV1, ()> for Server {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &notification::ExtIdleNotificationV1,
        _: notification::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
    fn destroyed(
        state: &mut Self,
        _: ClientId,
        resource: &notification::ExtIdleNotificationV1,
        _: &(),
    ) {
        state
            .idle
            .notifications
            .retain(|item| item.resource != *resource);
    }
}
impl GlobalDispatch<manager::ZwpIdleInhibitManagerV1, ()> for Server {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<manager::ZwpIdleInhibitManagerV1>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}
impl Dispatch<manager::ZwpIdleInhibitManagerV1, ()> for Server {
    fn request(
        state: &mut Self,
        client: &Client,
        _: &manager::ZwpIdleInhibitManagerV1,
        request: manager::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        let manager::Request::CreateInhibitor { id, surface } = request else {
            return;
        };
        state.idle.prune();
        let client = client.id();
        let resource = init.init(id, ());
        if !surface.alive()
            || surface.client().is_none_or(|owner| owner.id() != client)
            || state.idle.inhibitors.len() >= MAX_INHIBITORS
            || state
                .idle
                .inhibitors
                .iter()
                .filter(|entry| entry.client == client)
                .count()
                >= MAX_PER_CLIENT
        {
            resource.post_error(0u32, "Invalid surface or idle inhibitor limit exceeded");
            return;
        }
        state.idle.inhibitors.push(Inhibitor {
            resource,
            client,
            surface,
        });
    }
}
impl Dispatch<inhibitor::ZwpIdleInhibitorV1, ()> for Server {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &inhibitor::ZwpIdleInhibitorV1,
        _: inhibitor::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
    fn destroyed(state: &mut Self, _: ClientId, resource: &inhibitor::ZwpIdleInhibitorV1, _: &()) {
        state
            .idle
            .inhibitors
            .retain(|item| item.resource != *resource);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    #[test]
    fn monotonic_timeout_resume_and_repeat() {
        let start = Instant::now();
        let mut c = Clock::new(start, 100, false);
        assert_eq!(c.tick(at(start, 99), false), None);
        assert_eq!(c.tick(at(start, 100), false), Some(Transition::Idled));
        assert_eq!(c.tick(at(start, 400), false), None);
        assert_eq!(c.activity(at(start, 500)), Some(Transition::Resumed));
        assert_eq!(c.activity(at(start, 510)), None);
        assert_eq!(c.tick(at(start, 609), false), None);
        assert_eq!(c.tick(at(start, 610), false), Some(Transition::Idled));
    }
    #[test]
    fn inhibitor_visibility_restart_and_input_only() {
        let start = Instant::now();
        let mut c = Clock::new(start, 100, false);
        let mut input = Clock::new(start, 100, true);
        assert_eq!(c.tick(at(start, 100), true), None);
        assert_eq!(input.tick(at(start, 100), true), Some(Transition::Idled));
        assert_eq!(c.tick(at(start, 10_000), true), None);
        assert_eq!(c.tick(at(start, 10_001), false), None);
        assert_eq!(c.tick(at(start, 10_101), false), Some(Transition::Idled));
    }
    #[test]
    fn late_inhibitor_does_not_fake_resume_zero_timeout() {
        let start = Instant::now();
        let mut c = Clock::new(start, 0, false);
        assert_eq!(c.tick(start, false), Some(Transition::Idled));
        assert_eq!(c.tick(at(start, 1), true), None);
        assert_eq!(c.activity(at(start, 2)), Some(Transition::Resumed));
        assert_eq!(c.tick(at(start, 3), true), None);
        assert_eq!(c.tick(at(start, 4), false), Some(Transition::Idled));
        let mut long = Clock::new(start, u32::MAX, false);
        assert_eq!(long.tick(at(start, 60_000), false), None);
    }
}
