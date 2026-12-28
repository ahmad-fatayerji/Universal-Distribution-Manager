//! A small group and ways to act in it, honestly or not.
#![allow(dead_code)] // Each test binary uses its own part.

use udm_core::codec::{decode_framed, encode_framed};
use udm_core::release::SignedBytes;
use udm_core::{ContentHash, DeviceId, GroupId};
use udm_sharing::group::Entry;
use udm_sharing::{Action, GroupLog, Identity, Role};

pub const NOW: i64 = 1_800_000_000;
pub const LATER: i64 = NOW + 86_400;

pub struct Cast {
    pub owner: Identity,
    pub admin: Identity,
    pub second_admin: Identity,
    pub publisher: Identity,
    pub member: Identity,
    pub log: GroupLog,
}

pub fn cast() -> Cast {
    let [owner, admin, second_admin, publisher, member] = std::array::from_fn(|_| Identity::generate());
    let mut log = GroupLog::create(&owner, "Modders", NOW).unwrap();
    add_member(&mut log, &owner, &admin, Role::Admin);
    add_member(&mut log, &owner, &second_admin, Role::Admin);
    add_member(&mut log, &owner, &publisher, Role::Publisher);
    add_member(&mut log, &owner, &member, Role::Member);
    Cast { owner, admin, second_admin, publisher, member, log }
}

/// An entry signed as given, whatever the rules say about it.
pub fn forge(
    author: &Identity,
    group: GroupId,
    mut parents: Vec<ContentHash>,
    at_unix: i64,
    action: Action,
) -> SignedBytes {
    parents.sort_unstable();
    let entry = Entry { group, parents, author: author.device_id(), at_unix, action };
    author.sign("udm group entry v1", encode_framed(*b"UDMGENTR", 1, &entry).unwrap())
}

pub fn read(signed: &SignedBytes) -> Entry {
    decode_framed(*b"UDMGENTR", 1, &signed.payload, "an entry").unwrap()
}

pub fn hash(signed: &SignedBytes) -> ContentHash {
    ContentHash::of(&signed.payload)
}

/// Signs with ever new dates until the entry ranks before `rival`, as anyone
/// can who wants to win a tie.
pub fn forge_ahead_of(
    rival: &SignedBytes,
    author: &Identity,
    group: GroupId,
    parents: Vec<ContentHash>,
    action: Action,
) -> SignedBytes {
    let tries = (0..).map(|i| forge(author, group, parents.clone(), NOW + i, action.clone()));
    tries.into_iter().find(|entry| hash(entry) < hash(rival)).unwrap()
}

/// Brings `into` up to date with `from`.
pub fn sync(into: &mut GroupLog, from: &GroupLog) {
    let missing: Vec<_> = from.missing_for(&into.summary()).into_iter().cloned().collect();
    let report = into.insert_all(missing);
    assert!(report.rejected.is_empty(), "{:?}", report.rejected);
}

pub fn add_member(log: &mut GroupLog, by: &Identity, who: &Identity, role: Role) {
    let (invitation, _) = log.invite(by, role, LATER, Vec::new(), NOW).unwrap();
    let acceptance = invitation.accept(who, NOW).unwrap();
    log.admit(by, &acceptance, NOW).unwrap();
}

/// The logged action that admitted `member`.
pub fn join_of(log: &GroupLog, member: DeviceId) -> Action {
    log.entries()
        .map(|signed| read(signed).action)
        .find(|action| matches!(action, Action::Join { proof } if proof.signer == member))
        .unwrap()
}
