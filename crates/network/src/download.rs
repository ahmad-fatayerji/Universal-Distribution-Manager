//! Fetching the blobs of an operation from several peers at once.
//!
//! Every peer is asked what it has while it is already delivering, the rarest
//! blobs are scheduled first, and each peer pulls batches as fast as it
//! delivers them. Blobs are verified and stored as they arrive; whatever was in
//! flight when a peer failed goes back to the schedule. Stopping is dropping
//! the tasks.
//!
//! This module holds the public interface and the supervision of a download,
//! [`crate::drive`] the work with one peer and [`crate::receive`] the handling
//! of what arrives.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;
use tokio::time::Instant;
use udm_core::{
    BlobRef, BlobSink, BlobSource, CollectionId, DeviceId, Error, ErrorKind, OpContext, Phase, Progress, Result,
};

use crate::node::Background;
use crate::peers::{Core, blocking, device_id};
use crate::schedule::{MAX_PEERS, Schedule, Survey};
use crate::stall::Patience;
use crate::{drive, wire};

/// Where downloaded blobs land. They stay there, so that an interrupted
/// download continues where it was.
pub trait LandingStore: BlobSource + BlobSink {}
impl<T: BlobSource + BlobSink + ?Sized> LandingStore for T {}

/// Pauses and resumes the downloads of one [`RemoteBlobs`].
#[derive(Debug, Clone, Default)]
pub struct PauseToken(Arc<Pause>);

#[derive(Debug, Default)]
struct Pause {
    paused: AtomicBool,
    changed: Notify,
}

impl PauseToken {
    pub fn pause(&self) {
        self.set(true);
    }
    pub fn resume(&self) {
        self.set(false);
    }
    pub fn is_paused(&self) -> bool {
        self.0.paused.load(Ordering::Acquire)
    }

    fn set(&self, paused: bool) {
        self.0.paused.store(paused, Ordering::Release);
        self.0.changed.notify_waiters();
    }

    /// Returns when the state is as asked.
    pub(crate) async fn until(&self, paused: bool) {
        loop {
            let changed = self.0.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.is_paused() == paused {
                return;
            }
            changed.await;
        }
    }
}

/// The state of the running or last download.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DownloadStatus {
    /// Peers currently sending.
    pub active_peers: usize,
    /// Verified and stored, including what was there before.
    pub done_bytes: u64,
    pub total_bytes: u64,
}

/// At most this much, or this many seconds, is lost to a power failure.
const FLUSH_BYTES: u64 = 256 * 1024 * 1024;
const FLUSH_EVERY: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_millis(20);
const REPORT_EVERY: Duration = Duration::from_millis(100);
/// How long to wait for more peers to say what they have before starting with
/// what is known.
const SURVEY_GRACE: Duration = Duration::from_millis(250);

/// Blobs of one collection held by other devices.
///
/// [`BlobSource::prepare`] downloads; [`BlobSource::read`] and `contains` serve
/// what has landed. Like the [`crate::Node`], it must not be used from inside
/// an asynchronous task.
pub struct RemoteBlobs {
    core: Arc<Core>,
    runtime: Arc<Background>,
    collection: CollectionId,
    peers: Vec<DeviceId>,
    store: Arc<dyn LandingStore>,
    pause: PauseToken,
    status: Mutex<DownloadStatus>,
}

impl RemoteBlobs {
    pub(crate) fn new(
        core: Arc<Core>,
        runtime: Arc<Background>,
        collection: CollectionId,
        mut peers: Vec<DeviceId>,
        store: Arc<dyn LandingStore>,
    ) -> Self {
        let mut seen = HashSet::new();
        peers.retain(|p| seen.insert(*p));
        peers.truncate(MAX_PEERS);
        Self { core, runtime, collection, peers, store, pause: PauseToken::default(), status: Mutex::default() }
    }

    pub fn pause_token(&self) -> PauseToken {
        self.pause.clone()
    }

    pub fn status(&self) -> DownloadStatus {
        *self.status.lock()
    }

    /// The distinct blobs that have not landed yet, in order.
    fn missing(&self, blobs: &[BlobRef], status: &mut DownloadStatus, ctx: &OpContext) -> Result<Vec<BlobRef>> {
        // References, because there may be millions.
        let mut seen: HashSet<&BlobRef> = HashSet::with_capacity(blobs.len());
        let mut wanted = Vec::new();
        for blob in blobs {
            if !seen.insert(blob) {
                continue;
            }
            ctx.check()?;
            wire::check_blobs(std::slice::from_ref(blob), true)?;
            status.total_bytes += u64::from(blob.len);
            if self.store.contains(blob) {
                status.done_bytes += u64::from(blob.len);
            } else {
                wanted.push(*blob);
            }
        }
        Ok(wanted)
    }

    /// What a download of `wanted` begins with.
    pub(crate) fn job(&self, wanted: Vec<BlobRef>) -> Arc<Job> {
        let threads = std::thread::available_parallelism().map_or(4, usize::from).clamp(2, 16) as u32;
        let budget_kib = (self.core.settings.max_in_flight_bytes / 1024).clamp(1, u64::from(u32::MAX >> 4)) as u32;
        Arc::new(Job {
            core: self.core.clone(),
            collection: self.collection,
            store: self.store.clone(),
            pause: self.pause.clone(),
            schedule: Mutex::new(Schedule::new(wanted, device_id(self.core.endpoint.id()), self.peers.clone())),
            work: Notify::new(),
            news: Notify::new(),
            active: (0..self.peers.len()).map(|_| AtomicUsize::new(0)).collect(),
            memory: Semaphore::new(budget_kib as usize),
            budget_kib,
            storers: Arc::new(Semaphore::new(threads as usize)),
            max_storers: threads,
            buffers: Mutex::default(),
            alive: AtomicBool::new(false),
            unflushed: AtomicU64::new(0),
        })
    }
}

impl BlobSource for RemoteBlobs {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.store.contains(blob)
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        self.store.read(blob)
    }

    /// Downloads every blob that has not landed yet, and returns once they are
    /// all safely stored. Fails with `MissingData` when the peers cannot
    /// provide the rest; what arrived is kept.
    fn prepare(&self, blobs: &[BlobRef], ctx: &OpContext) -> Result<()> {
        self.core.check_running()?;
        let mut status = DownloadStatus::default();
        let wanted = self.missing(blobs, &mut status, ctx)?;
        *self.status.lock() = status;
        if wanted.is_empty() {
            // What is there may not have been safely stored yet.
            return self.store.flush();
        }
        self.runtime.block_on(supervise(self.job(wanted), &self.peers, &self.status, status, ctx))
    }
}

/// What the tasks of one download share.
pub(crate) struct Job {
    pub(crate) core: Arc<Core>,
    pub(crate) collection: CollectionId,
    pub(crate) store: Arc<dyn LandingStore>,
    pub(crate) pause: PauseToken,
    pub(crate) schedule: Mutex<Schedule>,
    /// Wakes the peers' drivers: there may be something to fetch.
    pub(crate) work: Notify,
    /// Wakes the supervisor: a stretch may be ready to open, or all is done.
    pub(crate) news: Notify,
    /// Batches in flight per peer.
    pub(crate) active: Vec<AtomicUsize>,
    /// Bounds the content that was asked for and is not stored yet.
    pub(crate) memory: Semaphore,
    pub(crate) budget_kib: u32,
    /// Held by everything that verifies and stores. Closed at the end, after
    /// which nothing is stored any more.
    pub(crate) storers: Arc<Semaphore>,
    max_storers: u32,
    /// Receive buffers for reuse.
    pub(crate) buffers: Mutex<Vec<Vec<u8>>>,
    /// Whether a peer gave a sign of life since the supervisor last looked.
    alive: AtomicBool,
    unflushed: AtomicU64,
}

impl Job {
    /// Content arrived, or a peer that has some: the download is not stalled.
    pub(crate) fn touch(&self) {
        self.alive.store(true, Ordering::Relaxed);
    }

    /// Records what a peer says it has.
    pub(crate) fn offered(&self, peer: usize, asked: &[u32], covered: usize, bitmap: &[u8]) {
        // Reaching a peer can take most of the time a download may stand still.
        // It gets as long as the others to deliver, but only once: what it says
        // it has is no more than a claim.
        if self.schedule.lock().offer(peer, asked, covered, bitmap) {
            self.touch();
        }
        self.news.notify_one();
    }

    /// Records blobs that are in the store.
    pub(crate) fn stored(&self, indices: &[u32], bytes: u64) {
        self.unflushed.fetch_add(bytes, Ordering::AcqRel);
        if self.schedule.lock().complete(indices) {
            self.news.notify_one();
        }
    }

    async fn flush(self: Arc<Self>) -> Result<()> {
        self.unflushed.store(0, Ordering::Release);
        let store = self.store.clone();
        blocking(move || store.flush()).await?
    }

    /// Opens the next stretches as far as they are wanted and known well
    /// enough. `waiting` remembers since when only some peers have answered.
    fn open_stretches(&self, waiting: &mut Option<Instant>) {
        let mut schedule = self.schedule.lock();
        let mut opened = false;
        loop {
            match schedule.survey() {
                Survey::Idle | Survey::Unknown => break,
                Survey::Partial if waiting.get_or_insert_with(Instant::now).elapsed() < SURVEY_GRACE => break,
                Survey::Partial | Survey::Complete => {
                    schedule.open_next();
                    *waiting = None;
                    opened = true;
                }
            }
        }
        drop(schedule);
        if opened {
            self.work.notify_waiters();
        }
    }
}

fn failed(error: tokio::task::JoinError) -> Error {
    Error::internal(format!("a download task failed: {error}"))
}

/// Watches over a download until it is complete, hopeless or cancelled.
pub(crate) async fn supervise(
    job: Arc<Job>,
    peers: &[DeviceId],
    shared: &Mutex<DownloadStatus>,
    before: DownloadStatus,
    ctx: &OpContext,
) -> Result<()> {
    let mut drivers = JoinSet::new();
    for (index, &device) in peers.iter().enumerate() {
        drivers.spawn(drive::drive(job.clone(), index, device));
    }
    let mut flushing = JoinSet::new();
    let mut flushed = Instant::now();
    let mut reported: Option<Instant> = None;
    let mut waiting = None;
    let mut patience = Patience::new(job.core.settings.stall_timeout);
    let mut result = loop {
        tokio::select! {
            () = tokio::time::sleep(TICK) => {}
            () = job.news.notified() => {}
            Some(ended) = drivers.join_next() => if let Err(error) = ended.map_err(failed).flatten() {
                break Err(error);
            },
            Some(done) = flushing.join_next() => if let Err(error) = done.map_err(failed).flatten() {
                break Err(error);
            },
        }
        if let Err(stopped) = ctx.check().and_then(|()| job.core.check_running()) {
            break Err(stopped);
        }
        let (stored_bytes, complete) = {
            let schedule = job.schedule.lock();
            (schedule.stored_bytes(), schedule.is_complete())
        };
        let status = DownloadStatus {
            active_peers: job.active.iter().filter(|a| a.load(Ordering::Relaxed) > 0).count(),
            done_bytes: before.done_bytes + stored_bytes,
            total_bytes: before.total_bytes,
        };
        *shared.lock() = status;
        if complete || reported.is_none_or(|at| at.elapsed() >= REPORT_EVERY) {
            reported = Some(Instant::now());
            let mut progress = Progress::new(Phase::Downloading);
            progress.done_bytes = status.done_bytes;
            progress.total_bytes = Some(status.total_bytes);
            ctx.report(progress);
        }
        if complete {
            break Ok(());
        }
        // While our own disk is busy, the peers are not what we wait for.
        let storing = job.storers.available_permits() < job.max_storers as usize || !flushing.is_empty();
        let alive = job.alive.swap(false, Ordering::Relaxed);
        if patience.is_over(alive || storing || job.pause.is_paused()) || drivers.is_empty() {
            break Err(Error::new(ErrorKind::MissingData, "no connected device can provide the rest of the files"));
        }
        job.open_stretches(&mut waiting);
        let unflushed = job.unflushed.load(Ordering::Acquire);
        let due = unflushed >= FLUSH_BYTES || (unflushed > 0 && flushed.elapsed() >= FLUSH_EVERY);
        if due && flushing.is_empty() {
            flushed = Instant::now();
            flushing.spawn(job.clone().flush());
        }
    };
    drivers.shutdown().await;
    // Let what is being stored finish and nothing else begin, so that the
    // final flush covers everything.
    if let Ok(_all) = job.storers.acquire_many(job.max_storers).await {
        job.storers.close();
    }
    while let Some(done) = flushing.join_next().await {
        result = result.and(done.map_err(failed).flatten());
    }
    result = result.and(job.clone().flush().await);
    let mut status = shared.lock();
    status.active_peers = 0;
    status.done_bytes = before.done_bytes + job.schedule.lock().stored_bytes();
    result
}
