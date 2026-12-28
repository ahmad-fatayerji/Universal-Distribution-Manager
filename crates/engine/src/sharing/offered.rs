//! Who offers what. Offers are kept while their device is away, replaced by what
//! it says next, and dropped when it is removed or blocked.
//!
//! An item that only others have is listed for as long as somebody offers it,
//! and forgotten afterwards.

use std::collections::{BTreeMap, BTreeSet};

use udm_api::Event;
use udm_core::{BuildId, CollectionId, DeviceId, Result};

use super::{book, facts};
use crate::{Inner, items, now_unix};

pub(super) type Offers = BTreeMap<CollectionId, BTreeSet<BuildId>>;

/// What came of new offers.
#[derive(Default)]
pub(super) struct Replaced {
    /// The items for which something else is on offer now.
    pub changed: BTreeSet<CollectionId>,
    /// An offer has no item to belong to: the last one who had offered it until
    /// then withdrew it at the same moment. It has to be asked for again.
    pub lost: bool,
}

enum Put {
    Same,
    Changed,
    NoItem,
}

/// Replaces what `device` offers.
pub(super) fn replace(engine: &Inner, device: DeviceId, offers: &Offers) -> Result<Replaced> {
    let now: BTreeSet<CollectionId> = offers.keys().copied().collect();
    let before = book(engine).read(|records| records.offered.get(&device).cloned().unwrap_or_default())?;
    if !now.is_subset(&before) {
        // Noted first, so that nothing is ever offered by a device that is not
        // known to offer it.
        book(engine).change(|records| records.offered.entry(device).or_default().extend(&now))?;
    }
    let nothing = BTreeSet::new();
    let mut replaced = Replaced::default();
    for &id in before.union(&now) {
        let builds = offers.get(&id).unwrap_or(&nothing);
        match put(engine, device, id, builds)? {
            Put::Same => {}
            Put::Changed => _ = replaced.changed.insert(id),
            Put::NoItem => replaced.lost |= !builds.is_empty(),
        }
    }
    if !facts(engine)?.is_known(device) {
        // Removed or blocked while this was going on.
        forget_strangers(engine)?;
    } else if before != now {
        book(engine).change(|records| {
            if let Some(offered) = records.offered.get_mut(&device) {
                *offered = now;
            }
            records.offered.retain(|_, offered| !offered.is_empty());
        })?;
    }
    Ok(replaced)
}

/// Stores what a device offers of one item.
fn put(engine: &Inner, device: DeviceId, id: CollectionId, builds: &BTreeSet<BuildId>) -> Result<Put> {
    let (put, unwanted) = engine.db.batch(|| {
        if engine.db.collection(id)?.is_none() {
            return Ok((Put::NoItem, false));
        }
        let offered = engine.db.offers(id)?;
        let had = offered.iter().filter(|(_, devices)| devices.iter().any(|offer| offer.device == device));
        let had: BTreeSet<BuildId> = had.map(|(build, _)| *build).collect();
        let listed: Vec<BuildId> = builds.iter().copied().collect();
        engine.db.set_offers(id, device, &listed, now_unix())?;
        let unwanted = engine.db.installations_of(id)?.is_empty() && engine.db.offers(id)?.is_empty();
        if unwanted {
            engine.db.remove_collection(id)?;
        }
        Ok((if had == *builds { Put::Same } else { Put::Changed }, unwanted))
    })?;
    if unwanted {
        engine.versions.forget_item(id);
        engine.sharing.releases.forget(id);
        engine.sharing.serving.forget(id);
        book(engine).change(|records| records.forget_collection(id))?;
    }
    Ok(put)
}

/// What people offered who were removed, blocked or left every shared group
/// disappears.
pub(super) fn forget_strangers(engine: &Inner) -> Result<()> {
    let current = facts(engine)?;
    let offered = book(engine).read(|records| records.offered.clone())?;
    let gone: BTreeMap<DeviceId, _> = offered.into_iter().filter(|(device, _)| !current.is_known(*device)).collect();
    if gone.is_empty() {
        return Ok(());
    }
    let mut changed = BTreeSet::new();
    for (device, items) in &gone {
        for &id in items {
            if let Put::Changed = put(engine, *device, id, &BTreeSet::new())? {
                changed.insert(id);
            }
        }
    }
    book(engine).change(|records| records.offered.retain(|device, _| !gone.contains_key(device)))?;
    tell(engine, &changed);
    Ok(())
}

/// Tells the rest of the app about items whose content on offer changed.
pub(super) fn tell(engine: &Inner, changed: &BTreeSet<CollectionId>) {
    for &id in changed {
        items::content_changed(engine, id);
    }
    if !changed.is_empty() {
        engine.emit(Event::SharingChanged);
    }
}
