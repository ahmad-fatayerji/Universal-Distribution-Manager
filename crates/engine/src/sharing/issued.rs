//! Invitations made here, while they can still be listed: copied again while
//! nobody has used them, withdrawn, and waited for by offers.
//!
//! What became of one is not kept here: the sharing records say it for an
//! invitation for a friend, the group's history for one into a group. This file
//! holds what both lack, above all the text, which contains the secret. It is
//! sealed with the device's key and dropped as soon as the invitation is not
//! open any more.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use udm_api::{Event, Invitation, IssuedInvitation, Role};
use udm_core::{ContentHash, DeviceId, Error, ErrorKind, GroupId, InvitationId, Result};
use udm_sharing::{Identity, InviteStatus};

use super::book::{Book, Stored};
use super::ledger::To;
use super::{book, devices, existing_identity, friends, groups, ledger, refresh, social};
use crate::{Inner, now_unix, versions};

/// Invitations whose text is kept at once; the oldest give way.
const MAX_KEPT: usize = 400;
const PURPOSE: &str = "udm invitation kept on this device v1";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Kept {
    /// Oldest first.
    list: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    id: InvitationId,
    group: Option<GroupId>,
    role: Role,
    expires: i64,
    /// The text, while the invitation is open.
    sealed: Option<Vec<u8>>,
}

impl Stored for Kept {
    const MAGIC: [u8; 8] = *b"UDMINVTS";
    const WHAT: &'static str = "the invitations made here";
    // Without it they still work; only their texts cannot be copied again.
    const DISPENSABLE: bool = true;
}

impl Kept {
    /// Forgets those that are over, and the texts of used ones. `seen` were kept
    /// when `known` was looked up: one that was made since is not in there.
    fn settle(&mut self, seen: &BTreeSet<InvitationId>, known: &BTreeMap<InvitationId, Known>, now: i64) {
        self.list.retain_mut(|entry| {
            if !seen.contains(&entry.id) {
                return true;
            }
            let Some(known) = known.get(&entry.id).filter(|known| known.expires >= now) else { return false };
            if known.used_by.is_some() {
                entry.sealed = None;
            }
            true
        });
    }
}

/// What is known about one now.
struct Known {
    group: Option<GroupId>,
    role: Role,
    expires: i64,
    used_by: Option<DeviceId>,
}

fn kept(engine: &Inner) -> &Book<Kept> {
    engine.sharing.issued.get_or_init(|| Book::new(engine.config.data_dir.join("invitations.dat")))
}

fn not_open() -> Error {
    Error::new(ErrorKind::NotFound, "this invitation is not open any more")
}

/// Every invitation that can still be used or has been: not those that expired
/// unused, were withdrawn, or lead into a group this device has left.
fn known(engine: &Inner) -> Result<BTreeMap<InvitationId, Known>> {
    let now = now_unix();
    let mut found = BTreeMap::new();
    for invite in book(engine).read(|records| records.invites.clone())? {
        if invite.used_by.is_some() || invite.expires_unix >= now {
            let id = InvitationId(invite.secret_hash.0);
            let (expires, used_by) = (invite.expires_unix, invite.used_by);
            found.insert(id, Known { group: None, role: Role::Member, expires, used_by });
        }
    }
    let into_groups = kept(engine).read(|kept| {
        let into = kept.list.iter().filter(|entry| entry.group.is_some());
        into.map(|entry| (entry.id, entry.group, entry.role, entry.expires)).collect::<Vec<_>>()
    })?;
    if into_groups.is_empty() {
        return Ok(found);
    }
    let me = existing_identity(engine)?.map(|identity| identity.device_id());
    let states = groups::states(engine)?;
    for (id, group, role, expires) in into_groups {
        let state = states.iter().find(|state| Some(state.id()) == group);
        let state = state.filter(|state| me.is_some_and(|me| state.role(me).is_some()));
        let used_by = match state.and_then(|state| state.invite(ContentHash(id.0))) {
            Some(InviteStatus::Open { .. }) if expires >= now => None,
            Some(InviteStatus::Used { by }) => Some(by),
            _ => continue,
        };
        found.insert(id, Known { group, role, expires, used_by });
    }
    Ok(found)
}

/// Keeps the text of a new one.
pub(super) fn keep(
    engine: &Inner,
    identity: &Identity,
    invitation: &Invitation,
    group: Option<GroupId>,
    role: Role,
) -> Result<()> {
    let id = invitation.id;
    let sealed = identity.seal(PURPOSE, &id.0, invitation.text.as_bytes())?;
    let entry = Entry { id, group, role, expires: invitation.expires, sealed: Some(sealed) };
    kept(engine).change(|kept| {
        let now = now_unix();
        kept.list.retain(|old| old.expires >= now);
        let excess = (kept.list.len() + 1).saturating_sub(MAX_KEPT);
        kept.list.drain(..excess);
        kept.list.push(entry);
    })
}

/// Drops the texts that are not needed any more, and settles the offers that
/// wait: for whoever used the invitation, or ended with it. True if any offer
/// changed; the caller then calls `refresh`.
pub(super) fn settle(engine: &Inner) -> Result<bool> {
    let waiting = ledger(engine).read(|ledger| {
        let audiences = ledger.sent.iter().flat_map(|sent| &sent.audience);
        audiences.filter_map(|to| to.invitation()).collect::<BTreeSet<_>>()
    })?;
    let seen: BTreeSet<InvitationId> = kept(engine).read(|kept| kept.list.iter().map(|entry| entry.id).collect())?;
    if waiting.is_empty() && seen.is_empty() {
        return Ok(false);
    }
    let known = known(engine)?;
    let now = now_unix();
    kept(engine).change_if_different(|kept| kept.settle(&seen, &known, now))?;
    if waiting.is_empty() {
        return Ok(false);
    }
    let friends: BTreeSet<DeviceId> = devices(engine)?.into_iter().filter(|d| d.friend).map(|d| d.id).collect();
    let changed = ledger(engine).change_if_different(|ledger| {
        let mut changed = false;
        let mut arrived = BTreeSet::new();
        for sent in &mut ledger.sent {
            let waited: Vec<InvitationId> = sent.audience.iter().filter_map(|to| to.invitation()).collect();
            for id in waited {
                let next = match known.get(&id) {
                    Some(Known { used_by: Some(by), .. }) if friends.contains(by) => Some(To::Friend(*by)),
                    // Whoever used it is just being made a friend.
                    Some(known) if known.expires >= now => continue,
                    _ => None,
                };
                sent.audience.remove(&To::Invite(id));
                sent.audience.extend(next);
                arrived.extend(next);
                changed = true;
            }
        }
        // Of two offers of an item for one friend only the newer counts.
        let mut offered = BTreeSet::new();
        for sent in ledger.sent.iter_mut().rev() {
            sent.audience.retain(|to| !arrived.contains(to) || offered.insert((sent.collection, *to)));
        }
        ledger.sent.retain(|sent| !sent.audience.is_empty());
        changed
    })?;
    if changed {
        social::changed(engine);
    }
    Ok(changed)
}

/// [`settle`], and what follows from it.
pub(super) fn sweep(engine: &Inner) -> Result<()> {
    if settle(engine)? {
        refresh(engine)?;
    }
    Ok(())
}

/// Called every moment while this device is online, and now and then otherwise:
/// a text goes when its time is up, also if nobody looks.
pub(super) fn expire(engine: &Inner) -> Result<()> {
    let now = now_unix();
    let over = kept(engine).read(|kept| kept.list.iter().any(|entry| entry.expires < now))?;
    if over {
        sweep(engine)?;
        engine.emit(Event::SharingChanged);
    }
    Ok(())
}

pub(super) fn list(engine: &Inner) -> Result<Vec<IssuedInvitation>> {
    sweep(engine)?;
    let now = now_unix();
    let states = groups::states(engine)?;
    let mut cache = Default::default();
    let mut found = Vec::new();
    for (id, known) in known(engine)? {
        if known.expires < now {
            continue;
        }
        let group = known.group.map(|group| {
            let name = states.iter().find(|state| state.id() == group).map(|state| state.name().to_owned());
            (group, name.unwrap_or_default())
        });
        let used_by = match known.used_by {
            Some(device) => Some(versions::peer(engine, &mut cache, device)?),
            None => None,
        };
        found.push(IssuedInvitation { id, group, role: known.role, expires: known.expires, used_by });
    }
    found.sort_by(|a, b| b.expires.cmp(&a.expires).then_with(|| a.id.cmp(&b.id)));
    Ok(found)
}

#[cfg(test)]
pub(super) fn count(engine: &Inner) -> usize {
    kept(engine).read(|kept| kept.list.len()).unwrap()
}

/// The invitation, if it was made here and nobody has used it.
fn open(engine: &Inner, id: InvitationId) -> Result<(Option<GroupId>, i64)> {
    sweep(engine)?;
    match known(engine)?.get(&id) {
        Some(Known { used_by: None, group, expires, .. }) => Ok((*group, *expires)),
        Some(_) => Err(Error::new(ErrorKind::NotPossible, "this invitation was already used")),
        None => Err(not_open()),
    }
}

/// Refuses unless an offer may wait for it: an open invitation for a friend.
pub(super) fn check_waits(engine: &Inner, id: InvitationId) -> Result<()> {
    match open(engine, id)? {
        (None, _) => Ok(()),
        (Some(_), _) => {
            Err(Error::new(ErrorKind::NotPossible, "an offer can only wait for an invitation for a friend"))
        }
    }
}

/// An open invitation once more.
pub(super) fn text(engine: &Inner, id: InvitationId) -> Result<Invitation> {
    let (_, expires) = open(engine, id).map_err(|error| match error.kind() {
        // Its text is gone.
        ErrorKind::NotPossible => not_open(),
        _ => error,
    })?;
    let sealed = kept(engine).read(|kept| {
        let entry = kept.list.iter().find(|entry| entry.id == id);
        entry.and_then(|entry| entry.sealed.clone())
    })?;
    let gone = || Error::new(ErrorKind::NotFound, "the text of this invitation is not kept any more");
    let (sealed, identity) = sealed.zip(existing_identity(engine)?).ok_or_else(gone)?;
    let plain = identity.unseal(PURPOSE, &id.0, &sealed)?;
    let text = String::from_utf8(plain.to_vec()).map_err(|_| gone())?;
    Ok(Invitation { id, text, expires })
}

pub(super) fn withdraw(engine: &Inner, id: InvitationId) -> Result<()> {
    match open(engine, id)? {
        (Some(group), _) => friends::revoke(engine, group, ContentHash(id.0))?,
        (None, _) => {
            // Looked at again where it is removed: it may just have been used.
            let used = book(engine).change(|records| {
                let same = |hash: ContentHash| hash.0 == id.0;
                let used = records.invites.iter().any(|i| same(i.secret_hash) && i.used_by.is_some());
                records.invites.retain(|invite| invite.used_by.is_some() || !same(invite.secret_hash));
                used
            })?;
            if used {
                return Err(Error::new(ErrorKind::NotPossible, "this invitation was already used"));
            }
        }
    }
    kept(engine).change(|kept| kept.list.retain(|entry| entry.id != id))?;
    refresh(engine)?;
    engine.emit(Event::SharingChanged);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_that_is_made_while_the_others_are_looked_at_stays() {
        let id = |n| InvitationId([n; 32]);
        let entry = |n| Entry { id: id(n), group: None, role: Role::Member, expires: 100, sealed: Some(vec![n]) };
        let state = |used_by, expires| Known { group: None, role: Role::Member, expires, used_by };
        let mut kept = Kept { list: (1..=5).map(entry).collect() };
        let known = BTreeMap::from([
            (id(1), state(None, 100)),
            (id(2), state(Some(DeviceId([9; 32])), 100)),
            (id(3), state(None, 49)),
        ]);
        kept.settle(&(1..=4).map(id).collect(), &known, 50);
        let left: Vec<_> = kept.list.iter().map(|entry| (entry.id, entry.sealed.is_some())).collect();
        assert_eq!(left, [(id(1), true), (id(2), false), (id(5), true)]);
    }
}
