//! Signed releases of shared items: checked once, kept in the database, and
//! turned into names, dates and an order as far as their publishers have a say.
//!
//! What a release establishes depends on who may publish at the time, and one
//! release can correct another. So it is not worked out while a release is
//! stored but by [`settle`], from everything that is stored. That can be
//! repeated at any time and is, when the network starts: whatever an earlier
//! run did not get to is made up for.
//!
//! The lock of [`Cache`] is a leaf.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use parking_lot::Mutex;
use udm_core::release::{ReleaseRecord, SignedBytes};
use udm_core::{BuildId, CollectionId, ContentHash, DeviceId, ErrorKind, Result};
use udm_sharing::{Identity, VerifiedRelease, sign_release, verify_release};
use udm_storage::{StoredRelease, VersionEvent};

use super::facts;
use super::facts::Facts;
use crate::{Inner, now_unix};

const PAGE: u32 = 500;

/// The releases of one item, checked, by publisher and then by their order.
#[derive(Default)]
pub(super) struct Known {
    pub all: Vec<VerifiedRelease>,
    records: HashSet<ContentHash>,
}

#[derive(Default)]
pub(super) struct Cache(Mutex<Cached>);

#[derive(Default)]
struct Cached {
    /// Counts the changes, so that what was read before one is not kept.
    generation: u64,
    items: HashMap<CollectionId, Arc<Known>>,
}

impl Cache {
    /// A release was stored, or the item has another id or is gone.
    pub(super) fn forget(&self, id: CollectionId) {
        let mut cached = self.0.lock();
        cached.generation += 1;
        cached.items.remove(&id);
    }
}

/// A limit that others have used up, or a statement that contradicts another,
/// is no failure: it is left out.
pub(super) fn within_limits<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Err(error) if matches!(error.kind(), ErrorKind::LimitExceeded | ErrorKind::Conflict) => Ok(None),
        other => other.map(Some),
    }
}

pub(super) fn known(engine: &Inner, id: CollectionId) -> Result<Arc<Known>> {
    let generation = {
        let cached = engine.sharing.releases.0.lock();
        if let Some(found) = cached.items.get(&id) {
            return Ok(found.clone());
        }
        cached.generation
    };
    let mut known = Known::default();
    let mut offset = 0;
    loop {
        let page = engine.db.releases(id, offset, PAGE)?;
        offset += page.len() as u32;
        let last = page.len() < PAGE as usize;
        let now = now_unix();
        known.all.extend(page.iter().filter_map(|stored| verify_release(&stored.signed, now).ok()));
        if last {
            break;
        }
    }
    known.records = known.all.iter().map(VerifiedRelease::record_hash).collect();
    let known = Arc::new(known);
    let mut cached = engine.sharing.releases.0.lock();
    if cached.generation == generation {
        cached.items.insert(id, known.clone());
    }
    Ok(known)
}

impl Known {
    /// Whether exactly this release is here, without checking it again.
    pub(super) fn contains(&self, signed: &SignedBytes) -> bool {
        self.records.contains(&ContentHash::of(&signed.payload))
    }

    /// The last word of each publisher about each build. A publisher's own
    /// numbering says which that is.
    fn latest(&self) -> impl Iterator<Item = &VerifiedRelease> {
        let mut latest = BTreeMap::new();
        for release in &self.all {
            latest.insert((release.record().publisher, release.record().build), release);
        }
        latest.into_values()
    }

    /// For each build the newest release by somebody who may publish.
    pub(super) fn by_build(&self, id: CollectionId, current: &Facts) -> HashMap<BuildId, &VerifiedRelease> {
        let mut newest: HashMap<BuildId, &VerifiedRelease> = HashMap::new();
        for release in self.latest().filter(|release| current.may_publish(release.record().publisher, id)) {
            let record = release.record();
            let found = newest.entry(record.build).or_insert(release);
            if found.record().published_unix < record.published_unix {
                *found = release;
            }
        }
        newest
    }

    /// The last release of a build by one publisher.
    pub(super) fn last_of(&self, publisher: DeviceId, build: BuildId) -> Option<&ReleaseRecord> {
        let mut records = self.all.iter().map(VerifiedRelease::record);
        records.rfind(|record| record.publisher == publisher && record.build == build)
    }
}

/// Stores a checked release and the version it is about. False if it is here
/// already or there is no room for it. [`settle`] has to follow.
pub(super) fn store(engine: &Inner, release: &VerifiedRelease) -> Result<bool> {
    let record = release.record();
    let id = record.collection;
    let stored = StoredRelease {
        id: record.id,
        collection: id,
        publisher: record.publisher,
        sequence: record.sequence,
        build: record.build,
        signed: release.signed().clone(),
    };
    let new = engine.db.batch(|| {
        if within_limits(engine.db.put_release(&stored))? != Some(true) {
            return Ok(false);
        }
        engine.db.record_build(record.build, record.total_size, record.file_count)?;
        within_limits(engine.db.record_version(id, record.build, VersionEvent::Seen, now_unix()))?;
        Ok(true)
    })?;
    if new {
        engine.sharing.releases.forget(id);
    }
    Ok(new)
}

/// Signs and stores a release of this device.
pub(super) fn publish(engine: &Inner, identity: &Identity, record: &ReleaseRecord) -> Result<()> {
    let signed = sign_release(identity, record)?;
    store(engine, &verify_release(&signed, now_unix())?)?;
    settle(engine, record.collection)?;
    Ok(())
}

/// Makes names, dates and order of an item's versions agree with the releases
/// that count. What a former publisher established stays: losing a role does not
/// make earlier releases wrong. True if anything changed.
pub(super) fn settle(engine: &Inner, id: CollectionId) -> Result<bool> {
    let known = known(engine, id)?;
    if known.all.is_empty() {
        return Ok(false);
    }
    let current = facts(engine)?;
    let now = now_unix();
    let mut changed = false;
    engine.db.batch(|| {
        for release in known.latest() {
            let record = release.record();
            if !current.may_publish(record.publisher, id) {
                continue;
            }
            // Dated by when it was signed, not by when it got here: the same
            // release says the same however often and late it is looked at.
            let published = record.published_unix.min(now);
            let evidence = current.evidence(release, published);
            let publisher = (record.publisher != current.me).then_some(record.publisher);
            let (claims, relations) = (evidence.claims, evidence.relations);
            let applied = engine.db.apply_release(id, record.build, publisher, published, claims, relations);
            changed |= within_limits(applied)?.unwrap_or(false);
        }
        Ok(())
    })?;
    Ok(changed)
}
