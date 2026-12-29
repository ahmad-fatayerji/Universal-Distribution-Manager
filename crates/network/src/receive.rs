//! Turning the bytes of an answer into stored blobs: one copy from the
//! network's packets into a buffer that holds many blobs, which is then
//! verified, unpacked and stored as a whole by one background task.

use std::cell::RefCell;
use std::time::Duration;

use iroh::endpoint::RecvStream;
use tokio::task::{JoinError, JoinSet};
use tokio::time::Instant;
use udm_core::{BlobRef, ContentHash, Error, ErrorKind};

use crate::download::Job;
use crate::drive::{Batch, Fault};
use crate::wire::{self, ITEM_HEADER, ITEM_MISSING, ITEM_ZSTD};

/// Content handed to one background task.
const RUN_BYTES: usize = 1024 * 1024;
/// Room for a run and the start of what follows it. Larger buffers, needed for
/// unusually large blobs, are not kept.
const BUFFER_BYTES: usize = RUN_BYTES + 256 * 1024;
/// On a slow link, blobs are stored after this time even if there are few.
const HAND_OVER: Duration = Duration::from_millis(250);
/// Runs of one batch being stored while more is received.
const RUNS_AHEAD: usize = 2;
/// Part of a large blob that counts as a sign of life of a download.
const SIGN_OF_LIFE: usize = 64 * 1024;

type Outcome = std::result::Result<(), Fault>;

/// A complete item in a buffer.
struct Item {
    index: u32,
    blob: BlobRef,
    encoding: u8,
    start: usize,
    length: usize,
}

/// The bytes of an answer as they arrive.
struct Receiver<'a> {
    batch: &'a Batch,
    buffer: Vec<u8>,
    /// The end of the last complete item, and of what was received.
    parsed: usize,
    filled: usize,
    /// Bytes of the complete items, without missing ones.
    total: u64,
    /// Blobs of the batch whose items are complete.
    next: usize,
    items: Vec<Item>,
    missing: Vec<u32>,
    storing: JoinSet<Outcome>,
}

/// Receives the blobs of a batch and says how many bytes those took that did
/// arrive. They are kept even if the rest does not.
pub(crate) async fn receive(batch: &Batch, recv: RecvStream) -> std::result::Result<u64, Fault> {
    let expected = batch.bytes() as usize + batch.blobs.len() * ITEM_HEADER;
    let mut receiver = Receiver::new(batch, spare(&batch.job, expected.min(BUFFER_BYTES)));
    let received = receiver.run(recv).await;
    receiver.finish(received).await
}

/// The same for an answer that is already here.
#[cfg(test)]
pub(crate) async fn arrived(batch: &Batch, answer: Vec<u8>) -> std::result::Result<u64, Fault> {
    let mut receiver = Receiver::new(batch, answer);
    receiver.filled = receiver.buffer.len();
    let received = receiver.parse().map(drop);
    receiver.finish(received).await
}

impl<'a> Receiver<'a> {
    fn new(batch: &'a Batch, buffer: Vec<u8>) -> Self {
        Self {
            batch,
            buffer,
            parsed: 0,
            filled: 0,
            total: 0,
            next: 0,
            items: Vec::new(),
            missing: Vec::new(),
            storing: JoinSet::new(),
        }
    }

    /// Waits until everything that arrived is stored.
    async fn finish(mut self, received: Outcome) -> std::result::Result<u64, Fault> {
        // Something is left if the answer was cut short.
        let mut stored = self.hand_over().await;
        while let Some(done) = self.storing.join_next().await {
            stored = stored.and(finished(done));
        }
        stored.and(received).map(|()| self.total)
    }

    async fn run(&mut self, mut recv: RecvStream) -> Outcome {
        let core = &self.batch.job.core;
        let mut handed_over = Instant::now();
        let mut unnoticed = 0;
        loop {
            let before = self.total;
            let needed = self.parse()?;
            self.report_missing();
            // "I do not have it" is no sign of life, or a peer that wrongly
            // claims to have something could keep a download waiting for ever.
            if self.total > before || unnoticed >= SIGN_OF_LIFE {
                unnoticed = 0;
                self.batch.job.touch();
            }
            let full = self.parsed >= RUN_BYTES || self.parsed + needed.unwrap_or(0) > self.buffer.len();
            if !self.items.is_empty() && (full || needed.is_none() || handed_over.elapsed() >= HAND_OVER) {
                handed_over = Instant::now();
                self.hand_over().await?;
                if self.is_superfluous() {
                    return Ok(());
                }
            }
            let Some(needed) = needed else { return Ok(()) };
            self.make_room(needed);
            // Under a limit in small steps, so that all transfers keep moving.
            let step = if core.down.rate().is_some() { core.down.piece() } else { usize::MAX };
            let end = self.buffer.len().min(self.filled.saturating_add(step));
            let free = &mut self.buffer[self.filled..end];
            let read = wire::read_some(&mut recv, free, core.settings.request_timeout).await?;
            self.filled += read;
            unnoticed += read;
            core.down.take(read).await;
        }
    }

    /// Finds the complete items in the buffer. Returns how many bytes the next
    /// one takes as far as that is known, or `None` after the last one.
    fn parse(&mut self) -> std::result::Result<Option<usize>, Fault> {
        while let Some(&(index, blob)) = self.batch.blobs.get(self.next) {
            let received = &self.buffer[self.parsed..self.filled];
            let Some(header) = received.first_chunk::<ITEM_HEADER>() else { return Ok(Some(ITEM_HEADER)) };
            let (encoding, length) = wire::parse_item(*header, &blob)?;
            if received.len() < ITEM_HEADER + length {
                return Ok(Some(ITEM_HEADER + length));
            }
            if encoding == ITEM_MISSING {
                self.missing.push(index);
            } else {
                self.items.push(Item { index, blob, encoding, start: self.parsed + ITEM_HEADER, length });
                self.total += (ITEM_HEADER + length) as u64;
            }
            self.parsed += ITEM_HEADER + length;
            self.next += 1;
        }
        Ok(None)
    }

    /// Lets others fetch what this peer turned out not to have.
    fn report_missing(&mut self) {
        if !self.missing.is_empty() {
            let job = &self.batch.job;
            job.schedule.lock().lacks(self.batch.id, &self.missing);
            job.work.notify_waiters();
            self.missing.clear();
        }
    }

    /// Has the complete items stored and goes on with a fresh buffer.
    async fn hand_over(&mut self) -> Outcome {
        if self.items.is_empty() {
            return Ok(());
        }
        while self.storing.len() >= RUNS_AHEAD {
            finished(self.storing.join_next().await.expect("something is being stored"))?;
        }
        let job = &self.batch.job;
        let permit = job.storers.clone().acquire_owned().await.map_err(wire::network)?;
        let rest = self.filled - self.parsed;
        let mut fresh = spare(job, self.buffer.len().min(BUFFER_BYTES).max(rest));
        fresh[..rest].copy_from_slice(&self.buffer[self.parsed..self.filled]);
        (self.parsed, self.filled) = (0, rest);
        let buffer = std::mem::replace(&mut self.buffer, fresh);
        let (items, job) = (std::mem::take(&mut self.items), job.clone());
        self.storing.spawn_blocking(move || {
            let _permit = permit;
            let result = store(&job, &buffer, &items);
            recycle(&job, buffer);
            result
        });
        Ok(())
    }

    /// Whether others have delivered the rest in the meantime.
    fn is_superfluous(&self) -> bool {
        let rest: Vec<u32> = self.batch.blobs[self.next..].iter().map(|&(index, _)| index).collect();
        self.batch.job.schedule.lock().has_all(&rest)
    }

    /// Makes the buffer large enough for the next item.
    fn make_room(&mut self, needed: usize) {
        if self.parsed + needed > self.buffer.len() {
            self.buffer.copy_within(self.parsed..self.filled, 0);
            (self.parsed, self.filled) = (0, self.filled - self.parsed);
            if needed > self.buffer.len() {
                self.buffer.resize(needed, 0);
            }
        }
    }
}

impl Drop for Receiver<'_> {
    fn drop(&mut self) {
        recycle(&self.batch.job, std::mem::take(&mut self.buffer));
    }
}

fn finished(done: std::result::Result<Outcome, JoinError>) -> Outcome {
    done.unwrap_or_else(|e| Err(Fault::Store(Error::internal(format!("a download task failed: {e}")))))
}

/// A buffer of at least `size` bytes with arbitrary content.
fn spare(job: &Job, size: usize) -> Vec<u8> {
    let mut buffer = job.buffers.lock().pop().unwrap_or_default();
    if buffer.len() < size {
        buffer.resize(size, 0);
    }
    buffer
}

fn recycle(job: &Job, buffer: Vec<u8>) {
    if (1..=BUFFER_BYTES).contains(&buffer.len()) {
        job.buffers.lock().push(buffer);
    }
}

/// Verifies received blobs and puts them into the store. Those before a wrong
/// one are kept.
fn store(job: &Job, buffer: &[u8], items: &[Item]) -> Outcome {
    let mut stored = Vec::with_capacity(items.len());
    let mut bytes = 0;
    let mut store = |item: &Item| {
        with_content(item, &buffer[item.start..item.start + item.length], |content| {
            if content.len() != item.blob.len as usize || ContentHash::of(content) != item.blob.hash {
                return Err(Fault::Invalid(Error::new(ErrorKind::Corrupted, "a peer sent wrong data")));
            }
            job.store.put(&item.blob, content).map_err(Fault::Store)?;
            stored.push(item.index);
            bytes += u64::from(item.blob.len);
            Ok(())
        })
    };
    let result = items.iter().try_for_each(&mut store);
    job.stored(&stored, bytes);
    result
}

thread_local! {
    /// A decompressor and its output buffer.
    static UNPACKER: RefCell<(Option<zstd::bulk::Decompressor<'static>>, Vec<u8>)> =
        const { RefCell::new((None, Vec::new())) };
}

/// Passes on the unpacked content of an item, or nothing if it is damaged.
/// Never unpacks more than was asked for.
fn with_content<T>(item: &Item, received: &[u8], then: impl FnOnce(&[u8]) -> T) -> T {
    if item.encoding != ITEM_ZSTD {
        return then(received);
    }
    UNPACKER.with_borrow_mut(|(unpacker, output)| {
        if unpacker.is_none() {
            *unpacker = zstd::bulk::Decompressor::new().ok();
        }
        let length = item.blob.len as usize;
        if output.len() < length {
            output.resize(length, 0);
        }
        let unpacked = unpacker.as_mut().and_then(|u| u.decompress_to_buffer(received, &mut output[..length]).ok());
        let result = then(&output[..unpacked.unwrap_or(0)]);
        if output.len() > BUFFER_BYTES {
            *output = Vec::new();
        }
        result
    })
}
