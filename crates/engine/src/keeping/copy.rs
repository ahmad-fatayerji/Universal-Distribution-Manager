//! The safety copy: everything of the installed version, stored so that it can
//! be gone back to after another program changes the folder.
//!
//! It is a kept version like any other. While it is made, its blocks belong to
//! a transaction of its own, so that nothing partial is ever listed or promised
//! and a restart goes on where it stopped. Versions kept from before get their
//! own hold on what they found in the folder first: that is what a change from
//! outside takes away.
//!
//! The job does not take the folder. It holds it for one file at a time and
//! steps back when anything else wants it, so the item stays usable.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use udm_api::{CopyBehind, CopyNeeds, CopyState, Event, JobId, JobKind, JobOutcome};
use udm_core::{
    BlobRef, BlobSink, BuildId, CollectionId, ContentHash, Error, ErrorKind, Hasher, Manifest, Phase, Progress,
    RelPath, Result, TransactionId, chunk_reader,
};
use udm_platform::SafeRoot;
use udm_storage::retention::decide;
use udm_storage::{ChunkStore, Owner, OwnerSink, SafetyCopy};
use udm_transactions::space_needed;

use super::{blocks, candidates, forget_unpinned};
use crate::items::{self, ItemRecord, OnDisk, observe};
use crate::jobs::{self, FolderHold, JobContext, JobSpec, Step, Task};
use crate::{Inner, versions};

/// How long to wait before asking again for a folder that is in use.
const PATIENCE: Duration = Duration::from_millis(100);
/// How often a launcher that is updating is asked whether it has finished, and
/// how long its answer is believed while files are read.
const LAUNCHER: Duration = Duration::from_secs(2);

/// The copy that a job is working on.
struct Run {
    serial: u64,
    job: Option<JobId>,
    /// Something was recorded since the job began to look.
    again: bool,
    done: u64,
    total: u64,
    waiting_for_launcher: bool,
}

#[derive(Default)]
pub(crate) struct State {
    running: Mutex<HashMap<CollectionId, Run>>,
    /// Why the last attempt did not finish.
    behind: Mutex<HashMap<CollectionId, CopyBehind>>,
    serial: AtomicU64,
    /// Stands in for the free space on the drive of the store.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) free_space: Mutex<Option<u64>>,
}

/// The transaction that holds the parts of an unfinished copy.
fn transaction(id: CollectionId, build: BuildId) -> TransactionId {
    let mut hasher = Hasher::with_domain("udm safety copy");
    hasher.update(id.0.as_bytes()).update(&build.0);
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hasher.finish().0[..16]);
    TransactionId(uuid::Uuid::from_bytes(bytes))
}

/// What copies may be holding: of each installed version, whether the copy is on
/// or was turned off halfway, which only *Free up space* ends.
pub(crate) fn transactions(engine: &Inner) -> Result<HashSet<TransactionId>> {
    let mut found = HashSet::new();
    for item in items::records(engine)? {
        let Some(build) = item.installation.base_build else { continue };
        let partial = transaction(item.id(), build);
        // Where it is off, only what is there already, so that nothing changes
        // for items that never had a copy.
        if engine.db.safety_copy(item.id())?.keep || engine.store()?.transactions()?.contains(&partial) {
            found.insert(partial);
        }
    }
    Ok(found)
}

/// What a copy that was turned off halfway holds.
pub(super) fn abandoned(engine: &Inner, item: &ItemRecord) -> Result<Option<TransactionId>> {
    let Some(build) = item.installation.base_build else { return Ok(None) };
    if engine.db.safety_copy(item.id())?.keep {
        return Ok(None);
    }
    let partial = transaction(item.id(), build);
    Ok(engine.store()?.transactions()?.contains(&partial).then_some(partial))
}

/// The installed version, if it is held in full only because of a copy that has
/// been turned off.
pub(super) fn unwanted(engine: &Inner, item: &ItemRecord) -> Result<Option<BuildId>> {
    let copy = engine.db.safety_copy(item.id())?;
    let current = item.installation.base_build;
    if copy.keep || current.is_none() || copy.copied != current {
        return Ok(None);
    }
    let kept = engine.db.kept_versions(item.id())?;
    Ok(current.filter(|current| kept.iter().any(|kept| kept.build == *current && !kept.pinned)))
}

/// Removes what [`unwanted`] named.
pub(super) fn remove(engine: &Inner, id: CollectionId, build: BuildId) -> Result<()> {
    engine.db.batch(|| {
        let mut copy = engine.db.safety_copy(id)?;
        if !copy.keep && copy.copied == Some(build) {
            copy.copied = None;
            engine.db.set_safety_copy(id, copy)?;
            engine.db.forget_kept_version(id, build)?;
        }
        Ok(())
    })
}

/// The unique blocks of these lists that the store does not have.
fn lacking<'a>(store: &ChunkStore, lists: impl Iterator<Item = &'a Manifest>) -> Result<Vec<BlobRef>> {
    store.missing(lists.flat_map(blocks).collect())
}

fn size(blobs: &[BlobRef]) -> u64 {
    blobs.iter().map(|blob| u64::from(blob.len)).sum()
}

fn free_space(engine: &Inner, store: &ChunkStore) -> Result<u64> {
    #[cfg(any(test, feature = "testing"))]
    if let Some(free) = *engine.keeping.copies.free_space.lock() {
        return Ok(free);
    }
    udm_platform::free_space(&store.folder())
}

/// Refuses unless `bytes` in `files` fit, with the room to spare that an update
/// insists on.
fn check_space(engine: &Inner, store: &ChunkStore, bytes: u64, files: usize) -> Result<()> {
    if bytes == 0 {
        return Ok(());
    }
    let (needed, available) = (space_needed(bytes, files), free_space(engine, store)?);
    if available < needed { Err(Error::InsufficientSpace { needed, available }) } else { Ok(()) }
}

fn installed_list(engine: &Inner, item: &ItemRecord) -> Result<Arc<Manifest>> {
    items::base(engine, item)?.ok_or_else(|| Error::new(ErrorKind::NotPossible, "this folder has not been scanned yet"))
}

pub(crate) fn needs(engine: &Inner, id: CollectionId) -> Result<CopyNeeds> {
    let item = items::find(engine, id)?;
    let list = installed_list(engine, &item)?;
    let store = engine.store()?;
    let bytes = size(&lacking(&store, std::iter::once(&*list))?);
    Ok(CopyNeeds { bytes, free_bytes: free_space(engine, &store)?, folder: store.folder() })
}

pub(crate) fn set_keep(engine: &Arc<Inner>, id: CollectionId, keep: bool) -> Result<()> {
    let item = items::find(engine, id)?;
    let mut copy = engine.db.safety_copy(id)?;
    if keep && !copy.keep {
        let list = installed_list(engine, &item)?;
        let store = engine.store()?;
        check_space(engine, &store, size(&lacking(&store, std::iter::once(&*list))?), list.files.len())?;
    }
    copy.keep = keep;
    engine.db.set_safety_copy(id, copy)?;
    engine.keeping.copies.behind.lock().remove(&id);
    if keep {
        start(engine, id)?;
    } else {
        stop(engine, id)?;
    }
    engine.emit(Event::ItemChanged(id));
    Ok(())
}

/// Ends the job that copies an item, if one does.
pub(crate) fn stop(engine: &Arc<Inner>, id: CollectionId) -> Result<()> {
    let job = engine.keeping.copies.running.lock().remove(&id).and_then(|run| run.job);
    job.map_or(Ok(()), |job| jobs::cancel(engine, job))
}

/// Something was recorded about an item. May be called from anywhere.
pub(crate) fn recorded(engine: &Inner, id: CollectionId) {
    match engine.db.safety_copy(id) {
        Ok(copy) if copy.keep => engine.jobs.background.submit(Task::Copy(id)),
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "the safety copy of an item could not be looked up"),
    }
}

/// Goes on with every copy that is not complete.
pub(super) fn on_open(engine: &Arc<Inner>) -> Result<()> {
    for item in items::records(engine)? {
        start(engine, item.id())?;
    }
    Ok(())
}

fn is_complete(engine: &Inner, item: &ItemRecord, copy: SafetyCopy) -> Result<bool> {
    let current = item.installation.base_build;
    Ok(copy.copied == current && engine.db.kept_versions(item.id())?.iter().any(|k| Some(k.build) == current))
}

/// Takes the entry of a job away when the job ends, however it ends.
struct Ending {
    engine: Arc<Inner>,
    id: CollectionId,
    serial: u64,
}

impl Drop for Ending {
    fn drop(&mut self) {
        let mut running = self.engine.keeping.copies.running.lock();
        if running.get(&self.id).is_some_and(|run| run.serial == self.serial) {
            running.remove(&self.id);
        }
        drop(running);
        self.engine.emit(Event::ItemChanged(self.id));
    }
}

/// Starts the job that makes or completes the copy of an item, if it is on and
/// there is something to do.
pub(crate) fn start(engine: &Arc<Inner>, id: CollectionId) -> Result<()> {
    let Some(item) = items::lookup(engine, id)? else { return Ok(()) };
    let copy = engine.db.safety_copy(id)?;
    if !copy.keep || item.installation.base_build.is_none() {
        return Ok(());
    }
    let serial = engine.keeping.copies.serial.fetch_add(1, Ordering::Relaxed);
    {
        let mut running = engine.keeping.copies.running.lock();
        if let Some(run) = running.get_mut(&id) {
            run.again = true;
            return Ok(());
        }
        if is_complete(engine, &item, copy)? {
            return Ok(());
        }
        let run = Run { serial, job: None, again: false, done: 0, total: 0, waiting_for_launcher: false };
        running.insert(id, run);
    }
    let ending = Ending { engine: engine.clone(), id, serial };
    let spec = JobSpec::new(JobKind::KeepCopy, &item.collection.name).about(id);
    let spec = spec.retry(move |engine| {
        start(engine, id)?;
        let job = engine.keeping.copies.running.lock().get(&id).and_then(|run| run.job);
        job.ok_or_else(|| Error::new(ErrorKind::NotPossible, "there is nothing to copy"))
    });
    let job = jobs::start(engine, spec, move |engine, job| {
        let _ending = ending;
        run(engine, id, job)
    });
    if let Some(run) = engine.keeping.copies.running.lock().get_mut(&id).filter(|run| run.serial == serial) {
        run.job = Some(job);
    }
    Ok(())
}

fn change_run(engine: &Inner, id: CollectionId, change: impl FnOnce(&mut Run)) {
    if let Some(run) = engine.keeping.copies.running.lock().get_mut(&id) {
        change(run);
    }
}

fn run(engine: &Arc<Inner>, id: CollectionId, job: &JobContext) -> Result<JobOutcome> {
    udm_platform::run_in_background();
    job.plan(vec![Step::one(1.0, Phase::KeepingHistory)]);
    job.set_pausable(true);
    let result = loop {
        change_run(engine, id, |run| run.again = false);
        let made = make(engine, id, job);
        let again = engine.keeping.copies.running.lock().get(&id).is_some_and(|run| run.again);
        // Whatever went wrong may be because the folder or the version changed.
        if !again || job.ctx.check().is_err() {
            break made;
        }
    };
    let behind = match &result {
        Ok(_) => None,
        Err(Error::InsufficientSpace { needed, available }) => {
            Some(CopyBehind::NotEnoughSpace { needed: *needed, free: *available })
        }
        Err(error) => Some(match error.kind() {
            ErrorKind::SourceChanged => CopyBehind::FolderChanged,
            ErrorKind::Cancelled => CopyBehind::NotMade,
            _ => CopyBehind::Failed,
        }),
    };
    let mut known = engine.keeping.copies.behind.lock();
    match behind {
        Some(why) => known.insert(id, why),
        None => known.remove(&id),
    };
    drop(known);
    result
}

/// One pass over what is installed now.
fn make(engine: &Arc<Inner>, id: CollectionId, job: &JobContext) -> Result<JobOutcome> {
    let mut reading = Reading { engine, job, id, launcher_asked: None };
    // Not while an update of the folder is being installed or written down.
    let hold = reading.folder(&items::find(engine, id)?)?;
    let item = items::find(engine, id)?;
    items::check_usable(engine, &item)?;
    let list = installed_list(engine, &item)?;
    let build = list.build_id();
    let applied = items::applied(engine, &item)?.unwrap_or_else(|| list.clone());
    drop(hold);

    let store = engine.store()?;
    let mut earlier = Vec::new();
    for kept in engine.db.kept_versions(id)? {
        if kept.build != build
            && let Some(list) = items::manifest(engine, &item, kept.build)?
        {
            earlier.push((kept.build, list));
        }
    }
    let lists = earlier.iter().map(|(_, list)| &**list).chain([&*list]);
    let missing = lacking(&store, lists)?;
    let files = list.files.len();
    let installed_missing = lacking(&store, std::iter::once(&*list))?;
    check_space(engine, &store, size(&installed_missing), files)?;
    change_run(engine, id, |run| (run.done, run.total) = (0, size(&missing)));
    engine.emit(Event::ItemChanged(id));

    // By content: an add-on can have put something else where a file was.
    let here: HashMap<ContentHash, &RelPath> = applied.files.iter().map(|file| (file.hash, &file.path)).collect();
    for (build, list) in &earlier {
        let owner = Owner::Version { collection: id, build: *build };
        let gathered = reading.gather(&store, &item, list, &here, owner);
        // Removed by the user meanwhile, alone or with the item.
        if !engine.db.kept_versions(id)?.iter().any(|kept| kept.build == *build) {
            store.release_owner(owner)?;
        }
        gathered?;
    }
    let partial = transaction(id, build);
    reading.gather(&store, &item, &list, &here, Owner::Transaction(partial))?;

    let _hold = reading.folder(&item)?;
    let now = items::find(engine, id)?;
    let copy = engine.db.safety_copy(id)?;
    if !copy.keep {
        return Err(Error::Cancelled);
    }
    if now.installation.base_build != Some(build) || !store.missing(blocks(&list).collect())?.is_empty() {
        // What was read is not all of it: the files changed on the way.
        let message = "files changed before all of them could be copied";
        return Err(Error::new(ErrorKind::SourceChanged, message));
    }
    let owner = Owner::Version { collection: id, build };
    store.set_owner_blobs(owner, &blocks(&list).collect::<Vec<_>>())?;
    let noted = engine.db.batch(|| {
        let pinned = engine.db.kept_versions(id)?.iter().any(|kept| kept.build == build && kept.pinned);
        engine.db.keep_version(id, build, pinned)?;
        engine.db.set_safety_copy(id, SafetyCopy { keep: true, copied: Some(build) })
    });
    if noted.is_err() {
        // The item was removed at this moment.
        store.release_owner(owner)?;
    }
    noted?;
    store.release_owner(Owner::Transaction(partial))?;

    // A copy of a new state: now that it is complete, the item's setting says
    // how many of the earlier ones stay, and always the one before.
    if let Some(before) = copy.copied.filter(|before| *before != build) {
        let candidates = candidates(engine, &now, Some(build), &[before])?;
        forget_unpinned(engine, id, &decide(now.collection.retention, &candidates).remove)?;
        engine.jobs.background.submit(Task::FreeSpace);
    }
    engine.emit(Event::StorageChanged);
    items::content_changed(engine, id);
    Ok(JobOutcome::CopyKept(versions::version_label(engine, id, build)?))
}

struct Reading<'a> {
    engine: &'a Arc<Inner>,
    job: &'a JobContext,
    id: CollectionId,
    launcher_asked: Option<Instant>,
}

impl Reading<'_> {
    fn launcher_is_updating(&mut self, item: &ItemRecord) -> bool {
        if self.launcher_asked.is_some_and(|asked| asked.elapsed() < LAUNCHER) {
            return false;
        }
        let updating = udm_integrations::steam::is_updating(item.root());
        self.launcher_asked = (!updating).then(Instant::now);
        updating
    }

    /// The folder, once nothing else wants it and no launcher is changing it.
    fn folder(&mut self, item: &ItemRecord) -> Result<FolderHold> {
        loop {
            self.job.checkpoint()?;
            let updating = self.launcher_is_updating(item);
            let mut told = false;
            change_run(self.engine, self.id, |run| {
                told = run.waiting_for_launcher != updating;
                run.waiting_for_launcher = updating;
            });
            if told {
                self.engine.emit(Event::ItemChanged(self.id));
            }
            if updating {
                thread::sleep(PATIENCE);
                self.launcher_asked = None;
                continue;
            }
            if let Some(hold) = jobs::hold(self.engine, item.root()) {
                return Ok(hold);
            }
            thread::sleep(PATIENCE);
        }
    }

    /// Makes `owner` hold what is stored of `list` and puts into the store, for
    /// it, what the folder has of the rest. Every block is taken by
    /// what it is, so a file that changed gives nothing wrong, only less.
    fn gather(
        &mut self,
        store: &Arc<ChunkStore>,
        item: &ItemRecord,
        list: &Manifest,
        here: &HashMap<ContentHash, &RelPath>,
        owner: Owner,
    ) -> Result<()> {
        let stored = blocks(list).collect::<Vec<_>>();
        let mut missing: HashSet<BlobRef> = store.add_stored_blobs(owner, &stored)?.into_iter().collect();
        let sink = store.sink(owner);
        if missing.is_empty() {
            return Ok(());
        }
        for file in &list.files {
            let wanted = |missing: &HashSet<BlobRef>| {
                let chunks = file.chunks.iter().map(|chunk| BlobRef { hash: chunk.hash, len: chunk.len });
                chunks.filter(|blob| missing.contains(blob)).collect::<Vec<_>>()
            };
            let Some(path) = here.get(&file.hash) else { continue };
            loop {
                let bytes = size(&wanted(&missing));
                if bytes == 0 {
                    break;
                }
                let hold = self.folder(item)?;
                check_space(self.engine, store, bytes, 1)?;
                let disk = self.job.disk()?;
                let read = self.read(item, path, list, &hold, &mut missing, &sink);
                drop(disk);
                // What was read stays, whatever happens next.
                sink.flush()?;
                match read {
                    // Stepped aside for somebody, or paused.
                    Err(Error::Cancelled) => self.job.ctx.check()?,
                    // Gone or held by another program: that much stays missing.
                    Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::FileInUse) => break,
                    Err(error) => return Err(error),
                    Ok(()) => break,
                }
            }
        }
        Ok(())
    }

    fn read(
        &mut self,
        item: &ItemRecord,
        path: &RelPath,
        list: &Manifest,
        hold: &FolderHold,
        missing: &mut HashSet<BlobRef>,
        sink: &OwnerSink,
    ) -> Result<()> {
        let folder = SafeRoot::open(item.root())?;
        let unreadable = Error::io("could not read", folder.native(path));
        let give_way = hold.context();
        chunk_reader(folder.open_file(path)?, list.chunking, unreadable, |chunk, bytes| {
            self.job.ctx.check()?;
            give_way.check()?;
            if self.job.pause.is_paused() || self.launcher_is_updating(item) {
                return Err(Error::Cancelled);
            }
            let blob = BlobRef { hash: chunk.hash, len: chunk.len };
            if missing.remove(&blob) {
                sink.put(&blob, bytes)?;
                let mut progress = Progress::new(Phase::KeepingHistory);
                change_run(self.engine, self.id, |run| {
                    run.done += u64::from(blob.len);
                    progress.done_bytes = run.done;
                    progress.total_bytes = Some(run.total);
                });
                self.job.ctx.report(progress);
            }
            Ok(())
        })
    }
}

/// The newest version of which every block was stored because of this copy and
/// that is still kept.
fn newest_complete(engine: &Inner, item: &ItemRecord, copy: SafetyCopy) -> Result<Option<BuildId>> {
    let kept = engine.db.kept_versions(item.id())?;
    Ok(copy.copied.filter(|copied| kept.iter().any(|kept| kept.build == *copied)))
}

pub(crate) fn state(engine: &Inner, item: &ItemRecord) -> Result<CopyState> {
    let id = item.id();
    let copy = engine.db.safety_copy(id)?;
    if !copy.keep {
        return Ok(CopyState::Off);
    }
    let complete = newest_complete(engine, item, copy)?;
    let complete = complete.map(|build| versions::version_label(engine, id, build)).transpose()?;
    let running =
        engine.keeping.copies.running.lock().get(&id).map(|run| (run.waiting_for_launcher, run.done, run.total));
    Ok(match running {
        Some((true, ..)) => CopyState::Behind { complete, why: CopyBehind::LauncherUpdating },
        Some((false, done_bytes, total_bytes)) => CopyState::Making { done_bytes, total_bytes, complete },
        None => match complete {
            Some(label) if is_complete(engine, item, copy)? => match observe::on_disk(engine, item) {
                OnDisk::Installed => CopyState::Complete(label),
                OnDisk::Changed(_) => CopyState::Behind { complete: Some(label), why: CopyBehind::FolderChanged },
            },
            complete => {
                let unmade = match observe::on_disk(engine, item) {
                    OnDisk::Installed => CopyBehind::NotMade,
                    OnDisk::Changed(_) => CopyBehind::FolderChanged,
                };
                let why = engine.keeping.copies.behind.lock().get(&id).copied().unwrap_or(unmade);
                CopyState::Behind { complete, why }
            }
        },
    })
}
