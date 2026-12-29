//! Group histories: loaded from the database once, extended by what this device
//! does and what members send, and stored entry by entry.
//!
//! The lock of [`Logs`] comes after the facts' rebuild lock and before the
//! sharing records. Nothing but the database and the records is used while it
//! is held.

use std::collections::{BTreeMap, HashSet};

use parking_lot::{Mutex, MutexGuard};
use udm_core::release::SignedBytes;
use udm_core::{ContentHash, DeviceId, Error, ErrorKind, GroupId, Result};
use udm_sharing::{Acceptance, Action, GroupLog, GroupState, Identity, Invitation, Role};

use super::{book, wire};
use crate::{Inner, now_unix};

const PAGE: u32 = 1000;

struct Stored {
    log: GroupLog,
    /// What the database holds, at the positions `0..saved.len()`.
    saved: HashSet<ContentHash>,
}

#[derive(Default)]
pub(super) struct Logs(Mutex<Option<BTreeMap<GroupId, Stored>>>);

type Held<'a> = MutexGuard<'a, Option<BTreeMap<GroupId, Stored>>>;

fn unknown() -> Error {
    Error::new(ErrorKind::NotFound, "this group is not known here")
}

fn load(engine: &Inner) -> Result<BTreeMap<GroupId, Stored>> {
    let founded = book(engine).read(|records| records.groups.clone())?;
    let mut all = BTreeMap::new();
    for group in engine.db.group_ids()? {
        let Some(genesis) = founded.get(&group) else { continue };
        let mut entries = Vec::new();
        loop {
            let page = engine.db.group_entries(group, entries.len() as u64, PAGE)?;
            let last = page.len() < PAGE as usize;
            entries.extend(page);
            if last {
                break;
            }
        }
        let saved = entries.iter().map(|entry| ContentHash::of(&entry.payload)).collect();
        match GroupLog::load(entries, *genesis) {
            Ok((log, report)) => {
                if !report.rejected.is_empty() {
                    let entries = report.rejected.len();
                    tracing::warn!(entries, "a stored group history has entries that no longer count");
                }
                all.insert(group, Stored { log, saved });
            }
            // The other groups still work.
            Err(error) => tracing::error!(%error, "a stored group history cannot be read"),
        }
    }
    Ok(all)
}

fn held(engine: &Inner) -> Result<Held<'_>> {
    let mut logs = engine.sharing.groups.0.lock();
    if logs.is_none() {
        *logs = Some(load(engine)?);
    }
    Ok(logs)
}

fn persist(engine: &Inner, group: GroupId, stored: &mut Stored) -> Result<()> {
    let saved = &stored.saved;
    let new: Vec<(ContentHash, &SignedBytes)> = stored
        .log
        .entries()
        .map(|entry| (ContentHash::of(&entry.payload), entry))
        .filter(|(hash, _)| !saved.contains(hash))
        .collect();
    if new.is_empty() {
        return Ok(());
    }
    let from = saved.len() as u64;
    engine.db.batch(|| {
        for (position, (_, entry)) in (from..).zip(&new) {
            engine.db.append_group_entry(group, position, entry)?;
        }
        Ok(())
    })?;
    let added: Vec<ContentHash> = new.into_iter().map(|(hash, _)| hash).collect();
    stored.saved.extend(added);
    Ok(())
}

/// Stores what was added to a group's history. If that fails, the histories are
/// read again when they are needed: what is in memory must not be ahead of what
/// is stored, or it would never be stored.
fn save(engine: &Inner, logs: &mut Held, group: GroupId) -> Result<()> {
    let stored = logs.as_mut().and_then(|logs| logs.get_mut(&group)).ok_or_else(unknown)?;
    let result = persist(engine, group, stored);
    if result.is_err() {
        **logs = None;
    }
    result
}

/// Stores a history that is new here. The founding hash goes first: entries
/// without it would be of no use.
fn keep(engine: &Inner, logs: &mut Held, log: GroupLog) -> Result<()> {
    let (group, genesis) = (log.id(), log.genesis_hash());
    book(engine).change(|records| _ = records.groups.insert(group, genesis))?;
    let mut stored = Stored { log, saved: HashSet::new() };
    engine.db.batch(|| {
        // A history that could not be read would be in the way.
        engine.db.remove_group(group)?;
        persist(engine, group, &mut stored)
    })?;
    logs.get_or_insert_default().insert(group, stored);
    Ok(())
}

pub(super) fn states(engine: &Inner) -> Result<Vec<GroupState>> {
    let logs = held(engine)?;
    Ok(logs.iter().flatten().map(|(_, stored)| stored.log.state().clone()).collect())
}

pub(super) fn create(engine: &Inner, identity: &Identity, name: &str) -> Result<GroupId> {
    let log = GroupLog::create(identity, name, now_unix())?;
    let group = log.id();
    keep(engine, &mut held(engine)?, log)?;
    Ok(group)
}

/// Forgets a group that only this device is in, with its history and what is
/// shared with it.
pub(super) fn remove(engine: &Inner, identity: &Identity, group: GroupId) -> Result<()> {
    let mut logs = held(engine)?;
    let stored = logs.iter().flatten().find(|(id, _)| **id == group).ok_or_else(unknown)?.1;
    // Somebody may have accepted an invitation at this very moment.
    if stored.log.state().members().keys().any(|member| *member != identity.device_id()) {
        return Err(Error::new(ErrorKind::NotPossible, "somebody has joined this group in the meantime"));
    }
    // The founding hash first: a history without it is not read again.
    book(engine).change(|records| _ = records.groups.remove(&group))?;
    logs.get_or_insert_default().remove(&group);
    engine.db.remove_group(group)
}

/// Runs a change of this device on a group's log and stores what it added.
fn change<T>(engine: &Inner, group: GroupId, work: impl FnOnce(&mut GroupLog) -> Result<T>) -> Result<T> {
    let mut logs = held(engine)?;
    let stored = logs.get_or_insert_default().get_mut(&group).ok_or_else(unknown)?;
    let value = work(&mut stored.log)?;
    save(engine, &mut logs, group)?;
    Ok(value)
}

pub(super) fn append(engine: &Inner, identity: &Identity, group: GroupId, action: Action) -> Result<()> {
    change(engine, group, |log| log.append(identity, action, now_unix()).map(drop))
}

pub(super) fn invite(
    engine: &Inner,
    identity: &Identity,
    group: GroupId,
    role: Role,
    expires: i64,
    hints: Vec<Vec<u8>>,
) -> Result<Invitation> {
    change(engine, group, |log| {
        let allowed = log.state().role(identity.device_id()).is_some_and(|own| own >= Role::Admin && role < own);
        if !allowed {
            let message = "your role in this group does not allow this invitation";
            return Err(Error::new(ErrorKind::Unauthorized, message));
        }
        Ok(log.invite(identity, role, expires, hints, now_unix())?.0)
    })
}

/// Lets the sender of `acceptance` into whichever group its invitation is for.
pub(super) fn admit(engine: &Inner, identity: &Identity, acceptance: &Acceptance) -> Result<GroupId> {
    let mut logs = held(engine)?;
    let mut result = Err(Error::new(ErrorKind::Unauthorized, "this invitation is not known here"));
    for (group, stored) in logs.iter_mut().flatten() {
        result = stored.log.admit(identity, acceptance, now_unix()).map(|_| *group);
        if result.is_ok() {
            break;
        }
    }
    let group = result?;
    save(engine, &mut logs, group)?;
    Ok(group)
}

fn with_log<T>(engine: &Inner, group: GroupId, work: impl FnOnce(&GroupLog) -> T) -> Result<T> {
    let logs = held(engine)?;
    logs.as_ref().and_then(|logs| logs.get(&group)).map(|stored| work(&stored.log)).ok_or_else(unknown)
}

/// The number of entries.
pub(super) fn length(engine: &Inner, group: GroupId) -> Result<u64> {
    with_log(engine, group, |log| log.entries().len() as u64)
}

pub(super) fn is_member(engine: &Inner, group: GroupId, device: DeviceId) -> Result<bool> {
    with_log(engine, group, |log| log.state().role(device).is_some())
}

/// What to say is here when asking for the rest.
pub(super) fn summary(engine: &Inner, group: GroupId) -> Result<Vec<ContentHash>> {
    with_log(engine, group, GroupLog::summary)
}

/// The history from its start, as much as fits an answer. The rest is fetched
/// like any other news.
pub(super) fn from_start(engine: &Inner, group: GroupId) -> Result<Vec<SignedBytes>> {
    with_log(engine, group, |log| fitting(log.entries(), wire::JOIN_ROOM))
}

/// The end of the history as it was with `length` entries, for someone who
/// knows most of it and is not to hear of what came later.
pub(super) fn end_of(engine: &Inner, group: GroupId, length: u64) -> Result<Vec<SignedBytes>> {
    with_log(engine, group, |log| {
        let entries: Vec<_> = log.entries().take(usize::try_from(length).unwrap_or(usize::MAX)).collect();
        let mut end = fitting(entries.into_iter().rev(), wire::PARTING_ROOM);
        end.reverse();
        end
    })
}

fn fitting<'a>(entries: impl Iterator<Item = &'a SignedBytes>, mut room: usize) -> Vec<SignedBytes> {
    let mut taken = Vec::new();
    for entry in entries.take(wire::MAX_ENTRIES) {
        let Some(left) = room.checked_sub(wire::size_of_signed(entry)) else { break };
        room = left;
        taken.push(entry.clone());
    }
    taken
}

/// What `device` lacks of the groups it asked about and may see.
pub(super) fn missing(
    engine: &Inner,
    me: DeviceId,
    device: DeviceId,
    asked: &[(GroupId, Vec<ContentHash>)],
) -> Result<Vec<wire::GroupNews>> {
    let logs = held(engine)?;
    let Some(logs) = logs.as_ref() else { return Ok(Vec::new()) };
    let mut room = wire::GROUP_ROOM;
    let mut entries_left = wire::MAX_ENTRIES;
    let mut news = Vec::new();
    for (group, summary) in asked {
        let Some(stored) = logs.get(group) else { continue };
        let state = stored.log.state();
        if state.role(me).is_none() || state.role(device).is_none() {
            continue;
        }
        let mut entries = fitting(stored.log.missing_for(summary).into_iter(), room);
        entries.truncate(entries_left);
        entries_left -= entries.len();
        room -= entries.iter().map(wire::size_of_signed).sum::<usize>();
        news.push(wire::GroupNews { group: *group, entries });
    }
    Ok(news)
}

/// The groups that `device` belongs to with this device, and what is held of
/// them.
pub(super) fn summaries(engine: &Inner, me: DeviceId, device: DeviceId) -> Result<Vec<(GroupId, Vec<ContentHash>)>> {
    let logs = held(engine)?;
    let shared = logs.iter().flatten().filter(|(_, stored)| {
        let state = stored.log.state();
        state.role(me).is_some() && state.role(device).is_some()
    });
    Ok(shared.take(wire::MAX_GROUPS).map(|(group, stored)| (*group, stored.log.summary())).collect())
}

/// Takes in entries of a known group. True if any was new.
pub(super) fn receive(engine: &Inner, group: GroupId, entries: Vec<SignedBytes>) -> Result<bool> {
    let mut logs = held(engine)?;
    let Some(stored) = logs.get_or_insert_default().get_mut(&group) else { return Ok(false) };
    let report = stored.log.insert_all(entries);
    if !report.rejected.is_empty() {
        tracing::warn!(entries = report.rejected.len(), "refused entries of a group history");
    }
    save(engine, &mut logs, group)?;
    Ok(report.added > 0)
}

/// Takes in the history of a group this device was just let into. If it was in
/// the group before, what it has goes on from there.
pub(super) fn join(engine: &Inner, group: GroupId, genesis: ContentHash, entries: Vec<SignedBytes>) -> Result<()> {
    let mut logs = held(engine)?;
    if let Some(stored) = logs.get_or_insert_default().get_mut(&group).filter(|s| s.log.genesis_hash() == genesis) {
        let report = stored.log.insert_all(entries);
        if !report.rejected.is_empty() {
            tracing::warn!(entries = report.rejected.len(), "refused entries of a group history");
        }
        return save(engine, &mut logs, group);
    }
    let (log, report) = GroupLog::load(entries, genesis)?;
    if log.id() != group || !report.rejected.is_empty() {
        return Err(Error::malformed("the group history does not fit the invitation"));
    }
    keep(engine, &mut logs, log)
}
