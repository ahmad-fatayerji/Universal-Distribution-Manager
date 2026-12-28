//! Who may do what. Every answer is "no" unless something says "yes", and a
//! blocked device gets "no" whatever else says.
//!
//! A group cannot decide on its own what this device shares: a collection
//! counts for a group only if the user accepted that pairing here
//! ([`Access::accepted`]). Otherwise any publisher could name a private
//! collection in their group and be served its files.

use std::collections::{BTreeMap, BTreeSet};

use udm_core::{CollectionId, DeviceId, GroupId};

use crate::{GroupState, Role};

/// What the user arranged directly with one paired device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Friend {
    /// Collections this device offers to the friend.
    pub may_download: BTreeSet<CollectionId>,
    /// Collections for which the user accepts the friend's releases.
    pub may_publish: BTreeSet<CollectionId>,
}

/// The facts a decision is based on. Borrowed from the engine for one question
/// or many.
#[derive(Debug, Clone, Copy)]
pub struct Access<'a> {
    /// This device.
    pub me: DeviceId,
    /// Collections this device created.
    pub own: &'a BTreeSet<CollectionId>,
    pub groups: &'a [&'a GroupState],
    /// `(group, collection)` pairs the user has agreed to take part in.
    pub accepted: &'a BTreeSet<(GroupId, CollectionId)>,
    pub friends: &'a BTreeMap<DeviceId, Friend>,
    pub blocked: &'a BTreeSet<DeviceId>,
}

impl Access<'_> {
    /// May `device` be sent the content and version information of
    /// `collection`?
    pub fn may_download(&self, device: DeviceId, collection: CollectionId) -> bool {
        !self.blocked.contains(&device)
            && (self.friends.get(&device).is_some_and(|f| f.may_download.contains(&collection))
                || self.groups_sharing(collection).any(|group| group.role(device).is_some()))
    }

    /// Are releases signed by `device` authoritative for `collection`?
    pub fn may_publish(&self, device: DeviceId, collection: CollectionId) -> bool {
        !self.blocked.contains(&device)
            && ((device == self.me && self.own.contains(&collection))
                || self.friends.get(&device).is_some_and(|f| f.may_publish.contains(&collection))
                || self.groups_sharing(collection).any(|group| group.role(device) >= Some(Role::Publisher)))
    }

    /// May `device` read the log of `group`, and is it worth listening to about
    /// it? Only current members: the log names everyone who belongs.
    pub fn may_sync_group(&self, device: DeviceId, group: &GroupState) -> bool {
        !self.blocked.contains(&device) && group.role(self.me).is_some() && group.role(device).is_some()
    }

    /// May `device` invite someone into `group` with `role`?
    pub fn may_invite(&self, device: DeviceId, group: &GroupState, role: Role) -> bool {
        !self.blocked.contains(&device) && group.role(device).is_some_and(|own| own >= Role::Admin && role < own)
    }

    /// Is there any reason to talk to `device` at all: a friend, or a member of
    /// a group this device is in?
    pub fn is_known(&self, device: DeviceId) -> bool {
        !self.blocked.contains(&device)
            && (self.friends.contains_key(&device)
                || self.groups.iter().any(|group| self.may_sync_group(device, group)))
    }

    /// Groups that share `collection`, that this device still belongs to, and
    /// for which the user accepted it.
    fn groups_sharing(&self, collection: CollectionId) -> impl Iterator<Item = &GroupState> {
        self.groups.iter().copied().filter(move |group| {
            group.shares(collection)
                && group.role(self.me).is_some()
                && self.accepted.contains(&(group.id(), collection))
        })
    }
}
