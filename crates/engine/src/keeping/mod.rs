//! Which versions are kept, who owns the stored blocks, clean-up and the storage
//! overview.
//!
//! A kept version is its file list, the blocks that the installed files happen
//! to have, and all others, which the chunk store holds for it. Whatever takes
//! blocks out of a folder must therefore first save those that any kept version
//! needs: [`history_sink`] during an update, [`before_recording`] when an item's
//! file list changes without one.
//!
//! **When versions go.** An update applies the item's policy when it is settled.
//! Changing the policy or unpinning deletes nothing: what is no longer asked for
//! goes with the next update, or when the user frees up space and has seen which
//! versions that removes ([`cleanup`]).
//!
//! The installed version, pinned versions, add-ons and the original files behind
//! enabled add-ons are never removed here. Those originals are stored whole, also
//! where another file in the folder has the same content: a program may write
//! over that one at any time, and switching the add-on off must still work.
//!
//! With a safety copy ([`copy`]) the installed version is held in full as well,
//! and the one that it replaced stays whatever the policy says.

mod cleanup;
pub(crate) mod copy;
mod overview;
mod relocate;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::HashSet;
use std::sync::Arc;

use udm_api::Event;
use udm_core::{
    BlobRef, BlobSink, BlobSource, BuildId, CollectionId, ContentHash, Error, ErrorKind, FileEntry, Manifest,
    OpContext, Result, TransactionId,
};
use udm_manifest::FolderBlobs;
use udm_storage::retention::{Candidate, RetentionPolicy, cost_order, decide};
use udm_storage::{KeptVersion, Owner, OwnerSink, chunk_set};

use crate::differences::Differences;
use crate::items::{self, ItemRecord, retention_from_api};
use crate::jobs::{self, Task};
use crate::{Inner, versions};

pub(crate) use cleanup::{clean_up, free_space, preview_cleanup, remove_kept_version};
pub(crate) use overview::storage_overview;
pub(crate) use relocate::{history_folders, is_moving_to, move_history};

#[derive(Default)]
pub(crate) struct State {
    /// What the user was last shown, so that a clean-up removes nothing else.
    previewed: cleanup::Previewed,
    destination: relocate::Destination,
    pub(crate) copies: copy::State,
}

/// Runs while the engine opens, after `update::on_open`. A failure is logged
/// and does not keep the app from opening.
pub(crate) fn on_open(engine: &Arc<Inner>) -> Result<()> {
    relocate::follow_store(engine)?;
    // What a crash or an interrupted clean-up left.
    if engine.config.background {
        engine.jobs.background.submit(Task::FreeSpace);
    }
    copy::look_at_all(engine)
}

/// Changes what happens after the next update and what clean-up suggests.
/// Nothing is deleted by it: a stricter policy takes effect on the versions
/// that are kept already only when the user frees up space or installs another
/// version.
pub(crate) fn set_retention(engine: &Inner, id: CollectionId, policy: udm_api::RetentionPolicy) -> Result<()> {
    items::change_collection(engine, id, |collection| collection.retention = retention_from_api(policy))?;
    engine.emit(Event::ItemChanged(id));
    Ok(())
}

/// A pinned version stays whatever the policy says, also the installed one once
/// this app replaces it. That the installed one survives another program
/// replacing files takes a safety copy.
pub(crate) fn set_version_pinned(engine: &Arc<Inner>, id: CollectionId, build: BuildId, pinned: bool) -> Result<()> {
    let item = items::find(engine, id)?;
    // An update that is replacing the installed version has already decided
    // whether to save it. To pin it now would be a promise that nobody keeps.
    let _hold = if pinned && item.installation.base_build == Some(build) {
        items::check_usable(engine, &item)?;
        let busy = || Error::new(ErrorKind::Busy, "another task is working on this folder");
        Some(jobs::take_over(engine, item.root()).ok_or_else(busy)?)
    } else {
        None
    };
    if pinned && versions::is_lost(engine, &item, build) {
        return Err(Error::new(ErrorKind::NotPossible, "files of this version are gone, so it cannot be kept"));
    }
    engine.db.batch(|| {
        let current = items::find(engine, id)?.installation.base_build == Some(build);
        // What a safety copy holds of the installed version is not the pin's.
        let copied = engine.db.safety_copy(id)?.copied == Some(build);
        let kept = engine.db.kept_versions(id)?.iter().any(|kept| kept.build == build);
        match (kept || current, pinned) {
            (true, false) if current && !copied => engine.db.forget_kept_version(id, build),
            (true, _) => engine.db.keep_version(id, build, pinned),
            (false, true) => Err(Error::new(ErrorKind::NotPossible, "this version is not kept on this device")),
            (false, false) => Ok(()),
        }
    })?;
    engine.emit(Event::ItemChanged(id));
    Ok(())
}

/// An update that is about to run.
pub(crate) struct Change<'a> {
    /// The item as it is before.
    pub item: &'a ItemRecord,
    pub transaction: TransactionId,
    /// The version without add-ons afterwards.
    pub new_base: &'a Manifest,
    /// What the files will be.
    pub new_applied: &'a Manifest,
    /// The new version with what its add-ons give.
    pub new_gave: &'a Manifest,
    /// The installed version is to be kept.
    pub keep_previous: bool,
}

fn blocks(manifest: &Manifest) -> impl Iterator<Item = BlobRef> {
    let chunks = manifest.files.iter().flat_map(|file| &file.chunks);
    chunks.map(|chunk| BlobRef { hash: chunk.hash, len: chunk.len })
}

/// The files of `base` that add-ons, which `gave` this, replace or remove.
pub(crate) fn hidden_originals<'a>(base: &'a Manifest, gave: &'a Manifest) -> Vec<&'a FileEntry> {
    Differences::between(base, gave).sides().filter_map(|(original, _)| original).collect()
}

/// Every block of [`hidden_originals`], each once.
pub(crate) fn original_blocks(base: &Manifest, gave: &Manifest) -> Vec<BlobRef> {
    let mut seen = HashSet::new();
    let chunks = hidden_originals(base, gave).into_iter().flat_map(|file| &file.chunks);
    let blocks = chunks.map(|chunk| BlobRef { hash: chunk.hash, len: chunk.len });
    blocks.filter(|blob| seen.insert(blob.hash)).collect()
}

/// The kept versions with their file lists, one at a time: all together could
/// fill the memory. As an update goes through them several times, those that fit
/// stay loaded. One whose list is lost cannot be restored any more, so nothing
/// needs to be saved for it.
fn kept_lists<'a>(
    engine: &'a Inner,
    item: &'a ItemRecord,
) -> Result<impl Iterator<Item = Result<(KeptVersion, Arc<Manifest>)>> + 'a> {
    let kept = engine.db.kept_versions(item.id())?;
    Ok(kept.into_iter().filter_map(|kept| match items::manifest(engine, item, kept.build) {
        Ok(Some(list)) => Some(Ok((kept, list))),
        Ok(None) => {
            tracing::warn!(build = %kept.build, "the file list of a kept version is missing");
            None
        }
        Err(error) => Some(Err(error)),
    }))
}

/// The content of a folder, to ask which blocks of a version it has.
struct InFolder {
    chunks: HashSet<ContentHash>,
    files: HashSet<ContentHash>,
}

impl InFolder {
    fn new(applied: &Manifest) -> Self {
        let files = applied.files.iter().map(|file| file.hash).collect();
        Self { chunks: chunk_set(applied), files }
    }

    /// The blocks of `list` that the folder does not have. A file that both have
    /// is not looked at any closer: that is most of them, and another list can be
    /// cut into other blocks. Blocks may be repeated.
    fn lacks<'a>(&'a self, list: &'a Manifest) -> impl Iterator<Item = BlobRef> + 'a {
        let files = list.files.iter().filter(|file| !self.files.contains(&file.hash));
        let blocks = files.flat_map(|file| &file.chunks).filter(|chunk| !self.chunks.contains(&chunk.hash));
        blocks.map(|chunk| BlobRef { hash: chunk.hash, len: chunk.len })
    }
}

/// What the store must hold after an update.
#[derive(Default)]
struct Needed {
    /// In any case: the files that add-ons replace, and other kept versions.
    always: HashSet<BlobRef>,
    /// In addition, to keep the version that is installed now.
    previous: HashSet<BlobRef>,
}

fn needed(engine: &Inner, change: &Change) -> Result<Needed> {
    let folder = InFolder::new(change.new_applied);
    let mut needed = Needed::default();
    let new_base = change.new_base.build_id();
    needed.always.extend(original_blocks(change.new_base, change.new_gave));
    let previous = change.item.installation.base_build.filter(|build| *build != new_base);
    for kept in kept_lists(engine, change.item)? {
        let (kept, list) = kept?;
        // The installed version may be listed as well. Unless it is pinned it
        // is up to the user whether it stays.
        if kept.build != new_base && (Some(kept.build) != previous || kept.pinned) {
            needed.always.extend(folder.lacks(&list));
        }
    }
    if previous.is_some()
        && let Some(list) = items::base(engine, change.item)?
    {
        needed.previous.extend(folder.lacks(&list).filter(|blob| !needed.always.contains(blob)));
    }
    Ok(needed)
}

/// Extra space an update takes in the chunk store, for a preview.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ExtraSpace {
    /// Original files behind add-ons, and blocks other kept versions need.
    pub always: u64,
    /// In addition, if the installed version is kept.
    pub if_kept: u64,
}

/// Ignores `change.keep_previous` and tells both.
pub(crate) fn extra_space(engine: &Inner, change: &Change) -> Result<ExtraSpace> {
    let needed = needed(engine, change)?;
    let store = engine.store()?;
    let new = |blocks: HashSet<BlobRef>| -> Result<u64> {
        Ok(store.missing(blocks.into_iter().collect())?.iter().map(|blob| u64::from(blob.len)).sum())
    };
    Ok(ExtraSpace { always: new(needed.always)?, if_kept: new(needed.previous)? })
}

/// Takes what an update removes from a folder and passes on what is needed.
struct HistorySink {
    needed: HashSet<BlobRef>,
    store: OwnerSink,
}

impl BlobSink for HistorySink {
    fn put(&self, blob: &BlobRef, bytes: &[u8]) -> Result<()> {
        if self.needed.contains(blob) { self.store.put(blob, bytes) } else { Ok(()) }
    }

    fn flush(&self) -> Result<()> {
        self.store.flush()
    }
}

/// The history for `udm_transactions::apply` and `resume`. It keeps a
/// disappearing block if it belongs to the version to be kept, to a version
/// that is already kept or to the files that add-ons replace. The blocks belong
/// to `Owner::Transaction` until [`settle`].
///
/// `None` when nothing in the folder could be needed.
pub(crate) fn history_sink(engine: &Inner, change: &Change) -> Result<Option<Arc<dyn BlobSink>>> {
    let Needed { mut always, previous } = needed(engine, change)?;
    if change.keep_previous {
        always.extend(previous);
    }
    if always.is_empty() {
        return Ok(None);
    }
    let store = engine.store()?.sink(Owner::Transaction(change.transaction));
    Ok(Some(Arc::new(HistorySink { needed: always, store })))
}

/// After the new state is recorded: hands the blocks of the transaction to the
/// versions and original files that need them, applies retention and releases
/// the transaction. Until this has succeeded the update's intent must stay, or
/// a crash would leave blocks that nobody claims.
///
/// Repeating it is harmless. `keep_previous` is the user's choice for this one
/// update and outranks the policy. `folder` is what the files are now, on which
/// kept versions can rely: what is recorded is not always there, because a
/// program may have written over it. Returns whether `previous` can be restored.
pub(crate) fn settle(
    engine: &Inner,
    id: CollectionId,
    transaction: TransactionId,
    previous: Option<BuildId>,
    keep_previous: bool,
    folder: &Manifest,
) -> Result<bool> {
    let item = items::find(engine, id)?;
    let (Some(base), Some(gave)) = (items::base(engine, &item)?, items::given(engine, &item)?) else {
        return Err(Error::internal("an update was settled before its result was recorded"));
    };
    let store = engine.store()?;
    let folder = InFolder::new(folder);
    let current = base.build_id();
    let previous = previous.filter(|build| *build != current);

    // New owners first, so that at no moment a block is without one.
    let mut previous_kept = false;
    let mut listed = false;
    for kept in kept_lists(engine, &item)? {
        let (kept, list) = kept?;
        if kept.build == current {
            continue;
        }
        let is_previous = Some(kept.build) == previous;
        if is_previous && !keep_previous && !kept.pinned {
            engine.db.forget_kept_version(id, kept.build)?;
            continue;
        }
        // What it owns already stays, also where the folder has it again:
        // saving it a second time later would cost more than it does now.
        let needed: Vec<BlobRef> = folder.lacks(&list).collect();
        let missing = store.add_stored_blobs(Owner::Version { collection: id, build: kept.build }, &needed)?;
        if is_previous {
            (listed, previous_kept) = (true, missing.is_empty());
        }
    }
    if let Some(build) = previous.filter(|_| keep_previous && !listed)
        && let Some(list) = items::manifest(engine, &item, build)?
    {
        let needed: Vec<BlobRef> = folder.lacks(&list).collect();
        // Files the user had changed are gone for good, and a version that
        // could not be restored is not worth keeping.
        if store.missing(needed.clone())?.is_empty() {
            store.set_owner_blobs(Owner::Version { collection: id, build }, &needed)?;
            engine.db.keep_version(id, build, false)?;
            previous_kept = true;
        }
    }
    let originals = Owner::ProfileOriginals(id);
    let mut needed = original_blocks(&base, &gave);
    if needed.is_empty() {
        store.release_owner(originals)?;
    } else {
        let missing: HashSet<BlobRef> = store.missing(needed.clone())?.into_iter().collect();
        needed.retain(|blob| !missing.contains(blob));
        store.set_owner_blobs(originals, &needed)?;
        if !missing.is_empty() {
            tracing::warn!("some files behind the add-ons cannot be restored without a download");
        }
    }
    // The folder, or what was just set aside for its add-ons, has all of it.
    // Only a pinned version stays on the list, for when it is replaced. A
    // safety copy of it stays as well: the folder can change without this app.
    if engine.db.safety_copy(id)?.copied != Some(current) {
        if engine.db.kept_versions(id)?.iter().any(|kept| kept.build == current && kept.pinned) {
            store.release_owner(Owner::Version { collection: id, build: current })?;
        } else {
            engine.db.forget_kept_version(id, current)?;
        }
    }

    let protected: Vec<BuildId> = previous.filter(|_| keep_previous).into_iter().collect();
    let candidates = candidates(engine, &item, Some(current), &protected)?;
    let mut unwanted = decide(item.collection.retention, &candidates).remove;
    unwanted.extend(superseded(engine, &item)?);
    forget_unpinned(engine, id, &unwanted)?;
    store.release_owner(Owner::Transaction(transaction))?;
    engine.jobs.background.submit(Task::FreeSpace);
    engine.emit(Event::StorageChanged);
    // The versions that can be restored, and offered to others, are not those
    // from before.
    items::content_changed(engine, id);
    copy::recorded(engine, id);
    Ok(previous_kept)
}

/// Kept file lists that files were left out of since. The version they stood for
/// is kept under another one, and they can no longer come back.
fn superseded(engine: &Inner, item: &ItemRecord) -> Result<Vec<BuildId>> {
    let mut superseded = items::replaced(engine, item);
    if !superseded.is_empty() {
        let comes_back = items::can_come_back(engine, item);
        let kept = engine.db.kept_versions(item.id())?;
        superseded.retain(|build| Some(*build) != comes_back && kept.iter().any(|kept| kept.build == *build));
    }
    Ok(superseded)
}

/// The kept versions as retention sees them. `current` is the installed build;
/// `protected` ones stay as if they were pinned.
fn candidates(
    engine: &Inner,
    item: &ItemRecord,
    current: Option<BuildId>,
    protected: &[BuildId],
) -> Result<Vec<Candidate>> {
    let id = item.id();
    let mut candidates = Vec::new();
    let replaced = items::replaced(engine, item);
    for kept in engine.db.kept_versions(id)?.iter().filter(|kept| !replaced.contains(&kept.build)) {
        // One that a scan found was never installed by this app, but it was
        // here at that time.
        let scanned = engine.db.known_version(id, kept.build)?.and_then(|known| known.scanned);
        candidates.push(Candidate {
            build: kept.build,
            installed: kept.installed.max(scanned),
            pinned: kept.pinned || protected.contains(&kept.build),
            current: Some(kept.build) == current,
            bytes: 0,
        });
    }
    // Going back to the version that the installed one replaced is what a safety
    // copy is for. Until the installed one has been copied, that is the last one
    // that was.
    let copy = engine.db.safety_copy(id)?;
    let mut previous = copy.copied.filter(|copied| Some(*copied) != current).or(copy.before).filter(|_| copy.keep);
    if previous.is_some_and(|previous| replaced.contains(&previous)) {
        // Files were left out of the installed one since, so this is no other
        // version. The one that was here before it is.
        let others = candidates.iter().filter(|candidate| !candidate.current);
        previous = others.max_by_key(|candidate| candidate.installed).map(|candidate| candidate.build);
    }
    for candidate in candidates.iter_mut().filter(|candidate| Some(candidate.build) == previous) {
        candidate.pinned = true;
    }
    if matches!(item.collection.retention, RetentionPolicy::Budget { .. }) {
        cost_order(&mut candidates);
        let builds: Vec<BuildId> = candidates.iter().map(|candidate| candidate.build).collect();
        for (candidate, bytes) in candidates.iter_mut().zip(engine.store()?.added_bytes(id, &builds)?) {
            candidate.bytes = bytes;
        }
    }
    Ok(candidates)
}

/// Stops keeping these versions, except those that the user has pinned in the
/// meantime.
fn forget_unpinned(engine: &Inner, id: CollectionId, builds: &[BuildId]) -> Result<()> {
    engine.db.batch(|| {
        for kept in engine.db.kept_versions(id)? {
            if !kept.pinned && builds.contains(&kept.build) {
                engine.db.forget_kept_version(id, kept.build)?;
            }
        }
        Ok(())
    })
}

/// The file list of an item is about to change without an update: a scan found
/// other content or follows other rules. Files that are only no longer tracked
/// have not gone anywhere, so what kept versions relied on finding in them is
/// saved now. What other files had is saved only if there is a safety copy.
pub(crate) fn before_recording(
    engine: &Inner,
    item: &ItemRecord,
    installed: &Manifest,
    found: &Manifest,
    ctx: &OpContext,
) -> Result<()> {
    if engine.db.kept_versions(item.id())?.is_empty() {
        return Ok(());
    }
    copy::before_recording(engine, item, found)?;
    // A file that was changed no longer has its old blocks; what is left of
    // them was found by the scan.
    let untracked = installed.files.iter().filter(|file| found.file(&file.path).is_none()).cloned().collect();
    let untracked = Manifest::new(installed.chunking, untracked, Vec::new())?;
    let mut leaving = chunk_set(&untracked);
    blocks(found).for_each(|blob| _ = leaving.remove(&blob.hash));
    if leaving.is_empty() {
        return Ok(());
    }
    let folder = FolderBlobs::new(item.root(), Arc::new(untracked))?;
    for kept in kept_lists(engine, item)? {
        let (kept, list) = kept?;
        let mut sink = None;
        for blob in blocks(&list).filter(|blob| leaving.contains(&blob.hash)) {
            ctx.check()?;
            let bytes = match folder.read(&blob) {
                Ok(bytes) => bytes,
                // The file was removed.
                Err(error) if error.kind() == ErrorKind::MissingData => continue,
                Err(error) => return Err(error),
            };
            let sink = match &mut sink {
                Some(sink) => sink,
                // Opened only when needed: the scan of a folder that a launcher
                // updated must not depend on the drive with the kept versions.
                none => none.insert(engine.store()?.sink(Owner::Version { collection: item.id(), build: kept.build })),
            };
            sink.put(&blob, &bytes)?;
        }
        if let Some(sink) = sink {
            sink.flush()?;
            engine.emit(Event::StorageChanged);
        }
    }
    Ok(())
}
