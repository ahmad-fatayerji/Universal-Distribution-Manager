//! What is remembered about offers and about what friends have installed, in
//! `offers.dat`. A file of its own, so that the sharing records of an earlier
//! version stay readable.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use udm_core::{BuildId, CollectionId, DeviceId, GroupId, OfferId};

use super::book::Stored;
use super::facts::Facts;
use super::wire::WireAnswer;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Ledger {
    /// Numbers the runs of the app, so that a message of an earlier one cannot
    /// pass for a newer one.
    pub epoch: u64,
    /// The newest message taken from each device.
    pub heard: BTreeMap<DeviceId, (u64, u64)>,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) enum To {
    Friend(DeviceId),
    Group(GroupId),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Sent {
    pub id: OfferId,
    pub collection: CollectionId,
    pub build: BuildId,
    pub audience: Vec<To>,
    pub text: String,
    pub made: i64,
    /// Groups to whose history the item was added for this offer.
    pub added: BTreeSet<GroupId>,
    /// What each device said about it, and when.
    pub answers: BTreeMap<DeviceId, (WireAnswer, i64)>,
    /// Since when everyone has answered.
    pub answered: Option<i64>,
}

impl Sent {
    /// Who it is for now: friends who are not blocked, and the others in the
    /// groups this device belongs to.
    pub(super) fn people(&self, facts: &Facts) -> BTreeSet<DeviceId> {
        let mut people = BTreeSet::new();
        for to in &self.audience {
            match to {
                To::Friend(device) => people.extend(facts.friends.contains_key(device).then_some(*device)),
                To::Group(id) => {
                    let mine = facts.groups.iter().find(|group| group.id() == *id && group.role(facts.me).is_some());
                    people.extend(mine.into_iter().flat_map(|group| group.members().keys().copied()));
                }
            }
        }
        people.retain(|device| *device != facts.me && !facts.blocked.contains(device));
        people
    }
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
    /// The version was installed already when the offer arrived.
    pub had_before: bool,
    /// The version has been installed since.
    pub had: bool,
    pub not_now: bool,
    /// The user has been told that it arrived.
    pub announced: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Installed {
    pub build: BuildId,
    pub heard: i64,
}
