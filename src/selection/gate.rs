//! Revocable selection ownership and FD relay. No clipboard bytes are copied
//! into the compositor. Previously issued offers remain revocable at read time.
use crate::server::Server;
use smithay::{
    input::Seat,
    reexports::{
        wayland_protocols::wp::primary_selection::zv1::server::zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1 as PrimarySource,
        wayland_server::{backend::ObjectId, protocol::wl_data_source::WlDataSource},
    },
    utils::IsAlive,
    wayland::selection::{
        SelectionHandler, SelectionTarget,
        data_device::{clear_data_device_selection, set_data_device_selection},
        primary_selection::{clear_primary_selection, set_primary_selection},
    },
};
use std::{
    collections::HashMap,
    os::fd::{AsFd, OwnedFd},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SelectionOwner {
    Clipboard(WlDataSource),
    Primary(PrimarySource),
}
impl SelectionOwner {
    fn alive(&self) -> bool {
        match self {
            Self::Clipboard(s) => s.alive(),
            Self::Primary(s) => s.alive(),
        }
    }
    fn cancel(&self) {
        if self.alive() {
            match self {
                Self::Clipboard(s) => s.cancelled(),
                Self::Primary(s) => s.cancelled(),
            }
        }
    }
    fn send(&self, mime: String, fd: OwnedFd) {
        match self {
            Self::Clipboard(s) => s.send(mime, fd.as_fd()),
            Self::Primary(s) => s.send(mime, fd.as_fd()),
        }
    }
}
/// A clipboard offer always passes through the compositor at read time,
/// rather than retaining an irrevocable shortcut to another client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevocableSelection {
    owner: SelectionOwner,
    generation: u64,
}
#[derive(Default)]
pub(crate) struct SelectionGate {
    clipboard: Option<RevocableSelection>,
    primary: Option<RevocableSelection>,
    pub(super) primary_mime: HashMap<ObjectId, Vec<String>>,
    sequence: u64,
}
impl SelectionGate {
    fn current(&self, target: SelectionTarget) -> Option<&RevocableSelection> {
        match target {
            SelectionTarget::Clipboard => self.clipboard.as_ref(),
            SelectionTarget::Primary => self.primary.as_ref(),
        }
    }
}
impl Server {
    pub(super) fn set_revocable_selection(
        &mut self,
        target: SelectionTarget,
        owner: Option<SelectionOwner>,
        mimes: Vec<String>,
    ) {
        let slot = match target {
            SelectionTarget::Clipboard => &mut self.selection_gate.clipboard,
            SelectionTarget::Primary => &mut self.selection_gate.primary,
        };
        if let Some(old) = slot.take()
            && owner.as_ref() != Some(&old.owner)
        {
            old.owner.cancel();
        }
        self.selection_gate.sequence = self.selection_gate.sequence.wrapping_add(1);
        let data = owner.map(|owner| RevocableSelection {
            owner,
            generation: self.selection_gate.sequence,
        });
        *slot = data.clone();
        match (target, data) {
            (SelectionTarget::Clipboard, Some(data)) => {
                set_data_device_selection(&self.dh, &self.seat, mimes, data)
            }
            (SelectionTarget::Primary, Some(data)) => {
                set_primary_selection(&self.dh, &self.seat, mimes, data)
            }
            (SelectionTarget::Clipboard, None) => clear_data_device_selection(&self.dh, &self.seat),
            (SelectionTarget::Primary, None) => clear_primary_selection(&self.dh, &self.seat),
        }
    }
    pub(crate) fn revoke_selections(&mut self) {
        self.set_revocable_selection(SelectionTarget::Clipboard, None, vec![]);
        self.set_revocable_selection(SelectionTarget::Primary, None, vec![]);
    }
    pub(crate) fn refresh_selections(&mut self) {
        for target in [SelectionTarget::Clipboard, SelectionTarget::Primary] {
            if self
                .selection_gate
                .current(target)
                .is_some_and(|s| !s.owner.alive())
            {
                self.set_revocable_selection(target, None, vec![]);
            }
        }
    }
    pub(super) fn selection_authorized(&self, id: &ObjectId) -> bool {
        !self.lock.active()
            && self
                .seat
                .get_keyboard()
                .is_some_and(|k| k.client_of_object_has_focus(id))
    }
}
pub(super) fn bounded_mimes(mimes: Vec<String>) -> Option<Vec<String>> {
    (mimes.len() <= 128
        && mimes
            .iter()
            .all(|m| !m.is_empty() && m.len() <= 512 && !m.chars().any(char::is_control)))
    .then_some(mimes)
}

impl SelectionHandler for Server {
    type SelectionUserData = RevocableSelection;
    fn send_selection(
        &mut self,
        target: SelectionTarget,
        mime: String,
        fd: OwnedFd,
        seat: Seat<Self>,
        offer: &RevocableSelection,
    ) {
        if !self.lock.active()
            && seat == self.seat
            && self.selection_gate.current(target) == Some(offer)
            && offer.owner.alive()
        {
            offer.owner.send(mime, fd);
        }
        // Drop fd immediately when revoked, including all old offer objects.
    }
}
