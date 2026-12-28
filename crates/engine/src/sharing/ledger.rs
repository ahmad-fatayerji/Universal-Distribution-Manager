//! What is remembered about offers and about what friends have installed, in
//! `offers.dat`. A file of its own, so that the sharing records of an earlier
//! version stay readable.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use udm_core::{BuildId, CollectionId, DeviceId, GroupId, InvitationId, OfferId};

use super::book::Stored;
use super::facts::Facts;
use super::wire::WireAnswer;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Ledger {
    /// Offers made from here, oldest first.
    pub sent: Vec<Sent>,
    /// Offers made to this device, oldest first.
    pub received: Vec<Received>,
    /// What others have installed of items that are shared with them.
    pub versions: BTreeMap<(DeviceId, CollectionId), Installed>,
}

impl Stored for Ledger {
    const MAGIC: [u8; 8] = *b"UDMOFFER";
    const WHAT: &'static str = "the records of offers";
    // Offers are only notes about versions; sharing itself must go on without.
    const DISPENSABLE: bool = true;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) enum To {
    Friend(DeviceId),
    Group(GroupId),
    /// Whoever uses this invitation for a friend, which nobody has yet.
    Invite(InvitationId),
}

impl To {
    pub(super) fn invitation(self) -> Option<InvitationId> {
        match self {
            Self::Invite(id) => Some(id),
            Self::Friend(_) | Self::Group(_) => None,
        }
    }

    /// Who that is now: a friend who is not blocked, or the others in a group
    /// this device belongs to. An invitation is nobody yet.
    pub(super) fn people(self, facts: &Facts) -> BTreeSet<DeviceId> {
        let mut people: BTreeSet<DeviceId> = match self {
            To::Friend(device) => facts.friends.contains_key(&device).then_some(device).into_iter().collect(),
            To::Group(id) => facts.my_group(id).into_iter().flat_map(|group| group.members().keys().copied()).collect(),
            To::Invite(_) => BTreeSet::new(),
        };
        people.retain(|device| *device != facts.me && !facts.blocked.contains(device));
        people
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Sent {
    pub id: OfferId,
    pub collection: CollectionId,
    pub build: BuildId,
    pub audience: BTreeSet<To>,
    pub text: String,
    pub made: i64,
    /// What each device said about it, and when. How far a download has come is
    /// not kept here: it changes all the time.
    pub answers: BTreeMap<DeviceId, (WireAnswer, i64)>,
    /// Since when everyone has answered.
    pub answered: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Received {
    /// Names it on this device.
    pub id: OfferId,
    /// Names it on the device that made it.
    pub theirs: OfferId,
    pub from: DeviceId,
    pub collection: CollectionId,
    pub build: BuildId,
    pub text: String,
    pub received: i64,
    /// The sender says that the version cannot be had from there for now.
    pub gone: bool,
    /// The version has been installed at some time since.
    pub had: bool,
    /// The user had it fetched after the offer came.
    pub fetched: bool,
    pub not_now: bool,
    /// The user has been told that it arrived.
    pub announced: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Installed {
    pub build: BuildId,
    pub heard: i64,
}
