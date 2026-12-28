//! Runs work on threads and tells the user about it.
//!
//! A job names the folders it reads or changes and has them to itself; jobs for
//! the same or nested folders run in the order they were started. Disk-heavy
//! phases additionally take one of a few [`JobContext::disk`] permits, which a
//! job gives back while it waits for the network.
//!
//! A finished job can be done again ([`retry`]) if whoever started it said how.
//!
//! Work the user does not see, such as comparing a folder, takes the folder
//! with [`hold`] and gives way as soon as a job wants it.

mod background;
mod disk;
mod history;
mod progress;
#[cfg(test)]
mod tests;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use udm_api::{Event, JobInfo, JobKind, JobOutcome, JobState, JobUpdate, PeerRef, explain};
use udm_core::{CancelToken, CollectionId, Error, ErrorKind, JobId, OpContext, Progress, Result};

pub(crate) use background::{Background, Task};
pub(crate) use disk::DiskPermit;
use progress::Live;
pub(crate) use progress::{Pause, PeerCount, Step};

use crate::items::paths::{self, PathKey};
use crate::{Inner, items, now_unix};

/// Finished jobs kept with their full outcome.
const FINISHED_KEPT: usize = 200;
/// Progress is announced this often at most.
const EVENT_INTERVAL: Duration = Duration::from_millis(100);
/// Quiet work stops at its next check, which is never far away.
const GIVE_WAY_PATIENCE: Duration = Duration::from_secs(10);

/// Starts the same work again, checked afresh, and returns the new job.
type Recipe = Arc<dyn Fn(&Arc<Inner>) -> Result<JobId> + Send + Sync>;

/// What a job is about.
pub(crate) struct JobSpec {
    kind: JobKind,
    subject: String,
    collection: Option<CollectionId>,
    person: Option<PeerRef>,
    folders: Vec<PathBuf>,
    transient: bool,
    retry: Option<Recipe>,
    update: Option<Box<JobUpdate>>,
}

impl JobSpec {
    /// `subject` is a name such as the item's, not a sentence.
    pub(crate) fn new(kind: JobKind, subject: impl Into<String>) -> Self {
        let subject = subject.into();
        Self {
            kind,
            subject,
            collection: None,
            person: None,
            folders: Vec::new(),
            transient: false,
            retry: None,
            update: None,
        }
    }

    /// Whom an upload sends to.
    pub(crate) fn to(mut self, person: PeerRef) -> Self {
        self.person = Some(person);
        self
    }

    /// The item it belongs to. Together with [`JobSpec::folder`] the item shows
    /// as busy; without a folder, as for an upload, it stays usable.
    pub(crate) fn about(mut self, collection: CollectionId) -> Self {
        self.collection = Some(collection);
        self
    }

    /// The job waits until nothing else uses this folder. Call once for each.
    pub(crate) fn folder(mut self, folder: &Path) -> Self {
        self.folders.push(folder.to_owned());
        self
    }

    /// How to do the work again. Call what started this job, so that the request
    /// is checked as it was then.
    pub(crate) fn retry(mut self, retry: impl Fn(&Arc<Inner>) -> Result<JobId> + Send + Sync + 'static) -> Self {
        self.retry = Some(Arc::new(retry));
        self
    }

    /// What an install was asked to do.
    pub(crate) fn installs(mut self, update: JobUpdate) -> Self {
        self.update = Some(Box::new(update));
        self
    }

    /// Leaves no trace: once it has ended it is neither listed nor in the
    /// history, and it does not keep the app from updating itself. For
    /// activity that comes and goes by itself, such as uploads.
    pub(crate) fn transient(mut self) -> Self {
        self.transient = true;
        self
    }
}

/// What the work of a job gets.
pub(crate) struct JobContext {
    id: JobId,
    /// Pass to every long operation: progress and cancellation.
    pub(crate) ctx: OpContext,
    pub(crate) pause: Pause,
    engine: Arc<Inner>,
    live: Arc<Mutex<Live>>,
}

impl JobContext {
    /// Call between steps of long loops: waits while paused, fails once
    /// cancelled.
    pub(crate) fn checkpoint(&self) -> Result<()> {
        self.pause.wait(&self.ctx)
    }

    /// Hold around work that keeps the disk busy, and drop it before waiting
    /// for anything else, a pause included. One at a time per job: two jobs
    /// that each wait for a second one would wait for ever.
    pub(crate) fn disk(&self) -> Result<DiskPermit<'_>> {
        self.engine.jobs.disk.take(self.id, &self.ctx, |waiting| {
            {
                let mut live = self.live.lock();
                (live.waiting, live.dirty) = (waiting, true);
            }
            self.engine.jobs.wake_ticker();
        })
    }

    /// Announces what the job consists of, for the progress of the whole.
    pub(crate) fn plan(&self, steps: Vec<Step>) {
        self.live.lock().plan(steps);
        self.engine.jobs.wake_ticker();
    }

    /// The work has come to the step with this number of the [`Self::plan`].
    pub(crate) fn step(&self, step: usize) {
        self.live.lock().step(step);
        self.engine.jobs.wake_ticker();
    }

    /// Whether pausing works in the current phase. Set it before a download and
    /// clear it afterwards.
    pub(crate) fn set_pausable(&self, pausable: bool) {
        {
            let mut live = self.live.lock();
            (live.pausable, live.dirty) = (pausable, true);
        }
        if !pausable {
            self.pause.set(false);
        }
        self.engine.jobs.wake_ticker();
    }

    /// Clear it for a phase that cannot be interrupted. The user interface then
    /// takes the button away; closing the app still asks the work to stop.
    pub(crate) fn set_cancellable(&self, cancellable: bool) {
        {
            let mut live = self.live.lock();
            (live.cancellable, live.dirty) = (cancellable, true);
        }
        self.engine.jobs.wake_ticker();
    }

    /// Another try could not help, although one that fails like this usually can.
    pub(crate) fn no_retry(&self) {
        let mut table = self.engine.jobs.table.lock();
        if let Some(job) = table.jobs.iter_mut().find(|job| job.info.id == self.id) {
            job.retry = None;
        }
    }

    /// Where to ask how many devices are sending to or receiving from us. Asked
    /// a few times a second while the job makes progress; must not block or use
    /// jobs.
    pub(crate) fn count_peers(&self, count: PeerCount) {
        self.live.lock().peers = Some(count);
    }
}

type Work = Box<dyn FnOnce(&Arc<Inner>, &JobContext) -> Result<JobOutcome> + Send>;

enum Stage {
    Queued(Work),
    Active(Option<JoinHandle<()>>),
    Finished,
}

struct Job {
    /// Without the live parts, which [`info`] adds.
    info: JobInfo,
    folders: Vec<PathKey>,
    transient: bool,
    stage: Stage,
    cancel: CancelToken,
    pause: Pause,
    live: Arc<Mutex<Live>>,
    retry: Option<Recipe>,
}

impl Job {
    fn is_finished(&self) -> bool {
        matches!(self.stage, Stage::Finished)
    }

    fn wants(&self, folder: &PathKey) -> bool {
        self.folders.iter().any(|wanted| wanted.overlaps(folder))
    }
}

/// A folder in use by something that is not a job, see [`hold`].
struct Held {
    id: u64,
    folder: PathKey,
    /// Asks the holder to stop.
    give_way: CancelToken,
}

#[derive(Default)]
struct Table {
    /// In the order they were started.
    jobs: Vec<Job>,
    held: Vec<Held>,
    next_hold: u64,
    /// Threads of finished jobs that may still be saying goodbye.
    ending: Vec<JoinHandle<()>>,
    closed: bool,
}

#[derive(Default)]
pub(crate) struct Jobs {
    table: Mutex<Table>,
    released: Condvar,
    disk: disk::DiskQueue,
    ticker: Mutex<Option<(SyncSender<()>, JoinHandle<()>)>>,
    stopping: AtomicBool,
    pub(crate) background: Background,
    /// The next job to report this phase dies there, as if the power went out.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) crash_in: Mutex<Option<udm_core::Phase>>,
}

impl Jobs {
    /// The job that is working on, or waiting to work on, an item's folder.
    pub(crate) fn active_for(&self, collection: CollectionId) -> Option<JobId> {
        let table = self.table.lock();
        let busy =
            |job: &&Job| !job.is_finished() && !job.folders.is_empty() && job.info.collection == Some(collection);
        table.jobs.iter().find(busy).map(|job| job.info.id)
    }

    /// Whether nothing but `except` and transient jobs is running or waiting.
    pub(crate) fn is_idle(&self, except: Option<JobId>) -> bool {
        self.table.lock().jobs.iter().all(|job| job.is_finished() || job.transient || Some(job.info.id) == except)
    }

    /// An item continues under another id.
    pub(crate) fn collection_renamed(&self, old: CollectionId, new: CollectionId) {
        let mut table = self.table.lock();
        for job in table.jobs.iter_mut().filter(|job| job.info.collection == Some(old)) {
            job.info.collection = Some(new);
        }
    }

    fn wake_ticker(&self) {
        if let Some((wake, _)) = self.ticker.lock().as_ref() {
            // Full means a wake-up is already on its way.
            let _ = wake.try_send(());
        }
    }
}

/// Loads the history and starts the threads that serve jobs.
pub(crate) fn open(engine: &Arc<Inner>) -> Result<()> {
    let history = engine.db.job_history()?;
    let restored = history.into_iter().rev().filter_map(history::restore).map(|info| Job {
        info,
        folders: Vec::new(),
        transient: false,
        stage: Stage::Finished,
        cancel: CancelToken::new(),
        pause: Pause::default(),
        live: Arc::new(Mutex::new(Live::new())),
        retry: None,
    });
    engine.jobs.table.lock().jobs.extend(restored);

    let (wake, woken) = sync_channel(1);
    let ticking = engine.clone();
    let ticker = thread::Builder::new()
        .name("udm-progress".into())
        .spawn(move || tick(&ticking, &woken))
        .map_err(Error::io("could not start a thread", ""))?;
    *engine.jobs.ticker.lock() = Some((wake, ticker));
    engine.jobs.background.start(engine)
}

/// Sends the newest progress of every job that has some, a few times a second.
fn tick(engine: &Inner, woken: &Receiver<()>) {
    while woken.recv().is_ok() && !engine.jobs.stopping.load(Ordering::Acquire) {
        let table = engine.jobs.table.lock();
        for job in table.jobs.iter().filter(|j| matches!(j.stage, Stage::Active(_))) {
            if std::mem::take(&mut job.live.lock().dirty) {
                engine.emit(Event::JobChanged(Box::new(info(job))));
            }
        }
        drop(table);
        thread::sleep(EVENT_INTERVAL);
    }
}

fn info(job: &Job) -> JobInfo {
    let mut info = job.info.clone();
    if job.is_finished() {
        return info;
    }
    let (mut progress, waiting, peers) = {
        let live = job.live.lock();
        info.can_pause = live.pausable;
        info.can_cancel = live.cancellable;
        (live.snapshot(), live.waiting && !live.reported, live.peers.clone())
    };
    // Asked without the lock, because whoever answers may be reporting.
    progress.peers = peers.map_or(0, |count| count());
    info.state = match &job.stage {
        Stage::Queued(_) => JobState::Queued,
        // Nothing has happened yet and nothing will until other jobs are done.
        Stage::Active(_) if waiting => JobState::Queued,
        Stage::Active(_) if job.pause.is_paused() => JobState::Paused(progress),
        _ => JobState::Running(progress),
    };
    info
}

/// Starts `work` as soon as its folders are free. After [`shutdown`] the job is
/// recorded as cancelled and never runs.
pub(crate) fn start(
    engine: &Arc<Inner>,
    spec: JobSpec,
    work: impl FnOnce(&Arc<Inner>, &JobContext) -> Result<JobOutcome> + Send + 'static,
) -> JobId {
    let folders = spec.folders.iter().map(|folder| paths::key(folder)).collect();
    let id = JobId::new();
    let job = Job {
        info: JobInfo {
            id,
            kind: spec.kind,
            subject: spec.subject,
            collection: spec.collection,
            person: spec.person,
            state: JobState::Queued,
            started: now_unix(),
            finished: None,
            can_pause: false,
            can_cancel: true,
            can_retry: false,
            update: spec.update,
        },
        folders,
        transient: spec.transient,
        stage: Stage::Queued(Box::new(work)),
        cancel: CancelToken::new(),
        pause: Pause::default(),
        live: Arc::new(Mutex::new(Live::new())),
        retry: spec.retry,
    };
    let mut table = engine.jobs.table.lock();
    let closed = table.closed;
    table.jobs.push(job);
    if closed {
        let last = table.jobs.len() - 1;
        finish_in(engine, &mut table.jobs[last], JobState::Cancelled);
    } else {
        table.ending.retain(|thread| !thread.is_finished());
        let job = &table.jobs[table.jobs.len() - 1];
        engine.emit(Event::JobChanged(Box::new(info(job))));
        schedule(engine, &mut table);
    }
    drop(table);
    if let Some(collection) = spec.collection {
        engine.emit(Event::ItemChanged(collection));
    }
    id
}

/// Starts every queued job whose folders are free and not wanted by a job that
/// has waited longer, and asks quiet work that is in the way to stop.
fn schedule(engine: &Arc<Inner>, table: &mut Table) {
    let Table { jobs, held, .. } = table;
    let active = jobs.iter().filter(|j| matches!(j.stage, Stage::Active(_)));
    let mut taken: Vec<PathKey> = active.flat_map(|job| job.folders.iter().cloned()).collect();
    for job in jobs {
        if !matches!(job.stage, Stage::Queued(_)) {
            continue;
        }
        let mut free = !taken.iter().any(|folder| job.wants(folder));
        for held in held.iter().filter(|held| job.wants(&held.folder)) {
            held.give_way.cancel();
            free = false;
        }
        taken.extend(job.folders.iter().cloned());
        if free {
            launch(engine, job);
        }
    }
}

fn launch(engine: &Arc<Inner>, job: &mut Job) {
    let Stage::Queued(work) = std::mem::replace(&mut job.stage, Stage::Active(None)) else { return };
    let (sink_engine, sink_live) = (engine.clone(), job.live.clone());
    let sink = move |progress: Progress| {
        #[cfg(any(test, feature = "testing"))]
        if sink_engine.jobs.crash_in.lock().take_if(|phase| *phase == progress.phase).is_some() {
            panic!("a crash, as asked for by the test");
        }
        let mut live = sink_live.lock();
        let announce = !live.dirty;
        live.reported = true;
        live.update(progress, Instant::now());
        drop(live);
        if announce {
            sink_engine.jobs.wake_ticker();
        }
    };
    let context = JobContext {
        id: job.info.id,
        ctx: OpContext::new(Arc::new(sink), job.cancel.clone()),
        pause: job.pause.clone(),
        engine: engine.clone(),
        live: job.live.clone(),
    };
    let collection = job.info.collection;
    let spawned = thread::Builder::new().name("udm-job".into()).spawn({
        let engine = engine.clone();
        move || run(&engine, &context, collection, work)
    });
    match spawned {
        Ok(thread) => {
            job.stage = Stage::Active(Some(thread));
            engine.emit(Event::JobChanged(Box::new(info(job))));
        }
        Err(error) => {
            let error = Error::io("could not start a thread", "")(error);
            finish_in(engine, job, JobState::Failed(explain::failure(&error)));
        }
    }
}

fn run(engine: &Arc<Inner>, context: &JobContext, collection: Option<CollectionId>, work: Work) {
    let result = catch_unwind(AssertUnwindSafe(|| {
        context.ctx.check()?;
        work(engine, context)
    }));
    let state = match result {
        Ok(Ok(outcome)) => JobState::Completed(outcome),
        // Whatever failed after a cancellation failed because of it.
        Ok(Err(error)) if error.kind() == ErrorKind::Cancelled || context.ctx.cancel.is_cancelled() => {
            JobState::Cancelled
        }
        Ok(Err(error)) => JobState::Failed(explain::failure(&error)),
        Err(panic) => {
            let message = panic.downcast_ref::<&str>().map(|s| (*s).to_owned());
            let message = message.or_else(|| panic.downcast_ref::<String>().cloned()).unwrap_or_default();
            tracing::error!(%message, "a job panicked");
            JobState::Failed(explain::failure(&Error::internal(format!("the task stopped unexpectedly: {message}"))))
        }
    };
    // Before the end is announced, so that whoever hears of it sees the item as
    // it is now.
    items::observe::job_finished(engine, collection);
    let id = context.id;
    let record = {
        let table = engine.jobs.table.lock();
        table.jobs.iter().find(|j| j.info.id == id && !j.transient).and_then(|job| {
            history::record(&JobInfo { state: state.clone(), finished: Some(now_unix()), ..job.info.clone() })
        })
    };
    if let Some(record) = record {
        remember(engine, &record);
    }
    let mut table = engine.jobs.table.lock();
    if let Some(at) = table.jobs.iter().position(|j| j.info.id == id) {
        let thread = match &mut table.jobs[at].stage {
            Stage::Active(thread) => thread.take(),
            _ => None,
        };
        // Waited for by `shutdown`, so that nothing uses the data afterwards.
        table.ending.extend(thread);
        finish_in(engine, &mut table.jobs[at], state);
        if table.jobs[at].transient {
            table.jobs.remove(at);
            engine.emit(Event::JobsRemoved(vec![id]));
        }
    }
    drop_oldest(engine, &mut table);
    if !table.closed {
        schedule(engine, &mut table);
    }
    drop(table);
    if let Some(collection) = collection {
        engine.emit(Event::ItemChanged(collection));
    }
    // Only now that the folder is free again.
    items::observe::compare_stale(engine);
}

/// A failure here must not turn a finished job into a failed one.
fn remember(engine: &Inner, record: &udm_storage::JobRecord) {
    if let Err(error) = engine.db.record_job(record) {
        tracing::warn!(%error, "could not record a job in the history");
    }
}

/// Publishes the final state.
fn finish_in(engine: &Inner, job: &mut Job, state: JobState) {
    job.stage = Stage::Finished;
    // It may hold on to a download that is no longer needed.
    job.live.lock().peers = None;
    // Only where another try can help.
    job.info.can_retry = job.retry.is_some()
        && match &state {
            JobState::Cancelled => true,
            JobState::Failed(failure) => failure.can_retry,
            _ => false,
        };
    job.info.state = state;
    job.info.finished = Some(now_unix());
    job.info.can_pause = false;
    job.info.can_cancel = false;
    engine.emit(Event::JobChanged(Box::new(job.info.clone())));
}

/// Removes the jobs that `drop` picks and tells the user.
fn remove_where(engine: &Inner, table: &mut Table, mut drop: impl FnMut(&Job) -> bool) {
    let mut removed = Vec::new();
    table.jobs.retain(|job| {
        let drop = drop(job);
        if drop {
            removed.push(job.info.id);
        }
        !drop
    });
    if !removed.is_empty() {
        engine.emit(Event::JobsRemoved(removed));
    }
}

fn drop_oldest(engine: &Inner, table: &mut Table) {
    let finished = table.jobs.iter().filter(|j| j.is_finished()).count();
    let mut excess = finished.saturating_sub(FINISHED_KEPT);
    remove_where(engine, table, |job| {
        let drop = excess > 0 && job.is_finished();
        excess -= usize::from(drop);
        drop
    });
}

/// A folder reserved outside of jobs. Dropping it lets waiting jobs start.
pub(crate) struct FolderHold {
    engine: Arc<Inner>,
    id: u64,
    give_way: CancelToken,
}

impl FolderHold {
    /// Cancelled as soon as a job or the user wants the folder. Work on it with
    /// this and give up what is unfinished.
    pub(crate) fn context(&self) -> OpContext {
        OpContext::new(Arc::new(|_: Progress| {}), self.give_way.clone())
    }
}

impl Drop for FolderHold {
    fn drop(&mut self) {
        let mut table = self.engine.jobs.table.lock();
        table.held.retain(|held| held.id != self.id);
        if !table.closed {
            schedule(&self.engine, &mut table);
        }
        drop(table);
        self.engine.jobs.released.notify_all();
        // A comparison that found the folder taken.
        items::observe::compare_stale(&self.engine);
    }
}

fn hold_in(engine: &Arc<Inner>, table: &mut Table, key: &PathKey) -> Option<FolderHold> {
    let taken = table.closed
        || table.held.iter().any(|held| held.folder.overlaps(key))
        || table.jobs.iter().any(|job| !job.is_finished() && job.wants(key));
    if taken {
        return None;
    }
    let (id, give_way) = (table.next_hold, CancelToken::new());
    table.next_hold += 1;
    table.held.push(Held { id, folder: key.clone(), give_way: give_way.clone() });
    Some(FolderHold { engine: engine.clone(), id, give_way })
}

/// Takes a folder for quiet work that is not a job. `None` while anything else
/// uses or waits for it.
pub(crate) fn hold(engine: &Arc<Inner>, folder: &Path) -> Option<FolderHold> {
    let key = paths::key(folder);
    hold_in(engine, &mut engine.jobs.table.lock(), &key)
}

/// Takes a folder for something the user asked for that is done in a moment.
/// Quiet work has to stop for it; `None` while a job uses or waits for it.
pub(crate) fn take_over(engine: &Arc<Inner>, folder: &Path) -> Option<FolderHold> {
    let key = paths::key(folder);
    let deadline = Instant::now() + GIVE_WAY_PATIENCE;
    let mut table = engine.jobs.table.lock();
    loop {
        if let Some(hold) = hold_in(engine, &mut table, &key) {
            return Some(hold);
        }
        let in_the_way = table.held.iter().filter(|held| held.folder.overlaps(&key));
        let stopping = in_the_way.map(|held| held.give_way.cancel()).count();
        if stopping == 0 || engine.jobs.released.wait_until(&mut table, deadline).timed_out() {
            return None;
        }
    }
}

/// Active jobs first, then finished ones, newest first.
pub(crate) fn list(engine: &Inner) -> Vec<JobInfo> {
    let table = engine.jobs.table.lock();
    let mut jobs: Vec<JobInfo> = table.jobs.iter().rev().map(info).collect();
    // Stable, so jobs started in the same second keep their order.
    jobs.sort_by_key(|job| (!job.state.is_active(), std::cmp::Reverse(job.started)));
    jobs
}

fn not_found() -> Error {
    Error::new(ErrorKind::NotFound, "this task is no longer known")
}

fn set_paused(engine: &Inner, id: JobId, paused: bool) -> Result<()> {
    let table = engine.jobs.table.lock();
    let job = table.jobs.iter().find(|j| j.info.id == id).ok_or_else(not_found)?;
    if !matches!(job.stage, Stage::Active(_)) || job.pause.is_paused() == paused {
        return Ok(());
    }
    let mut live = job.live.lock();
    if paused && !live.pausable {
        return Err(Error::new(ErrorKind::Busy, "this task cannot be paused right now"));
    }
    live.forget_speed();
    drop(live);
    job.pause.set(paused);
    engine.emit(Event::JobChanged(Box::new(info(job))));
    Ok(())
}

pub(crate) fn pause(engine: &Inner, id: JobId) -> Result<()> {
    set_paused(engine, id, true)
}

pub(crate) fn resume(engine: &Inner, id: JobId) -> Result<()> {
    set_paused(engine, id, false)
}

fn request_cancel(job: &Job) {
    job.cancel.cancel();
    // Wakes a paused loop or download, which then sees the cancellation.
    job.pause.set(false);
}

pub(crate) fn cancel(engine: &Arc<Inner>, id: JobId) -> Result<()> {
    let mut table = engine.jobs.table.lock();
    let job = table.jobs.iter_mut().find(|j| j.info.id == id).ok_or_else(not_found)?;
    match job.stage {
        Stage::Finished => {}
        Stage::Queued(_) => {
            let collection = job.info.collection;
            finish_in(engine, job, JobState::Cancelled);
            let record = history::record(&job.info);
            // It may have been what others behind it were waiting for.
            schedule(engine, &mut table);
            drop(table);
            if let Some(record) = record {
                remember(engine, &record);
            }
            if let Some(collection) = collection {
                engine.emit(Event::ItemChanged(collection));
            }
        }
        Stage::Active(_) => {
            if !job.live.lock().cancellable {
                return Err(Error::new(ErrorKind::Busy, "this task cannot be cancelled right now"));
            }
            request_cancel(job);
        }
    }
    Ok(())
}

pub(crate) fn clear_finished(engine: &Inner) -> Result<()> {
    remove_where(engine, &mut engine.jobs.table.lock(), Job::is_finished);
    engine.db.clear_job_history()
}

pub(crate) fn dismiss(engine: &Inner, id: JobId) -> Result<()> {
    let mut table = engine.jobs.table.lock();
    let job = table.jobs.iter().find(|j| j.info.id == id).ok_or_else(not_found)?;
    if !job.is_finished() {
        return Err(Error::new(ErrorKind::Busy, "this task is still running"));
    }
    remove_where(engine, &mut table, |job| job.info.id == id);
    drop(table);
    engine.db.remove_job(id)
}

/// Does the work of a failed or cancelled job again; the new job replaces it.
pub(crate) fn retry(engine: &Arc<Inner>, id: JobId) -> Result<JobId> {
    let refused = || Error::new(ErrorKind::NotPossible, "this task cannot be started again");
    // Taken, so that two requests do not start it twice.
    let recipe = {
        let mut table = engine.jobs.table.lock();
        let job = table.jobs.iter_mut().find(|j| j.info.id == id).ok_or_else(not_found)?;
        if !job.info.can_retry {
            return Err(refused());
        }
        job.retry.take().ok_or_else(refused)?
    };
    match recipe(engine) {
        Ok(new) => {
            // The work is under way, whatever becomes of the old entry: the
            // list can have been cleared meanwhile.
            match dismiss(engine, id) {
                Err(error) if error.kind() != ErrorKind::NotFound => {
                    tracing::warn!(%error, "a job that was started again may be listed once more");
                }
                _ => {}
            }
            Ok(new)
        }
        Err(error) => {
            let mut table = engine.jobs.table.lock();
            if let Some(job) = table.jobs.iter_mut().find(|j| j.info.id == id) {
                job.retry = Some(recipe);
            }
            Err(error)
        }
    }
}

/// Cancels everything and waits until every thread has ended.
pub(crate) fn shutdown(engine: &Inner) {
    let mut never_ran = Vec::new();
    let mut threads = {
        let mut table = engine.jobs.table.lock();
        table.closed = true;
        let Table { jobs, held, ending, .. } = &mut *table;
        held.iter().for_each(|held| held.give_way.cancel());
        for job in jobs {
            match &mut job.stage {
                Stage::Queued(_) => {
                    finish_in(engine, job, JobState::Cancelled);
                    never_ran.extend(history::record(&job.info));
                }
                Stage::Active(thread) => {
                    ending.extend(thread.take());
                    request_cancel(job);
                }
                Stage::Finished => {}
            }
        }
        std::mem::take(ending)
    };
    never_ran.iter().for_each(|record| remember(engine, record));
    engine.jobs.background.stop();
    for thread in threads.drain(..) {
        // Panics are caught inside the thread.
        let _ = thread.join();
    }
    engine.jobs.stopping.store(true, Ordering::Release);
    let ticker = engine.jobs.ticker.lock().take();
    if let Some((wake, ticker)) = ticker {
        let _ = wake.try_send(());
        drop(wake);
        let _ = ticker.join();
    }
}
