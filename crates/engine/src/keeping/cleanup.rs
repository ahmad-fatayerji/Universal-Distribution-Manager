//! "Free up space", and the quiet collection of blocks that nobody owns.
//!
//! A clean-up removes the kept versions that the item's retention setting does
//! not ask for, safety copies that were turned off, original files that no
//! add-on hides any more, what cancelled and failed updates had downloaded, and
//! whatever has no owner. It only touches the chunk store, never a user's folder.
//!
//! It answers a question the user was asked, so it needs a preview and removes
//! no version and no download that the preview did not count, and no version
//! that was pinned since.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use parking_lot::Mutex;
use udm_api::{CleanupPreview, Event, JobKind, JobOutcome};
use udm_core::{BlobRef, BuildId, CollectionId, Error, ErrorKind, JobId, OpContext, Phase, Result, TransactionId};
use udm_storage::retention::decide;
use udm_storage::{ChunkStore, Owner};

use super::copy::{self, Leftover};
use super::{candidates, forget_unpinned, superseded};
use crate::items::{self, ItemRecord};
use crate::jobs::{self, JobSpec, Step};
use crate::{Inner, update, versions};

type Versions = Vec<(CollectionId, BuildId)>;

/// What the user was told would go.
#[derive(Clone)]
struct Shown {
    copies: HashSet<CollectionId>,
    versions: HashSet<(CollectionId, BuildId)>,
    downloads: HashSet<TransactionId>,
}

/// The last preview of each scope (one item, or everything).
#[derive(Default)]
pub(super) struct Previewed(Mutex<HashMap<Option<CollectionId>, Shown>>);

/// What a clean-up of one scope would remove now.
pub(super) struct Removal {
    /// Grouped by item, the order of the preview.
    versions: Versions,
    /// What is left of safety copies that are off.
    copies: Vec<(CollectionId, Leftover)>,
    /// Items whose original files are no longer hidden by add-ons.
    originals: Vec<CollectionId>,
    /// Of updates that could be continued.
    downloads: Vec<TransactionId>,
    /// Data of updates that nobody knows any more. Only filled when everything
    /// is cleaned up.
    transactions: Vec<TransactionId>,
    everything: bool,
}

/// How much a removal frees.
pub(super) struct Freed {
    pub(super) total: u64,
    /// Leftovers and partial downloads, part of `total`.
    pub(super) temporary: u64,
}

fn scope(engine: &Inner, id: Option<CollectionId>) -> Result<Vec<ItemRecord>> {
    match id {
        Some(id) => Ok(vec![items::find(engine, id)?]),
        None => items::records(engine),
    }
}

/// Updates that hold data in the store and will not be continued.
fn stale_transactions(engine: &Inner, store: &ChunkStore) -> Result<Vec<TransactionId>> {
    // Listed first: whoever stores data is in use before it does.
    let mut held = store.transactions()?;
    let in_use = update::transactions_in_use(engine)?;
    held.retain(|transaction| !in_use.contains(transaction));
    Ok(held)
}

/// The kept versions of an item that its retention setting does not ask for.
pub(super) fn unwanted(engine: &Inner, item: &ItemRecord) -> Result<Vec<BuildId>> {
    // An update to a kept version that was interrupted can only be finished
    // while that version is still there.
    let started: Vec<BuildId> = engine.db.checkpoints(item.id())?.iter().map(|update| update.target).collect();
    let candidates = candidates(engine, item, item.installation.base_build, &started)?;
    let mut unwanted = decide(item.collection.retention, &candidates).remove;
    unwanted.extend(superseded(engine, item)?.into_iter().filter(|build| !started.contains(build)));
    Ok(unwanted)
}

/// The originals are needed while add-ons hide them, and may be needed by an
/// update that has not finished.
fn originals_are_unused(engine: &Inner, item: &ItemRecord) -> Result<bool> {
    let installation = &item.installation;
    let gave = installation.applied_build.map(|applied| items::given_build(engine, item, applied));
    let hidden = installation.base_build != installation.applied_build || installation.base_build != gave;
    Ok(!hidden && engine.db.checkpoints(item.id())?.is_empty())
}

/// `is_idle` tells whether no update of an item is running.
fn removal(
    engine: &Inner,
    items: &[ItemRecord],
    everything: bool,
    is_idle: impl Fn(CollectionId) -> bool,
) -> Result<Removal> {
    let (versions, copies, originals, downloads, transactions) = Default::default();
    let mut removal = Removal { versions, copies, originals, downloads, transactions, everything };
    for item in items {
        let versions = unwanted(engine, item)?;
        removal.copies.extend(copy::leftover(engine, item, &versions)?.map(|leftover| (item.id(), leftover)));
        removal.versions.extend(versions.into_iter().map(|build| (item.id(), build)));
        if originals_are_unused(engine, item)? {
            removal.originals.push(item.id());
        }
        if is_idle(item.id()) {
            removal.downloads.extend(update::waiting_downloads(engine, item.id())?);
        }
    }
    if everything {
        removal.transactions = stale_transactions(engine, &*engine.store()?)?;
    }
    Ok(removal)
}

impl Removal {
    fn temporary_owners(&self) -> Vec<Owner> {
        let transactions = self.transactions.iter().chain(&self.downloads);
        let mut owners: Vec<Owner> = transactions.map(|id| Owner::Transaction(*id)).collect();
        if self.everything {
            owners.push(Owner::Cache);
        }
        owners
    }

    fn freed(&self, store: &ChunkStore) -> Result<Freed> {
        // While the store is being tidied or moved, which can take minutes,
        // what the versions take is the best answer there is.
        let ctx = OpContext::detached();
        let needed: Vec<BlobRef> = self.copies.iter().flat_map(|(_, copy)| copy.needed.iter().copied()).collect();
        let by_releasing = |owners: &[Owner]| match store.collectable_bytes(owners, &needed, &ctx)? {
            Some(bytes) => Ok(bytes),
            None => store.freed_by_releasing(owners, &needed),
        };
        let mut owners = self.temporary_owners();
        // Includes what lost its owner earlier and was not collected yet.
        let leftovers = by_releasing(&owners)?;
        let already = owners.len();
        owners.extend(self.versions.iter().map(|&(collection, build)| Owner::Version { collection, build }));
        owners.extend(self.copies.iter().flat_map(|(_, copy)| &copy.owners));
        owners.extend(self.originals.iter().map(|id| Owner::ProfileOriginals(*id)));
        let total = if owners.len() == already { leftovers } else { by_releasing(&owners)? };
        Ok(Freed { total: total.max(leftovers), temporary: leftovers })
    }
}

/// What to tell the user. An update that is still downloading leaves nothing.
fn foreseen(engine: &Inner, items: &[ItemRecord], everything: bool) -> Result<Removal> {
    removal(engine, items, everything, |id| engine.jobs.active_for(id).is_none())
}

/// What a clean-up of everything would free now.
pub(super) fn reclaimable(engine: &Inner) -> Result<Freed> {
    foreseen(engine, &items::records(engine)?, true)?.freed(&*engine.store()?)
}

/// The names of the versions, with a date where a name alone does not say which
/// one is meant.
fn names(engine: &Inner, items: &[ItemRecord], versions: &Versions) -> Result<Vec<(String, String)>> {
    let mut labels = Vec::with_capacity(versions.len());
    for &(id, build) in versions {
        let label = versions::version_label(engine, id, build)?;
        labels.push((id, label));
    }
    let mut uses: HashMap<(CollectionId, &str), usize> = HashMap::new();
    for (id, label) in &labels {
        *uses.entry((*id, label.title())).or_default() += 1;
    }
    let item_names: HashMap<CollectionId, &str> =
        items.iter().map(|item| (item.id(), item.collection.name.as_str())).collect();
    let named = labels.iter().map(|(id, label)| {
        let title = label.title();
        let title = if uses[&(*id, title)] > 1 { format!("{title} ({})", label.date) } else { title.to_owned() };
        (item_names[id].to_owned(), title)
    });
    Ok(named.collect())
}

pub(crate) fn preview_cleanup(engine: &Inner, id: Option<CollectionId>) -> Result<CleanupPreview> {
    let items = scope(engine, id)?;
    let removal = foreseen(engine, &items, id.is_none())?;
    let freed = removal.freed(&*engine.store()?)?;
    // No version is lost with a file list that another one stands for.
    let mut lost = removal.versions.clone();
    for item in &items {
        let replaced = items::replaced(engine, item);
        lost.retain(|(id, build)| *id != item.id() || !replaced.contains(build));
    }
    let removed_versions = names(engine, &items, &lost)?;
    let removed_copies = items
        .iter()
        .filter(|item| removal.copies.iter().any(|(id, _)| *id == item.id()))
        .map(|item| item.collection.name.clone())
        .collect();
    let shown = Shown {
        copies: removal.copies.iter().map(|(id, _)| *id).collect(),
        versions: removal.versions.into_iter().collect(),
        downloads: removal.downloads.into_iter().collect(),
    };
    engine.keeping.previewed.0.lock().insert(id, shown);
    Ok(CleanupPreview { freed_bytes: freed.total, removed_versions, temporary_bytes: freed.temporary, removed_copies })
}

/// Removes what the last preview of this scope listed, as far as it still may
/// go. [`ErrorKind::NotPossible`] without a preview: nobody would have been
/// told what cannot be restored afterwards.
pub(crate) fn clean_up(engine: &Arc<Inner>, id: Option<CollectionId>) -> Result<JobId> {
    let items = scope(engine, id)?;
    let shown = engine.keeping.previewed.0.lock().get(&id).cloned();
    let shown = shown.ok_or_else(|| Error::new(ErrorKind::NotPossible, "look at what would be removed first"))?;
    let subject = match (id, items.first()) {
        (Some(_), Some(item)) => item.collection.name.clone(),
        _ => "All folders".to_owned(),
    };
    let mut spec = JobSpec::new(JobKind::CleanUp, subject);
    if let Some(id) = id {
        spec = spec.about(id);
    }
    // The same list as shown the first time.
    spec = spec.retry({
        let shown = shown.clone();
        move |engine| {
            engine.keeping.previewed.0.lock().insert(id, shown.clone());
            clean_up(engine, id)
        }
    });
    // No update of these folders may run meanwhile: it counts on what is kept.
    for item in &items {
        spec = spec.folder(item.root());
    }
    Ok(jobs::start(engine, spec, move |engine, job| {
        // While this waited, items may have been added or moved. This job does
        // not have their folders, so an update may be running there.
        let mut now = scope(engine, id)?;
        now.retain(|now| items.iter().any(|item| item.id() == now.id() && item.root() == now.root()));
        let mut removal = removal(engine, &now, id.is_none(), |_| true)?;
        removal.versions.retain(|version| shown.versions.contains(version));
        removal.downloads.retain(|download| shown.downloads.contains(download));
        removal.copies.retain(|(id, _)| shown.copies.contains(id));
        let store = engine.store()?;
        let _disk = job.disk()?;
        // From here on versions are gone, and "cancelled" would be untrue.
        job.set_cancellable(false);
        job.ctx.check()?;
        engine.keeping.previewed.0.lock().remove(&id);
        job.plan(vec![Step::one(1.0, Phase::CleaningUp)]);
        let before = store.total_bytes()?;
        for versions in removal.versions.chunk_by(|a, b| a.0 == b.0) {
            let builds: Vec<BuildId> = versions.iter().map(|version| version.1).collect();
            forget_unpinned(engine, versions[0].0, &builds)?;
        }
        for item in now.iter().filter(|item| removal.copies.iter().any(|(id, _)| *id == item.id())) {
            copy::give_up(engine, item, &store)?;
        }
        for &item in &removal.originals {
            store.release_owner(Owner::ProfileOriginals(item))?;
        }
        for &download in &removal.downloads {
            engine.db.remove_checkpoint(update::intent_id(download))?;
        }
        for owner in removal.temporary_owners() {
            store.release_owner(owner)?;
        }
        let collected = store.collect_garbage(false, &job.ctx);
        // Also after a failure: the versions are gone.
        engine.emit(Event::StorageChanged);
        let versions = removal.versions.iter().map(|version| version.0);
        let copies = removal.copies.iter().map(|copy| copy.0);
        let changed: HashSet<CollectionId> = versions.chain(copies).chain(removal.originals.iter().copied()).collect();
        for item in now.iter().map(ItemRecord::id) {
            match changed.contains(&item) {
                true => items::content_changed(engine, item),
                false => engine.emit(Event::ItemChanged(item)),
            }
            // There may be room now for a safety copy that did not fit.
            copy::recorded(engine, item);
        }
        let freed_bytes = match collected {
            Ok(report) => report.freed_bytes,
            // The app is closing. What is left goes after the next start.
            Err(Error::Cancelled) => before.saturating_sub(store.total_bytes()?),
            Err(error) => return Err(error),
        };
        Ok(JobOutcome::CleanedUp { freed_bytes })
    }))
}

/// Deletes the kept files of one version the user names, pinned or not. Its
/// description stays in the history.
pub(crate) fn remove_kept_version(engine: &Arc<Inner>, id: CollectionId, build: BuildId) -> Result<JobId> {
    let item = items::find(engine, id)?;
    check_removable(engine, &item, build)?;
    let spec = JobSpec::new(JobKind::CleanUp, &item.collection.name).about(id).folder(item.root());
    let spec = spec.retry(move |engine| remove_kept_version(engine, id, build));
    Ok(jobs::start(engine, spec, move |engine, job| {
        // An interrupted update may still need the version.
        update::settle_pending(engine, id, job)?;
        let item = items::find(engine, id)?;
        items::check_usable(engine, &item)?;
        check_removable(engine, &item, build)?;
        let store = engine.store()?;
        let _disk = job.disk()?;
        job.set_cancellable(false);
        job.ctx.check()?;
        job.plan(vec![Step::one(1.0, Phase::CleaningUp)]);
        let before = store.total_bytes()?;
        copy::before_removing(engine, &item, &store, build)?;
        engine.db.forget_kept_version(id, build)?;
        store.release_owner(Owner::Version { collection: id, build })?;
        // Previews may count on blocks that go now.
        update::drop_previews(engine, id);
        let collected = store.collect_garbage(false, &job.ctx);
        // Also after a failure: the version is gone.
        engine.emit(Event::StorageChanged);
        items::content_changed(engine, id);
        let freed_bytes = match collected {
            Ok(report) => report.freed_bytes,
            Err(Error::Cancelled) => before.saturating_sub(store.total_bytes()?),
            Err(error) => return Err(error),
        };
        Ok(JobOutcome::CleanedUp { freed_bytes })
    }))
}

/// The installed version is in the folder and cannot be removed here.
fn check_removable(engine: &Inner, item: &ItemRecord, build: BuildId) -> Result<()> {
    if item.installation.base_build == Some(build) {
        return Err(Error::new(ErrorKind::Busy, "this version is installed; install another one first"));
    }
    if engine.db.kept_versions(item.id())?.iter().any(|kept| kept.build == build) {
        return Ok(());
    }
    Err(Error::new(ErrorKind::NotFound, "this version is not kept on this device"))
}

/// Forgets cached file contents of folders that left the library.
fn prune_scan_cache(engine: &Inner) -> Result<()> {
    let Some(cache) = &engine.cache else { return Ok(()) };
    let roots: Vec<_> = items::records(engine)?.iter().map(|item| item.root().to_owned()).collect();
    // A drive that is not connected would be taken for a folder that left.
    if roots.iter().all(|root| root.is_dir()) {
        cache.prune(&roots)?;
    }
    Ok(())
}

/// Quietly drops stored blocks that no longer have an owner, and what stale
/// updates hold. Runs on the background thread: submit
/// [`crate::jobs::Task::FreeSpace`] after releasing owners.
pub(crate) fn free_space(engine: &Inner, ctx: &OpContext) -> Result<()> {
    // The cache only saves work, so failing to prune it changes nothing.
    if let Err(error) = prune_scan_cache(engine) {
        tracing::warn!(%error, "could not tidy the scan cache");
    }
    let store = engine.store()?;
    for transaction in stale_transactions(engine, &store)? {
        store.release_owner(Owner::Transaction(transaction))?;
    }
    let report = store.collect_garbage(false, ctx)?;
    if report.removed_chunks > 0 || report.freed_bytes > 0 {
        engine.emit(Event::StorageChanged);
    }
    Ok(())
}
