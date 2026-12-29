//! The job that makes a safety copy.
//!
//! It works in short turns. In each it takes the folder, unless anything else
//! wants it, reads for a moment and records what it has stored. In between the
//! item can be used like any other, and however the job ends, at most one turn
//! is done again.
//!
//! Every block is taken for what it is and not for what it should be, so files
//! that change meanwhile give nothing wrong, only no complete copy.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::MutexGuard;
use udm_api::{CopyBehind, Event, JobOutcome};
use udm_core::{
    BlobRef, BlobSink, BuildId, CollectionId, Error, ErrorKind, FileEntry, Manifest, Phase, Progress, Result,
    TransactionId,
};
use udm_platform::SafeRoot;
use udm_storage::{ChunkStore, Owner, OwnerSink, chunk_set};

use super::{Run, check_space, distinct, installed_list, is_complete, is_kept, share, size, slim};
use crate::items::{self, ItemRecord};
use crate::jobs::{self, DiskPermit, FolderHold, JobContext, Step, Task};
use crate::keeping::{cleanup, forget_unpinned};
use crate::{Inner, update, versions};

/// How long one turn takes.
const TURN: Duration = Duration::from_secs(1);
/// Between two turns, for work that only looks whether the folder is free.
const GAP: Duration = Duration::from_millis(20);
/// How long to wait before asking again for a folder that is in use.
const PATIENCE: Duration = Duration::from_millis(100);
/// How often a launcher that is updating is asked whether it has finished.
const LAUNCHER: Duration = Duration::from_secs(2);
/// How often a file that another program has locked is tried again.
const LOCKED: Duration =
    if cfg!(any(test, feature = "testing")) { Duration::from_millis(200) } else { Duration::from_secs(30) };
/// Blocks looked up at once. Others that write to the store wait that long.
const PART: usize = 1 << 16;

pub(super) fn run(
    engine: &Arc<Inner>,
    id: CollectionId,
    serial: u64,
    damaged: bool,
    job: &JobContext,
) -> Result<JobOutcome> {
    udm_platform::lower_priority();
    job.plan(vec![Step::one(1.0, Phase::KeepingHistory)]);
    job.set_pausable(true);
    let mut making = Making { engine, id, serial, damaged, job };
    loop {
        let made = making.make();
        let mut all = engine.keeping.copies.known.lock();
        let Some(known) = all.get_mut(&id) else { return Err(Error::Cancelled) };
        let Some(run) = known.run.as_mut().filter(|run| run.serial == serial) else { return Err(Error::Cancelled) };
        // Whatever went wrong may be because the version or the folder changed.
        let again = std::mem::take(&mut run.again) || matches!(made, Ok(None));
        if again && job.ctx.check().is_ok() {
            continue;
        }
        // In one step with the last look at `again`, so that nothing that is
        // recorded from here on is overlooked.
        known.behind = made.as_ref().err().map(|error| why(error, run));
        known.run = None;
        return made?.ok_or(Error::Cancelled);
    }
}

fn why(error: &Error, run: &Run) -> CopyBehind {
    match (error, error.kind()) {
        (Error::InsufficientSpace { needed, available }, _) => {
            CopyBehind::NotEnoughSpace { needed: *needed, free: *available }
        }
        // The drive said so itself.
        (_, ErrorKind::InsufficientSpace) => {
            CopyBehind::NotEnoughSpace { needed: run.total.saturating_sub(run.done), free: 0 }
        }
        (_, ErrorKind::SourceChanged) => CopyBehind::FolderChanged,
        (_, ErrorKind::Cancelled) => CopyBehind::NotMade,
        _ => CopyBehind::Failed,
    }
}

fn changed() -> Error {
    Error::new(ErrorKind::SourceChanged, "files changed before all of them could be copied")
}

struct Making<'a> {
    engine: &'a Arc<Inner>,
    id: CollectionId,
    serial: u64,
    damaged: bool,
    job: &'a JobContext,
}

/// Dropped in this order.
struct Turn<'a> {
    folder: FolderHold,
    _disk: DiskPermit<'a>,
    _turn: MutexGuard<'a, ()>,
}

/// What is left to be read.
struct Work<'a> {
    list: &'a Manifest,
    /// What the store did not have, sorted, and which of it has been put there.
    missing: Vec<BlobRef>,
    stored: Vec<bool>,
    left: u64,
    /// Files that have some of it, and the block to go on with in the first.
    files: VecDeque<usize>,
    block: usize,
    /// Files that another program does not let anybody read.
    locked: Vec<usize>,
}

impl<'a> Work<'a> {
    fn new(list: &'a Manifest, applied: &Manifest, missing: Vec<BlobRef>) -> Self {
        let (stored, left) = (vec![false; missing.len()], size(&missing));
        let mut work = Self { list, missing, stored, left, files: VecDeque::new(), block: 0, locked: Vec::new() };
        // Where an add-on has replaced a file, the original is in the store.
        let is_there = |file: &FileEntry| applied.file(&file.path).is_some_and(|there| there.hash == file.hash);
        let has_some = |file: &FileEntry| file.chunks.iter().any(|chunk| work.place(&as_blob(chunk)).is_some());
        let files = list.files.iter().enumerate().filter(|(_, file)| has_some(file) && is_there(file));
        work.files = files.map(|(at, _)| at).collect();
        work
    }

    /// Where a block is among those that are still missing.
    fn place(&self, blob: &BlobRef) -> Option<usize> {
        self.missing.binary_search(blob).ok().filter(|at| !self.stored[*at])
    }

    fn next_file(&mut self) {
        self.files.pop_front();
        self.block = 0;
    }
}

fn as_blob(chunk: &udm_core::ChunkRef) -> BlobRef {
    BlobRef { hash: chunk.hash, len: chunk.len }
}

impl<'a> Making<'a> {
    fn of_run<T>(&self, change: impl FnOnce(&mut Run) -> T) -> Result<T> {
        self.engine.keeping.copies.of_run(self.id, self.serial, change)
    }

    /// Waits while the job is paused. Fails once it is not wanted any more.
    fn check(&self) -> Result<()> {
        self.job.checkpoint()?;
        self.of_run(|_| ())
    }

    fn show(&self, waiting: Option<CopyBehind>) -> Result<()> {
        if self.of_run(|run| std::mem::replace(&mut run.waiting, waiting))? != waiting {
            self.engine.emit(Event::ItemChanged(self.id));
        }
        Ok(())
    }

    /// Lets some time pass, unless there is news. Whoever waited looks at
    /// everything anew, so the news is taken care of with that.
    fn wait(&self, how_long: Duration) -> Result<()> {
        let until = Instant::now() + how_long;
        loop {
            self.check()?;
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || self.of_run(|run| std::mem::take(&mut run.again))? {
                return Ok(());
            }
            thread::sleep(left.min(PATIENCE));
        }
    }

    /// Makes a copy of what is installed now. `None` if that is something else
    /// before it is finished.
    fn make(&mut self) -> Result<Option<JobOutcome>> {
        let (engine, id) = (self.engine, self.id);
        let item = items::lookup(engine, id)?.ok_or(Error::Cancelled)?;
        let copy = engine.db.safety_copy(id)?;
        if !copy.keep {
            return Err(Error::Cancelled);
        }
        let list = installed_list(engine, &item)?;
        let build = list.build_id();
        if !self.damaged && is_complete(&item, &copy) {
            return self.outcome(build).map(Some);
        }

        let store = engine.store()?;
        // What was gathered before a restart or a change of the folder is taken
        // over, and what is no longer needed of it given up.
        let by = copy.gathering.filter(|(of, _)| *of == build).map_or_else(TransactionId::new, |(_, by)| by);
        self.of_run(|run| run.gathering = Some(by))?;
        let sink = store.sink(Owner::Transaction(by));
        let missing = self.claim(&sink, &list)?;
        engine.db.gather_safety_copy(id, build, by)?;
        if copy.gathering.is_some_and(|(_, before)| before != by) {
            engine.jobs.background.submit(Task::FreeSpace);
        }

        let applied = items::applied(engine, &item)?.unwrap_or_else(|| list.clone());
        let work = Work::new(&list, &applied, missing);
        check_space(work.left, engine.keeping.copies.free_space(&store)?)?;
        self.of_run(|run| (run.done, run.total) = (0, work.left))?;
        engine.emit(Event::ItemChanged(id));
        if !self.read_all(&item, work, &store, &sink)? {
            return Ok(None);
        }
        drop(sink);

        let present = chunk_set(&list);
        // The others have relied on the copy that was there until now, if on
        // any, and from now on rely on this one.
        for kept in engine.db.kept_versions(id)?.iter().filter(|kept| kept.build != build) {
            let Some(_turn) = self.turn(&item)? else { return Ok(None) };
            if is_kept(engine, id, kept.build)? {
                share(engine, &item, &store, kept.build, &present)?;
            }
        }
        let Some(turn) = self.turn(&item)? else { return Ok(None) };
        // Again after a crash, which may have come in the middle of it.
        let before = copy.copied.or(copy.before).filter(|before| *before != build);
        if let Some(before) = before
            && is_kept(engine, id, before)?
        {
            engine.db.retire_safety_copy(id)?;
            slim(engine, &item, &store, before, &present)?;
        }
        if !engine.db.finish_safety_copy(id, build)? {
            // Turned off, or installed over at this moment.
            return Ok(None);
        }
        self.damaged = false;
        self.of_run(|run| run.gathering = None)?;
        if before.is_some()
            && let Err(error) = self.apply_retention()
        {
            tracing::warn!(%error, "older versions stay until the next time");
        }
        drop(turn);
        engine.emit(Event::StorageChanged);
        self.outcome(build).map(Some)
    }

    fn outcome(&self, build: BuildId) -> Result<JobOutcome> {
        Ok(JobOutcome::CopyKept(versions::version_label(self.engine, self.id, build)?))
    }

    /// Another version has come into the folder without this app, which is when
    /// the item's setting says how many of the earlier ones stay.
    fn apply_retention(&self) -> Result<()> {
        let (engine, id) = (self.engine, self.id);
        let unwanted = cleanup::unwanted(engine, &items::find(engine, id)?)?;
        if !unwanted.is_empty() {
            forget_unpinned(engine, id, &unwanted)?;
            // They may count on what goes now.
            update::drop_previews(engine, id);
            items::content_changed(engine, id);
        }
        engine.jobs.background.submit(Task::FreeSpace);
        Ok(())
    }

    /// Takes what is stored of the list and gives the rest, sorted.
    fn claim(&self, sink: &OwnerSink, list: &Manifest) -> Result<Vec<BlobRef>> {
        let mut blobs = distinct(list);
        let mut missing = 0;
        let mut from = 0;
        // At least once: also a version without content needs an owner.
        while from < blobs.len() || from == 0 {
            self.check()?;
            let to = (from + PART).min(blobs.len());
            let lacking = sink.claim(&blobs[from..to])?;
            blobs[missing..missing + lacking.len()].copy_from_slice(&lacking);
            missing += lacking.len();
            from += PART;
        }
        blobs.truncate(missing);
        blobs.shrink_to_fit();
        Ok(blobs)
    }

    /// The folder and the disk for a moment, once nothing else wants them and no
    /// launcher is changing the folder. `None` if another version is installed
    /// by then.
    fn turn(&self, item: &ItemRecord) -> Result<Option<Turn<'a>>> {
        let (engine, job) = (self.engine, self.job);
        loop {
            self.check()?;
            if udm_integrations::steam::is_updating(item.root()) {
                self.show(Some(CopyBehind::LauncherUpdating))?;
                self.wait(LAUNCHER)?;
                continue;
            }
            let Some(turn) = engine.keeping.copies.turn.try_lock() else {
                thread::sleep(PATIENCE);
                continue;
            };
            // First the disk: whoever waits for that while holding the folder
            // would keep others from it.
            let disk = job.disk()?;
            let Some(folder) = jobs::hold(engine, item.root()) else {
                drop((disk, turn));
                thread::sleep(PATIENCE);
                continue;
            };
            let now = items::lookup(engine, self.id)?.ok_or(Error::Cancelled)?;
            let state = |item: &ItemRecord| {
                let installation = &item.installation;
                (installation.base_build, installation.applied_build, installation.chunking)
            };
            if state(&now) != state(item) || now.root() != item.root() {
                return Ok(None);
            }
            if items::needs_recovery(engine, item) {
                // The next thing that is recorded starts the copy again.
                return Err(Error::Cancelled);
            }
            return Ok(Some(Turn { folder, _disk: disk, _turn: turn }));
        }
    }

    /// Puts everything that is missing into the store. False if another version
    /// was installed before all of it was read.
    fn read_all(&self, item: &ItemRecord, mut work: Work, store: &ChunkStore, sink: &OwnerSink) -> Result<bool> {
        let mut buffer = Vec::new();
        while work.left > 0 {
            if work.files.is_empty() {
                if work.locked.is_empty() {
                    // Neither the folder nor the store has it.
                    return Err(changed());
                }
                self.show(Some(CopyBehind::FileInUse))?;
                self.wait(LOCKED)?;
                work.files.extend(work.locked.drain(..));
            }
            let Some(turn) = self.turn(item)? else { return Ok(false) };
            check_space(work.left, self.engine.keeping.copies.free_space(store)?)?;
            let read = self.read(item, &mut work, sink, &turn, &mut buffer);
            // Saving takes no folder.
            let Turn { folder, _disk, _turn } = turn;
            drop(folder);
            // What was read stays, whatever happens next.
            sink.flush()?;
            read?;
            drop((_disk, _turn));
            thread::sleep(GAP);
        }
        self.show(None)?;
        Ok(true)
    }

    /// One turn. Whatever ends it, `work` says where to go on.
    fn read(
        &self,
        item: &ItemRecord,
        work: &mut Work,
        sink: &OwnerSink,
        turn: &Turn,
        buffer: &mut Vec<u8>,
    ) -> Result<()> {
        let folder = SafeRoot::open(item.root())?;
        let give_way = turn.folder.context();
        let until = Instant::now() + TURN;
        'files: while let Some(&at) = work.files.front() {
            let list = work.list;
            let entry = &list.files[at];
            let mut file = None;
            for (block, (offset, chunk)) in entry.located_chunks().enumerate().skip(work.block) {
                let blob = as_blob(&chunk);
                let Some(place) = work.place(&blob) else { continue };
                work.block = block;
                self.job.ctx.check()?;
                let stop = give_way.check().is_err() || self.job.pause.is_paused() || Instant::now() >= until;
                if stop || self.of_run(|_| ()).is_err() {
                    return Ok(());
                }
                let read = udm_platform::in_background(|| {
                    let file = match &mut file {
                        Some(file) => file,
                        none => none.insert(folder.open_file(&entry.path)?),
                    };
                    read_at(file, offset, blob.len, buffer)
                        .map_err(Error::io("could not read", folder.native(&entry.path)))
                });
                match read {
                    Ok(true) => {}
                    Ok(false) => return Err(changed()),
                    Err(error) if error.kind() == ErrorKind::NotFound => return Err(changed()),
                    // By a game that is running, for example. The others first.
                    Err(error) if error.kind() == ErrorKind::FileInUse => {
                        work.locked.push(at);
                        work.next_file();
                        continue 'files;
                    }
                    Err(error) => return Err(error),
                }
                match sink.put(&blob, buffer) {
                    // Something else is in its place.
                    Err(Error::HashMismatch { .. }) => return Err(changed()),
                    put => put?,
                }
                work.stored[place] = true;
                work.left -= u64::from(blob.len);
                self.progress(&blob)?;
            }
            work.next_file();
        }
        Ok(())
    }

    fn progress(&self, blob: &BlobRef) -> Result<()> {
        let mut progress = Progress::new(Phase::KeepingHistory);
        let waited = self.of_run(|run| {
            run.done += u64::from(blob.len);
            progress.done_bytes = run.done;
            progress.total_bytes = Some(run.total);
            run.waiting.is_some()
        })?;
        if waited {
            self.show(None)?;
        }
        self.job.ctx.report(progress);
        Ok(())
    }
}

/// False if the file has become shorter.
fn read_at(file: &mut File, offset: u64, len: u32, buffer: &mut Vec<u8>) -> io::Result<bool> {
    buffer.resize(len as usize, 0);
    match file.seek(SeekFrom::Start(offset)).and_then(|_| file.read_exact(buffer)) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        read => read.map(|()| true),
    }
}
