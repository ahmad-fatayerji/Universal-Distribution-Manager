//! The safety copy: everything of the installed version, stored so that it can
//! be gone back to after another program changes the folder.
//!
//! It is a kept version like any other, only that it owns all of its blocks and
//! not just those that the folder lacks. While it is being made they belong to a
//! transaction of its own, so that nothing partial is ever listed or promised
//! and a restart goes on where it stopped ([`making`]). At any time one version
//! is held like that: the one before gives up what the new one holds.
//!
//! The other kept versions rely on the folder, and so on the copy of what was
//! in it. Whoever gives up a copy, or records that the folder changed, therefore
//! lets them take over what they need first ([`share`]).

mod making;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;
use udm_api::{CopyBehind, CopyNeeds, CopyState, Event, JobId, JobKind};
use udm_core::{BlobRef, BuildId, CollectionId, ContentHash, Error, ErrorKind, Manifest, Result, TransactionId};
use udm_storage::{ChunkStore, Owner, SafetyCopy, chunk_set};
use udm_transactions::space_needed;

use super::{blocks, kept_lists};
use crate::items::{self, ItemRecord, OnDisk, observe};
use crate::jobs::{self, JobSpec, Task};
use crate::{Inner, versions};

/// What is known about a copy besides what the database says.
#[derive(Default)]
struct Known {
    run: Option<Run>,
    /// Something was recorded, and nobody has looked yet what that asks for.
    due: bool,
    /// Whether all of a finished copy is still there is looked up once after
    /// each start: somebody may have deleted files of the store.
    unverified: bool,
    /// Why there is nothing going on although the copy is not finished.
    behind: Option<CopyBehind>,
}

/// The job that is working on a copy.
#[derive(Default)]
struct Run {
    serial: u64,
    job: Option<JobId>,
    /// Something was recorded since the job began to look.
    again: bool,
    /// Owns what the job stores, also before the database says so.
    gathering: Option<TransactionId>,
    done: u64,
    total: u64,
    waiting: Option<CopyBehind>,
}

#[derive(Default)]
pub(crate) struct State {
    /// A leaf in the order of locks.
    known: Mutex<HashMap<CollectionId, Known>>,
    serial: AtomicU64,
    /// Whoever reads a folder. Two at a time would only slow each other down,
    /// and take the disk from what the user asked for.
    turn: Mutex<()>,
    /// Stands in for the free space on the drive of the store.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) free_space: Mutex<Option<u64>>,
}

impl State {
    /// Changes the run with this serial. [`Error::Cancelled`] when another one
    /// has taken its place, or none is wanted any more.
    fn of_run<T>(&self, id: CollectionId, serial: u64, change: impl FnOnce(&mut Run) -> T) -> Result<T> {
        let mut known = self.known.lock();
        let run = known.get_mut(&id).and_then(|known| known.run.as_mut()).filter(|run| run.serial == serial);
        run.map(change).ok_or(Error::Cancelled)
    }

    /// On the drive of the store.
    fn free_space(&self, store: &ChunkStore) -> Result<u64> {
        #[cfg(any(test, feature = "testing"))]
        if let Some(free) = *self.free_space.lock() {
            return Ok(free);
        }
        udm_platform::free_space(&store.folder())
    }
}

/// What copies hold in the store that is not a kept version yet: also of those
/// that were turned off halfway, which only *Free up space* ends.
pub(crate) fn transactions(engine: &Inner) -> Result<HashSet<TransactionId>> {
    let known = engine.keeping.copies.known.lock();
    let mut found: HashSet<_> = known.values().filter_map(|known| known.run.as_ref()?.gathering).collect();
    // Without the lock: a run gives up its transaction only after the database
    // has learnt of it.
    drop(known);
    found.extend(engine.db.gathering_copies()?);
    Ok(found)
}

/// The store, unless its drive is not there.
fn reachable(engine: &Inner) -> Option<Arc<ChunkStore>> {
    engine.store().ok().filter(|store| store.folder().is_dir())
}

/// The blocks of a list, each once, in the order of the index.
fn distinct(list: &Manifest) -> Vec<BlobRef> {
    let mut blobs: Vec<BlobRef> = blocks(list).collect();
    blobs.sort_unstable();
    blobs.dedup();
    blobs
}

fn size(blobs: &[BlobRef]) -> u64 {
    blobs.iter().map(|blob| u64::from(blob.len)).sum()
}

/// Refuses unless `bytes` fit, with the room to spare that an update insists on.
fn check_space(bytes: u64, available: u64) -> Result<()> {
    let needed = space_needed(bytes, 0);
    if bytes > 0 && available < needed { Err(Error::InsufficientSpace { needed, available }) } else { Ok(()) }
}

fn installed_list(engine: &Inner, item: &ItemRecord) -> Result<Arc<Manifest>> {
    items::base(engine, item)?.ok_or_else(|| Error::new(ErrorKind::NotPossible, "this folder has not been scanned yet"))
}

/// Whether this version is listed as kept.
fn is_kept(engine: &Inner, id: CollectionId, build: BuildId) -> Result<bool> {
    Ok(engine.db.kept_versions(id)?.iter().any(|kept| kept.build == build))
}

fn is_complete(item: &ItemRecord, copy: &SafetyCopy) -> bool {
    copy.copied.is_some() && copy.copied == item.installation.base_build
}

pub(crate) fn needs(engine: &Inner, id: CollectionId) -> Result<CopyNeeds> {
    let list = installed_list(engine, &items::find(engine, id)?)?;
    let store = engine.store()?;
    let bytes = size(&store.missing(distinct(&list))?);
    Ok(CopyNeeds { bytes, free_bytes: engine.keeping.copies.free_space(&store)?, folder: store.folder() })
}

pub(crate) fn set_keep(engine: &Arc<Inner>, id: CollectionId, keep: bool) -> Result<()> {
    items::find(engine, id)?;
    if keep && !engine.db.safety_copy(id)?.keep {
        let needs = needs(engine, id)?;
        check_space(needs.bytes, needs.free_bytes)?;
    }
    engine.db.set_keep_copy(id, keep)?;
    if keep {
        start(engine, id)?;
    } else {
        stop(engine, id);
    }
    engine.emit(Event::ItemChanged(id));
    Ok(())
}

/// Ends the job that works on the copy of an item, if one does.
pub(crate) fn stop(engine: &Arc<Inner>, id: CollectionId) {
    let known = engine.keeping.copies.known.lock().remove(&id);
    if let Some(job) = known.and_then(|known| known.run?.job) {
        cancel(engine, job);
    }
}

fn cancel(engine: &Arc<Inner>, job: JobId) {
    if let Err(error) = jobs::cancel(engine, job) {
        // It ends by itself, because its run is no longer known.
        tracing::debug!(%error, "a job that makes a safety copy could not be cancelled");
    }
}

/// Something about an item was recorded, or there may be room now for what did
/// not fit. May be called from anywhere.
pub(crate) fn recorded(engine: &Inner, id: CollectionId) {
    match engine.db.safety_copy(id) {
        Ok(copy) if copy.keep => {
            engine.keeping.copies.known.lock().entry(id).or_default().due = true;
            engine.jobs.background.submit(Task::Copy(id));
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "the safety copy of an item could not be looked up"),
    }
}

/// The folder was read and holds what is recorded. A copy may have come upon
/// files that were being replaced, and nobody else has seen a difference.
pub(crate) fn found_unchanged(engine: &Inner, id: CollectionId) {
    let is_concerned = |known: &Known| known.run.is_some() || known.behind == Some(CopyBehind::FolderChanged);
    if engine.keeping.copies.known.lock().get(&id).is_some_and(is_concerned) {
        recorded(engine, id);
    }
}

/// Goes on with every copy that is not finished, and looks whether the others
/// are still whole.
pub(crate) fn look_at_all(engine: &Inner) -> Result<()> {
    for item in items::records(engine)? {
        if engine.db.safety_copy(item.id())?.keep {
            engine.keeping.copies.known.lock().entry(item.id()).or_default().unverified = true;
            engine.jobs.background.submit(Task::Copy(item.id()));
        }
    }
    Ok(())
}

/// What there is to do for a copy.
enum Todo {
    Nothing,
    /// Something is in the way. It is looked at again when the item is shown.
    Later(CopyBehind),
    Make {
        subject: String,
        /// It was finished, but the store has lost some of it.
        damaged: bool,
    },
}

fn todo(engine: &Arc<Inner>, id: CollectionId, verify: bool) -> Result<Todo> {
    let Some(item) = items::lookup(engine, id)? else { return Ok(Todo::Nothing) };
    let copy = engine.db.safety_copy(id)?;
    if !copy.keep || item.installation.base_build.is_none() {
        return Ok(Todo::Nothing);
    }
    let Some(store) = reachable(engine) else { return Ok(Todo::Later(CopyBehind::NotConnected)) };
    let complete = is_complete(&item, &copy);
    let damaged = complete && verify && !store.missing(distinct(&*installed_list(engine, &item)?))?.is_empty();
    if complete && !damaged {
        return Ok(Todo::Nothing);
    }
    if !item.is_present() {
        return Ok(Todo::Later(CopyBehind::NotConnected));
    }
    if items::waits_for_decision(engine, &item) {
        return Ok(Todo::Later(CopyBehind::NotMade));
    }
    Ok(Todo::Make { subject: item.collection.name, damaged })
}

/// Takes the entry of a job away when the job ends without having done so.
struct Ending {
    engine: Arc<Inner>,
    id: CollectionId,
    serial: u64,
}

impl Drop for Ending {
    fn drop(&mut self) {
        if let Some(known) = self.engine.keeping.copies.known.lock().get_mut(&self.id) {
            known.run.take_if(|run| run.serial == self.serial);
        }
        self.engine.emit(Event::ItemChanged(self.id));
    }
}

/// Starts the job that makes or finishes the copy of an item, if it is on and
/// there is something to do. One that is running looks again before it ends.
pub(crate) fn start(engine: &Arc<Inner>, id: CollectionId) -> Result<()> {
    let copies = &engine.keeping.copies;
    let verify = copies.known.lock().get_mut(&id).is_some_and(|known| std::mem::take(&mut known.unverified));
    let todo = todo(engine, id, verify);
    let serial = copies.serial.fetch_add(1, Ordering::Relaxed);
    {
        let mut all = copies.known.lock();
        let known = all.entry(id).or_default();
        known.due = false;
        if let Some(run) = &mut known.run {
            run.again = true;
            return Ok(());
        }
        known.behind = match &todo {
            Ok(Todo::Nothing | Todo::Make { .. }) => None,
            Ok(Todo::Later(why)) => Some(*why),
            Err(_) => Some(CopyBehind::Failed),
        };
        if let Ok(Todo::Make { .. }) = &todo {
            known.run = Some(Run { serial, ..Run::default() });
        }
    }
    let Todo::Make { subject, damaged } = todo? else {
        engine.emit(Event::ItemChanged(id));
        return Ok(());
    };
    let ending = Ending { engine: engine.clone(), id, serial };
    let spec = JobSpec::new(JobKind::KeepCopy, subject).about(id).retry(move |engine| {
        engine.store()?;
        start(engine, id)?;
        let known = engine.keeping.copies.known.lock();
        let job = known.get(&id).and_then(|known| known.run.as_ref()?.job);
        job.ok_or_else(|| Error::new(ErrorKind::NotPossible, "there is nothing to copy"))
    });
    let job = jobs::start(engine, spec, move |engine, job| {
        let _ending = ending;
        making::run(engine, id, serial, damaged, job)
    });
    if copies.of_run(id, serial, |run| run.job = Some(job)).is_err() {
        // Turned off at this moment, by somebody who could not know the job.
        // One that has ended already takes no notice.
        cancel(engine, job);
    }
    Ok(())
}

/// A kept version takes over from the store what is not in `present`, the
/// blocks that it can rely on from now on. What it owns already stays. For
/// whoever has the folder.
fn share(
    engine: &Inner,
    item: &ItemRecord,
    store: &ChunkStore,
    build: BuildId,
    present: &HashSet<ContentHash>,
) -> Result<()> {
    let Some(list) = items::manifest(engine, item, build)? else { return Ok(()) };
    let owner = Owner::Version { collection: item.id(), build };
    store.add_stored_blobs(owner, &outside(&list, present)).map(drop)
}

/// The same for all of them, or all but one that is going.
fn share_all(
    engine: &Inner,
    item: &ItemRecord,
    store: &ChunkStore,
    except: Option<BuildId>,
    present: &HashSet<ContentHash>,
) -> Result<()> {
    for kept in engine.db.kept_versions(item.id())?.iter().filter(|kept| Some(kept.build) != except) {
        share(engine, item, store, kept.build, present)?;
    }
    Ok(())
}

/// The folder of an item is about to be recorded as holding `found`, because
/// another program has changed it. What it had before is in the copy, if there
/// is one, on which the kept versions cannot rely for ever.
pub(super) fn before_recording(engine: &Inner, item: &ItemRecord, found: &Manifest) -> Result<()> {
    let copy = engine.db.safety_copy(item.id())?;
    if copy.copied.is_none() && copy.gathering.is_none() {
        return Ok(());
    }
    // What the folder holds must be recorded also while the drive with the
    // store is away. Then it is done when the next copy is finished.
    let Some(store) = reachable(engine) else { return Ok(()) };
    share_all(engine, item, &store, None, &chunk_set(found))
}

/// A kept version is about to be removed by itself. If it is the one that is
/// held in full, the others may rely on it.
pub(super) fn before_removing(engine: &Inner, item: &ItemRecord, store: &ChunkStore, build: BuildId) -> Result<()> {
    if engine.db.safety_copy(item.id())?.copied != Some(build) {
        return Ok(());
    }
    let present = match items::applied(engine, item)?.filter(|_| is_unchanged(engine, item)) {
        Some(applied) => chunk_set(&applied),
        // Not known for certain, so they take all that they can get.
        None => HashSet::new(),
    };
    share_all(engine, item, store, Some(build), &present)
}

/// The blocks of a list that are not in `present`.
fn outside(list: &Manifest, present: &HashSet<ContentHash>) -> Vec<BlobRef> {
    blocks(list).filter(|blob| !present.contains(&blob.hash)).collect()
}

/// A version that was held in full, and has been retired as the copy, becomes
/// one like the others: it gives up what is in `present`.
fn slim(
    engine: &Inner,
    item: &ItemRecord,
    store: &ChunkStore,
    build: BuildId,
    present: &HashSet<ContentHash>,
) -> Result<()> {
    let Some(list) = items::manifest(engine, item, build)? else { return Ok(()) };
    let owner = Owner::Version { collection: item.id(), build };
    let mut needed = outside(&list, present);
    let missing: HashSet<BlobRef> = store.missing(needed.clone())?.into_iter().collect();
    needed.retain(|blob| !missing.contains(blob));
    store.set_owner_blobs(owner, &needed)
}

/// What a copy that is turned off still takes and *Free up space* ends.
pub(super) struct Leftover {
    pub owners: Vec<Owner>,
    /// What other versions need of it.
    pub needed: Vec<BlobRef>,
}

/// Whether the folder still holds what was recorded, so that kept versions can
/// rely on it.
fn is_unchanged(engine: &Inner, item: &ItemRecord) -> bool {
    item.is_present() && observe::on_disk(engine, item) == OnDisk::Installed
}

/// `None` if there is nothing. `dropped` versions are going anyway.
pub(super) fn leftover(engine: &Inner, item: &ItemRecord, dropped: &[BuildId]) -> Result<Option<Leftover>> {
    let copy = engine.db.safety_copy(item.id())?;
    if copy.keep {
        return Ok(None);
    }
    let mut found = Leftover { owners: Vec::new(), needed: Vec::new() };
    found.owners.extend(copy.gathering.map(|(_, by)| Owner::Transaction(by)));
    if let Some(copied) = copy.copied.filter(|copied| !dropped.contains(copied)) {
        let owner = Owner::Version { collection: item.id(), build: copied };
        let unchanged = is_unchanged(engine, item);
        if item.installation.base_build == Some(copied) {
            found.owners.push(owner);
            for other in kept_lists(engine, item)?.filter(|_| !unchanged) {
                let (other, list) = other?;
                if other.build != copied && !dropped.contains(&other.build) {
                    found.needed.extend(blocks(&list));
                }
            }
        } else if let Some(applied) = items::applied(engine, item)?.filter(|_| unchanged)
            && let Some(list) = items::manifest(engine, item, copied)?
        {
            found.owners.push(owner);
            found.needed = outside(&list, &chunk_set(&applied));
        }
    }
    Ok(Some(found).filter(|found| !found.owners.is_empty()))
}

/// Gives up what [`leftover`] named. For whoever has the folder.
pub(super) fn give_up(engine: &Inner, item: &ItemRecord, store: &ChunkStore) -> Result<()> {
    let id = item.id();
    let copy = engine.db.safety_copy(id)?;
    let unchanged = is_unchanged(engine, item);
    let mut finished = true;
    if let Some(copied) = copy.copied {
        if item.installation.base_build == Some(copied) {
            before_removing(engine, item, store, copied)?;
        } else if let Some(applied) = items::applied(engine, item)?.filter(|_| unchanged) {
            let present = chunk_set(&applied);
            share_all(engine, item, store, Some(copied), &present)?;
            engine.db.retire_safety_copy(id)?;
            slim(engine, item, store, copied, &present)?;
        } else {
            // It may be all there is of that version. Not before the change of
            // the folder has been recorded.
            finished = false;
        }
    }
    engine.db.forget_safety_copy(id, finished)
}

pub(crate) fn state(engine: &Inner, item: &ItemRecord) -> Result<CopyState> {
    let id = item.id();
    let copy = engine.db.safety_copy(id)?;
    if !copy.keep {
        return Ok(CopyState::Off);
    }
    let store = reachable(engine);
    // The newest version that was stored in full and can be gone back to.
    let complete = match copy.copied.filter(|_| store.is_some()) {
        Some(copied) => Some(versions::version_label(engine, id, copied)?),
        None => None,
    };
    let is_complete = is_complete(item, &copy);
    let (running, due, behind) = match engine.keeping.copies.known.lock().get(&id) {
        Some(known) => (known.run.as_ref().map(|run| (run.waiting, run.done, run.total)), known.due, known.behind),
        None => (None, false, None),
    };
    if let Some((waiting, done_bytes, total_bytes)) = running {
        return Ok(match waiting {
            Some(why) => CopyState::Behind { complete, why },
            None => CopyState::Making { done_bytes, total_bytes, complete },
        });
    }
    let unchanged = observe::on_disk(engine, item) == OnDisk::Installed;
    let why = if store.is_none() {
        CopyBehind::NotConnected
    } else if is_complete {
        match complete {
            Some(label) if unchanged => return Ok(CopyState::Complete(label)),
            _ => CopyBehind::FolderChanged,
        }
    } else if due {
        return Ok(CopyState::Making { done_bytes: 0, total_bytes: 0, complete });
    } else {
        if behind == Some(CopyBehind::NotConnected) && item.is_present() {
            // The drive is back.
            engine.jobs.background.submit(Task::Copy(id));
        }
        behind.unwrap_or(if unchanged { CopyBehind::NotMade } else { CopyBehind::FolderChanged })
    };
    Ok(CopyState::Behind { complete, why })
}
