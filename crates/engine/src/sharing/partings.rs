//! Telling people that they, or this device, are no longer in a group. They
//! cannot ask for its history any more, so its end is sent to them, also days
//! later if they are away now.

use std::collections::{BTreeMap, BTreeSet};

use udm_core::{DeviceId, ErrorKind, GroupId, Result};

use super::book::Parting;
use super::node::{self, Running};
use super::worker::Task;
use super::{book, exchange, facts, groups};
use crate::{Inner, now_unix};

/// Somebody who has not been seen for this long is not told.
const PATIENCE: i64 = 30 * 86_400;

/// Notes that these people have to be told, now that the group's history says
/// so.
pub(super) fn note(engine: &Inner, group: GroupId, people: &BTreeSet<DeviceId>) -> Result<()> {
    let parting = Parting { entries: groups::length(engine, group)?, since: now_unix() };
    book(engine).change(|records| records.partings.extend(people.iter().map(|device| ((*device, group), parting))))?;
    for &device in people {
        engine.sharing.queue.soon(device);
        engine.sharing.queue.push(Task::Call(device));
    }
    Ok(())
}

/// Somebody is in the group again: what was to be told is not true any more.
/// `None` is this device.
pub(super) fn withdraw(engine: &Inner, group: GroupId, device: Option<DeviceId>) -> Result<()> {
    let concerned = |(to, of): &(DeviceId, GroupId)| *of == group && device.is_none_or(|device| *to == device);
    if book(engine).read(|records| records.partings.keys().any(concerned))? {
        book(engine).change(|records| records.partings.retain(|key, _| !concerned(key)))?;
    }
    Ok(())
}

/// Who has not been told yet.
pub(super) fn waiting(engine: &Inner) -> Result<BTreeSet<DeviceId>> {
    let expired = |parting: &Parting| parting.since + PATIENCE < now_unix();
    if book(engine).read(|records| records.partings.values().any(expired))? {
        book(engine).change(|records| records.partings.retain(|_, parting| !expired(parting)))?;
    }
    let current = facts(engine)?;
    book(engine).read(|records| {
        let devices = records.partings.keys().map(|(device, _)| *device);
        devices.filter(|device| !current.blocked.contains(device)).collect()
    })
}

/// Sends `device` what it has not been told.
pub(super) fn tell(engine: &Inner, running: &Running, device: DeviceId) -> Result<()> {
    let current = facts(engine)?;
    let open: BTreeMap<GroupId, Parting> = book(engine).read(|records| {
        let theirs = records.partings.iter().filter(|((to, _), _)| *to == device);
        theirs.map(|((_, group), parting)| (*group, *parting)).collect()
    })?;
    if open.is_empty() || current.blocked.contains(&device) {
        return Ok(());
    }
    for (group, parting) in open {
        let entries = groups::end_of(engine, group, parting.entries)?;
        match exchange::depart(running, device, group, entries) {
            // Out of reach. Everything else is an answer.
            Err(error) if matches!(error.kind(), ErrorKind::Network | ErrorKind::Cancelled) => return Err(error),
            Err(error) => tracing::debug!(%error, "somebody did not want to know about leaving a group"),
            Ok(()) => {}
        }
        book(engine).change(|records| {
            // Unless there is something newer to tell.
            if records.partings.get(&(device, group)) == Some(&parting) {
                records.partings.remove(&(device, group));
            }
        })?;
    }
    if !current.is_known(device) {
        node::disconnect(engine, device);
    }
    Ok(())
}
