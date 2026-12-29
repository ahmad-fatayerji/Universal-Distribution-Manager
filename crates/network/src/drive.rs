//! The work of a download with one peer: asking what it has and keeping it
//! busy.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use iroh::endpoint::Connection;
use tokio::task::JoinSet;
use tokio::time::Instant;
use udm_core::{BlobRef, DeviceId, Error, ErrorKind, Result};

use crate::download::Job;
use crate::peers::{Link, Usage, state_of};
use crate::wire::{self, Request, Response};
use crate::{ConnectionState, client, receive};

/// Questions about availability that a peer answers at the same time.
const SURVEYS: usize = 4;
/// Requests on a connection, so that the next answer follows without a pause.
const REQUESTS_PER_CONNECTION: usize = 2;
const MIN_REQUESTS: usize = 4;
const FIRST_BATCH: u64 = 1024 * 1024;
const MIN_BATCH: u64 = 256 * 1024;
const MAX_BATCH: u64 = 8 * 1024 * 1024;
/// Bytes per second from one peer that suggest that a single connection is what
/// holds it back.
const FAST: f64 = 50e6;
/// Interrupted batches in a row after which the peer is contacted afresh.
const MAX_LOSSES: u32 = 3;
const FIRST_BACKOFF: Duration = Duration::from_millis(100);
const MAX_BACKOFF: Duration = Duration::from_secs(5);
/// Pause before asking a peer again what it has.
const FIRST_PAUSE: Duration = Duration::from_millis(500);
const MAX_PAUSE: Duration = Duration::from_secs(10);
/// The pause is also this many times as long as the answers of the last round
/// took, which keeps them a small part of the traffic.
const PAUSE_FACTOR: u32 = 10;
/// But at least this many rounds fit into the time after which a download is
/// given up, or slow answers would keep it from noticing what a peer gained.
const ROUNDS_BEFORE_GIVING_UP: u32 = 4;
/// How often a peer with too little to do looks for batches of others that are
/// late.
const IDLE_CHECK: Duration = Duration::from_millis(250);

/// Why the work with a peer cannot go on as it is.
pub(crate) enum Fault {
    /// The peer sent something invalid.
    Invalid(Error),
    /// The connection or the peer's answer failed; worth another try.
    Lost(Error),
    /// Our own store failed.
    Store(Error),
}

impl From<Error> for Fault {
    fn from(error: Error) -> Self {
        match error.kind() {
            ErrorKind::Malformed | ErrorKind::LimitExceeded | ErrorKind::Corrupted => Self::Invalid(error),
            _ => Self::Lost(error),
        }
    }
}

/// Keeps one peer busy. Ends when the peer is useless for this download; an
/// error means that the whole download cannot continue.
pub(crate) async fn drive(job: Arc<Job>, peer: usize, device: DeviceId) -> Result<()> {
    let usage = Arc::new(Usage::new(job.core.clone(), device));
    let mut backoff = FIRST_BACKOFF;
    loop {
        job.pause.until(false).await;
        let error = tokio::select! {
            // Dropping the work stops the traffic and gives the blobs back.
            () = job.pause.until(true) => continue,
            Err(fault) = work(&job, &usage, peer, device, &mut backoff) => fault,
        };
        job.schedule.lock().away(peer);
        job.news.notify_one();
        match error {
            Fault::Store(error) => return Err(error),
            Fault::Invalid(error) => {
                tracing::warn!(%device, %error, "a peer is no longer used for this download");
                job.core.strike(device);
                return Ok(());
            }
            // Blocked, or refused by the peer.
            Fault::Lost(error) if error.kind() == ErrorKind::Unauthorized => return Ok(()),
            Fault::Lost(error) => {
                tracing::debug!(%device, %error, "a peer is not reachable");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        }
    }
}

enum Done {
    Survey { elapsed: Duration },
    Batch { connection: usize, elapsed: Duration, result: std::result::Result<u64, Fault> },
    Widened,
}

/// Surveys the peer and fetches from it until something fails.
async fn work(
    job: &Arc<Job>,
    usage: &Arc<Usage>,
    peer: usize,
    device: DeviceId,
    backoff: &mut Duration,
) -> std::result::Result<std::convert::Infallible, Fault> {
    let settings = &job.core.settings;
    let share = settings.download_connections.div_ceil(job.active.len()).max(1);
    let main = job.core.connection(device).await?;
    let mut tasks: JoinSet<std::result::Result<Done, Fault>> = JoinSet::new();
    let (mut surveys, mut batches) = (0, 0);
    // Batches per connection, by its id.
    let mut busy: HashMap<usize, usize> = HashMap::new();
    let mut batch_bytes = FIRST_BATCH;
    let mut widened = false;
    let mut losses = 0;
    let mut pause = FIRST_PAUSE;
    // Spent on questions in this round. Fetching does not count: it can take
    // long, and just then others gain blobs that are worth knowing about.
    let mut asking = Duration::ZERO;
    let mut next_round: Option<Instant> = None;
    loop {
        let more_work = job.work.notified();
        tokio::pin!(more_work);
        more_work.as_mut().enable();

        while surveys < SURVEYS {
            let (asked, covered) = job.schedule.lock().ask(peer, wire::MAX_AVAILABILITY);
            if asked.is_empty() {
                break;
            }
            tasks.spawn(survey(job.clone(), peer, main.clone(), asked, covered));
            surveys += 1;
        }

        let links = job.core.live(&device);
        let wanted = match state_of(&links) {
            ConnectionState::Offline => return Err(Fault::Lost(wire::network("it was closed"))),
            // A relay is shared and slow.
            ConnectionState::Relayed => 1,
            ConnectionState::Direct => (links.len().min(share) * REQUESTS_PER_CONNECTION).max(MIN_REQUESTS),
        };
        let wanted = wanted.min(settings.streams_per_peer.max(1));
        // Under a low limit, many answers would each crawl.
        let wanted = job.core.down.rate().map_or(wanted, |rate| wanted.min(1 + (rate / 1_000_000) as usize));
        let used = &links[..links.len().min(share)];
        // Leaves room for every other peer, so that nobody holds blobs while
        // waiting for memory.
        let fair = settings.max_in_flight_bytes / (job.active.len() * wanted) as u64;
        let size = batch_bytes.min(fair).max(MIN_BATCH);
        while batches < wanted {
            let taken = job.schedule.lock().take(peer, wire::MAX_FETCH_BLOBS, size, Instant::now());
            let Some(taken) = taken else { break };
            let batch = Batch::new(job.clone(), peer, taken);
            let link = used.iter().min_by_key(|l| busy.get(&l.connection.stable_id())).expect("at least one is live");
            link.tune();
            *busy.entry(link.connection.stable_id()).or_default() += 1;
            tasks.spawn(fetch(batch, link.clone()));
            batches += 1;
        }

        if surveys == 0 && batches == 0 {
            // The peer may gain blobs while we wait, for example because it is
            // downloading the same version.
            let now = Instant::now();
            let at = *next_round.get_or_insert_with(|| now + round_pause(pause, asking, settings.stall_timeout));
            if now >= at {
                job.schedule.lock().ask_again(peer);
                (asking, next_round) = (Duration::ZERO, None);
                pause = (pause * 2).min(MAX_PAUSE);
                continue;
            }
        }
        let nap = if batches < wanted { IDLE_CHECK } else { MAX_PAUSE };
        let done = tokio::select! {
            Some(done) = tasks.join_next() => done.map_err(|e| Fault::Store(Error::internal(format!("a download task failed: {e}"))))??,
            () = more_work => continue,
            () = tokio::time::sleep(nap) => continue,
        };
        match done {
            Done::Survey { elapsed } => {
                surveys -= 1;
                asking += elapsed;
            }
            Done::Widened => {}
            Done::Batch { connection, elapsed, result } => {
                batches -= 1;
                busy.entry(connection).and_modify(|n| *n -= 1);
                match result {
                    // It does not have what it said it has.
                    Ok(0) => {}
                    Ok(bytes) => {
                        (losses, pause, *backoff) = (0, FIRST_PAUSE, FIRST_BACKOFF);
                        let speed = bytes as f64 / elapsed.as_secs_f64().max(0.001);
                        // About half a second of work per batch: little to redo
                        // after a failure, little overhead on a fast link.
                        batch_bytes = ((speed / 2.0) as u64).clamp(MIN_BATCH, MAX_BATCH);
                        let fast = speed * (batches + 1) as f64 >= FAST;
                        if fast && !widened && share > 1 && state_of(&links) == ConnectionState::Direct {
                            widened = true;
                            let usage = usage.clone();
                            tasks.spawn(async move {
                                usage.widen(share).await;
                                Ok(Done::Widened)
                            });
                        }
                    }
                    Err(Fault::Lost(error)) if error.kind() != ErrorKind::Unauthorized && losses < MAX_LOSSES => {
                        tracing::debug!(%device, %error, "a batch was interrupted");
                        losses += 1;
                    }
                    Err(fault) => return Err(fault),
                }
            }
        }
    }
}

/// How long to wait before asking a peer again, if answering took `asking` in
/// the last round.
fn round_pause(pause: Duration, asking: Duration, stall_timeout: Duration) -> Duration {
    pause.max((asking * PAUSE_FACTOR).min(stall_timeout / ROUNDS_BEFORE_GIVING_UP))
}

/// Asks the peer which of some blobs it has.
async fn survey(
    job: Arc<Job>,
    peer: usize,
    connection: Connection,
    asked: Vec<u32>,
    covered: usize,
) -> std::result::Result<Done, Fault> {
    let blobs = {
        let schedule = job.schedule.lock();
        asked.iter().map(|&index| schedule.blob(index)).collect()
    };
    let request = Request::Availability { collection: job.collection, blobs };
    let started = Instant::now();
    let bitmap = match client::ask(&job.core, &connection, &request).await?.0 {
        Response::Availability(bitmap) if bitmap.len() == asked.len().div_ceil(8) => bitmap,
        Response::Availability(_) => return Err(wire::invalid("a wrong availability answer").into()),
        // Not permitted or not there: it has nothing for us now.
        Response::NotAvailable => Vec::new(),
        other => return Err(client::unexpected(&other).into()),
    };
    job.offered(peer, &asked, covered, &bitmap);
    Ok(Done::Survey { elapsed: started.elapsed() })
}

/// Blobs taken from the schedule. Whatever is not stored when this is dropped
/// is given back, however the batch ended.
pub(crate) struct Batch {
    pub(crate) job: Arc<Job>,
    peer: usize,
    pub(crate) id: u64,
    pub(crate) blobs: Vec<(u32, BlobRef)>,
}

impl Batch {
    pub(crate) fn new(job: Arc<Job>, peer: usize, taken: crate::schedule::Taken) -> Self {
        let blobs = {
            let schedule = job.schedule.lock();
            taken.blobs.into_iter().map(|index| (index, schedule.blob(index))).collect()
        };
        job.active[peer].fetch_add(1, Ordering::Relaxed);
        Self { job, peer, id: taken.id, blobs }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.blobs.iter().map(|(_, b)| u64::from(b.len)).sum()
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.job.active[self.peer].fetch_sub(1, Ordering::Relaxed);
        if self.job.schedule.lock().end(self.id) {
            self.job.work.notify_waiters();
        }
    }
}

/// Fetches a batch and says how many bytes that took.
async fn fetch(batch: Batch, link: Arc<Link>) -> std::result::Result<Done, Fault> {
    let start = Instant::now();
    let result = async {
        let job = &batch.job;
        let weight = (batch.bytes() / 1024 + 1).min(u64::from(job.budget_kib)) as u32;
        let _memory = job.memory.acquire_many(weight).await.map_err(wire::network)?;
        let blobs = batch.blobs.iter().map(|&(_, blob)| blob).collect();
        let request = Request::Fetch { collection: job.collection, blobs };
        let (response, recv) = client::ask(&job.core, &link.connection, &request).await?;
        match response {
            Response::Blobs => receive::receive(&batch, recv).await,
            Response::NotAvailable => {
                let all: Vec<u32> = batch.blobs.iter().map(|&(index, _)| index).collect();
                job.schedule.lock().lacks(batch.id, &all);
                Ok(0)
            }
            other => Err(client::unexpected(&other).into()),
        }
    }
    .await;
    Ok(Done::Batch { connection: link.connection.stable_id(), elapsed: start.elapsed(), result })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_answers_do_not_put_off_the_next_question_for_too_long() {
        let seconds = Duration::from_secs;
        let pause = |asking| round_pause(FIRST_PAUSE, asking, seconds(120));
        assert_eq!(pause(Duration::from_millis(1)), FIRST_PAUSE);
        assert_eq!(pause(seconds(2)), seconds(20));
        assert_eq!(pause(seconds(200)), seconds(30));
    }
}
