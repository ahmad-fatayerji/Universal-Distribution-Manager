//! Answering a peer. Every request is authorised here, when it is served.

use std::cell::RefCell;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use iroh::endpoint::{RecvStream, SendStream, VarInt};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use udm_core::{BlobRef, BlobSource, BuildId, CollectionId, DeviceId, Error, Result};

use crate::peers::{Core, Link, PEER_SERVE_KIB, PEER_STREAMS, SERVE_KIB, blocking};
use crate::wire::{
    self, ITEM_HEADER, ITEM_MISSING, ITEM_RAW, ITEM_ZSTD, MAX_OFFER_BYTES, MAX_SYNC_BYTES, Request, Response, network,
    within,
};

/// Content of one answer that is read and compressed ahead of what is being
/// sent, in runs.
const READ_AHEAD: usize = 1;
/// Content read in one go. Requests of several peers and streams take turns, so
/// this is also how far a hard disk reads before it has to seek.
const RUN_BYTES: u64 = 1024 * 1024;
const RUN_BYTES_ONE_READER: u64 = 4 * 1024 * 1024;
/// Answers up to this size are sent without waiting for the upload limit.
const SMALL_ANSWER: usize = 4 * 1024;
const MANIFEST_BLOCK: usize = 128 * 1024;

/// Serves the streams of one connection until it closes.
pub(crate) async fn serve(core: &Arc<Core>, link: &Arc<Link>) {
    let slots = Arc::new(Semaphore::new(PEER_STREAMS as usize));
    let requests = async {
        loop {
            let Ok(slot) = slots.clone().acquire_owned().await else { return };
            let Ok((send, recv)) = link.connection.accept_bi().await else { return };
            let (core, link) = (core.clone(), link.clone());
            tokio::spawn(async move {
                if let Err(error) = handle(&core, &link, send, recv).await {
                    tracing::debug!(device = %link.device, %error, "a request failed");
                }
                drop(slot);
            });
        }
    };
    tokio::select! {
        () = requests => {}
        () = link.overstayed() => {}
    }
}

/// Memory a request and its answer may take besides content, in KiB. Tiny ones
/// are free, so that they never wait for others.
fn weight(tag: u8, length: usize) -> u32 {
    let answer = match tag {
        wire::TAG_SYNC => MAX_SYNC_BYTES,
        wire::TAG_OFFERS => MAX_OFFER_BYTES,
        _ => 0,
    };
    ((length + answer) / 1024) as u32
}

async fn handle(core: &Arc<Core>, link: &Arc<Link>, mut send: SendStream, mut recv: RecvStream) -> Result<()> {
    let (device, idle) = (link.device, core.settings.request_timeout);
    let (tag, length) = core.blame(device, wire::read_header::<Request>(&mut recv, idle).await)?;
    let host = core.host.clone();
    let (blocked, known) = blocking(move || (host.is_blocked(&device), host.is_known(&device))).await?;
    if blocked {
        link.refuse();
        return Ok(());
    }
    if known {
        link.welcome();
    } else if tag != wire::TAG_INVITE && tag != wire::TAG_PING {
        // Nothing else a stranger sends is even read.
        return reply(core, &mut send, &Response::NotAvailable).await;
    }
    let held = link.share.memory.clone().acquire_many_owned(weight(tag, length)).await.map_err(network)?;
    let request = core.blame(device, wire::read_body::<Request>(&mut recv, (tag, length), idle).await)?;
    core.down.charge(ITEM_HEADER + length);

    let host = core.host.clone();
    let response = match request {
        Request::Hello { .. } => return core.blame(device, Err(wire::invalid("a second greeting"))),
        Request::Ping => Response::Pong,
        Request::Offers => Response::Offers(
            blocking(move || {
                let mut offers = host.offers(&device);
                offers.retain(|offer| host.authorize(&device, offer.collection));
                wire::fit_offers(offers)
            })
            .await??,
        ),
        Request::Sync(bytes) => match blocking(move || host.sync(&device, &bytes)).await? {
            Ok(answer) if answer.len() <= MAX_SYNC_BYTES => Response::Sync(answer),
            Ok(answer) => {
                tracing::warn!(bytes = answer.len(), "an answer is too large to send");
                Response::Failed
            }
            Err(error) => {
                tracing::debug!(%device, %error, "an exchange was not answered");
                Response::Failed
            }
        },
        Request::Invite(bytes) => match blocking(move || host.accept_invitation(&device, &bytes)).await? {
            Ok(answer) => {
                link.welcome();
                Response::Invite(answer)
            }
            Err(error) => {
                tracing::debug!(%device, %error, "an invitation was refused");
                core.strike(device);
                Response::Refused
            }
        },
        Request::Manifest { collection, build } => return manifest(core, link, collection, build, send).await,
        Request::Availability { collection, blobs } => {
            core.blame(device, wire::check_blobs(&blobs, false))?;
            let bitmap =
                blocking(move || source(&*host, device, collection).map(|s| availability(&*s, &blobs))).await?;
            bitmap.map_or(Response::NotAvailable, Response::Availability)
        }
        Request::Fetch { collection, blobs } => {
            core.blame(device, wire::check_blobs(&blobs, true))?;
            // Content is accounted for on its own, from the same share.
            drop(held);
            return match blocking(move || source(&*host, device, collection)).await? {
                Some(source) => fetch(core, link, source, blobs, send).await,
                None => reply(core, &mut send, &Response::NotAvailable).await,
            };
        }
    };
    let result = reply(core, &mut send, &response).await;
    drop(held);
    result
}

fn source(host: &dyn crate::Host, device: DeviceId, collection: CollectionId) -> Option<Arc<dyn BlobSource>> {
    host.authorize(&device, collection).then(|| host.blobs_for(&device, collection)).flatten()
}

fn availability(source: &dyn BlobSource, blobs: &[BlobRef]) -> Vec<u8> {
    let mut bitmap = vec![0u8; blobs.len().div_ceil(8)];
    for (i, _) in blobs.iter().enumerate().filter(|(_, blob)| source.contains(blob)) {
        bitmap[i / 8] |= 1 << (i % 8);
    }
    bitmap
}

/// Sends buffers without copying them, under the upload limit. Gives up on a
/// peer that stops reading.
async fn transmit(core: &Core, send: &mut SendStream, buffers: impl IntoIterator<Item = Vec<u8>>) -> Result<()> {
    let idle = core.settings.request_timeout;
    let mut chunks: Vec<_> = buffers.into_iter().map(Into::into).collect();
    let mut rest = &mut chunks[..];
    if core.up.rate().is_none() {
        while !rest.is_empty() {
            let sent = within(idle, async { send.write_many_chunks(&mut rest).await.map_err(network) }).await?;
            core.up.charge(sent);
        }
        return Ok(());
    }
    for chunk in rest {
        while !chunk.is_empty() {
            let piece = chunk.split_to(chunk.len().min(core.up.piece()));
            core.up.take(piece.len()).await;
            let mut piece = [piece];
            let mut left = &mut piece[..];
            while !left.is_empty() {
                within(idle, async { send.write_many_chunks(&mut left).await.map_err(network) }).await?;
            }
        }
    }
    Ok(())
}

async fn reply(core: &Core, send: &mut SendStream, response: &Response) -> Result<()> {
    let frame = wire::encode(response)?;
    // Ahead of any content on the same connection.
    send.set_priority(1).map_err(network)?;
    if frame.len() <= SMALL_ANSWER {
        core.up.charge(frame.len());
        within(core.settings.request_timeout, async { send.write_all(&frame).await.map_err(network) }).await?;
    } else {
        transmit(core, send, [frame]).await?;
    }
    send.finish().map_err(network)
}

/// Sends a manifest, compressing it on the way. A device gets one at a time,
/// because each is held in memory as a whole.
async fn manifest(
    core: &Arc<Core>,
    link: &Arc<Link>,
    collection: CollectionId,
    build: BuildId,
    mut send: SendStream,
) -> Result<()> {
    let _own = link.share.manifests.acquire().await.map_err(network)?;
    let _place = core.manifests.acquire().await.map_err(network)?;
    let (host, device) = (core.host.clone(), link.device);
    let found = blocking(move || match host.authorize(&device, collection) {
        true => host.manifest_for(&device, collection, build),
        false => Ok(None),
    })
    .await?;
    let raw = match found {
        Ok(Some(raw)) => raw,
        Ok(None) => return reply(core, &mut send, &Response::NotAvailable).await,
        Err(error) => {
            tracing::warn!(%error, "could not provide version information");
            return reply(core, &mut send, &Response::Failed).await;
        }
    };
    transmit(core, &mut send, [wire::encode(&Response::Manifest { raw_len: raw.len() as u64 })?]).await?;
    let (queue, mut blocks) = mpsc::channel(2);
    let packing = blocking(move || -> io::Result<()> {
        let mut encoder = zstd::stream::write::Encoder::new(BlockWriter { queue, block: Vec::new() }, 1)?;
        encoder.write_all(&raw)?;
        encoder.finish()?.flush()
    });
    // Takes the receiver along, so that packing ends when sending fails.
    let stream = &mut send;
    let sending = async move {
        while let Some(block) = blocks.recv().await {
            transmit(core, stream, [block]).await?;
        }
        Ok(())
    };
    let (packed, sent) = tokio::join!(packing, sending);
    let result = sent.and(packed?.map_err(|e| Error::internal(format!("compression failed: {e}"))));
    match result {
        Ok(()) => send.finish().map_err(network),
        Err(error) => {
            // Merely dropping the stream would make it look complete.
            let _ = send.reset(VarInt::from_u32(1));
            Err(error)
        }
    }
}

/// Collects compressed output into blocks and hands them to the network.
struct BlockWriter {
    queue: mpsc::Sender<Vec<u8>>,
    block: Vec<u8>,
}

impl Write for BlockWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.block.extend_from_slice(bytes);
        if self.block.len() >= MANIFEST_BLOCK {
            self.flush()?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.block.is_empty() {
            return Ok(());
        }
        self.queue.blocking_send(std::mem::take(&mut self.block)).map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}

/// The zstd level for a link of `speed` bytes per second. On program files,
/// level 6 saves a tenth of the bytes compared to level 1 but manages only some
/// 50 MiB/s per thread, which would hold up a fast link.
fn level_for(speed: u64) -> i32 {
    const MIB: u64 = 1024 * 1024;
    match speed / MIB {
        ..25 => 6,
        25..100 => 3,
        _ => 1,
    }
}

/// Splits a request into runs that are read in one go.
fn runs(blobs: Vec<BlobRef>, bytes: u64) -> Vec<Vec<BlobRef>> {
    let mut runs: Vec<Vec<BlobRef>> = Vec::new();
    let mut room = 0;
    for blob in blobs {
        let size = u64::from(blob.len);
        match runs.last_mut() {
            Some(run) if size <= room => {
                run.push(blob);
                room -= size;
            }
            _ => {
                runs.push(vec![blob]);
                room = bytes.saturating_sub(size);
            }
        }
    }
    runs
}

/// Streams the requested blobs in order, reading ahead while sending.
async fn fetch(
    core: &Arc<Core>,
    link: &Arc<Link>,
    source: Arc<dyn BlobSource>,
    blobs: Vec<BlobRef>,
    mut send: SendStream,
) -> Result<()> {
    transmit(core, &mut send, [wire::encode(&Response::Blobs)?]).await?;
    let run_bytes = if core.settings.upload_readers > 1 { RUN_BYTES } else { RUN_BYTES_ONE_READER };
    let (queue, mut ready) = mpsc::channel(READ_AHEAD);
    let producer = async {
        let dull = Arc::new(AtomicU32::new(0));
        for run in runs(blobs, run_bytes) {
            let kib = (run.iter().map(|b| u64::from(b.len)).sum::<u64>() / 1024 + 1).min(u64::from(SERVE_KIB)) as u32;
            // Always in this order, and never while holding something else.
            let own = link.share.memory.clone().acquire_many_owned(kib.min(PEER_SERVE_KIB)).await;
            let all = core.serve_memory.clone().acquire_many_owned(kib).await;
            let (Ok(own), Ok(all), Ok(turn)) = (own, all, core.readers.clone().acquire_owned().await) else { return };
            let (source, dull) = (source.clone(), dull.clone());
            let level = level_for(link.speed().min(core.up.rate().unwrap_or(u64::MAX)));
            let buffers = tokio::task::spawn_blocking(move || load(&*source, &run, turn, level, &dull));
            if queue.send((buffers, own, all)).await.is_err() {
                return;
            }
        }
        drop(queue);
    };
    let consumer = async {
        while let Some((buffers, own, all)) = ready.recv().await {
            let buffers = buffers.await.map_err(|e| Error::internal(format!("reading failed: {e}")))?;
            transmit(core, &mut send, buffers).await?;
            drop((own, all));
        }
        send.finish().map_err(network)
    };
    // A failed consumer drops the producer, so nothing keeps reading.
    tokio::pin!(producer, consumer);
    tokio::select! {
        result = &mut consumer => result,
        () = &mut producer => consumer.await,
    }
}

/// Reads a run of blobs and encodes them: a header and a body for each. Others
/// may read as soon as this is done reading.
fn load(
    source: &dyn BlobSource,
    run: &[BlobRef],
    turn: OwnedSemaphorePermit,
    level: i32,
    dull: &AtomicU32,
) -> Vec<Vec<u8>> {
    let read = |blob: &BlobRef| match source.read(blob) {
        Ok(bytes) => Some(bytes).filter(|bytes| bytes.len() as u64 == u64::from(blob.len)),
        Err(error) => {
            tracing::debug!(%error, "a requested block is not readable");
            None
        }
    };
    let bodies: Vec<Option<Vec<u8>>> = run.iter().map(read).collect();
    drop(turn);
    let mut buffers = Vec::with_capacity(2 * run.len());
    for body in bodies {
        let (encoding, body) = match body {
            None => (ITEM_MISSING, Vec::new()),
            Some(bytes) => match compress(&bytes, level, dull) {
                Some(packed) => (ITEM_ZSTD, packed),
                None => (ITEM_RAW, bytes),
            },
        };
        buffers.push(wire::item_header(encoding, body.len()).to_vec());
        if !body.is_empty() {
            buffers.push(body);
        }
    }
    buffers
}

thread_local! {
    /// A compressor and its output buffer.
    static COMPRESSOR: RefCell<Option<(zstd::bulk::Compressor<'static>, Vec<u8>)>> = const { RefCell::new(None) };
}
/// Output buffers up to this size are kept for the next block.
const KEPT_BUFFER: usize = 1024 * 1024;

/// Compresses a block if that saves at least a tenth. `dull` counts blocks in a
/// row that did not shrink; already compressed content is then only sampled.
fn compress(bytes: &[u8], level: i32, dull: &AtomicU32) -> Option<Vec<u8>> {
    let streak = dull.load(Ordering::Relaxed);
    if streak >= 4 && !streak.is_multiple_of(16) {
        dull.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    let packed = COMPRESSOR.with_borrow_mut(|slot| {
        if slot.is_none() {
            *slot = zstd::bulk::Compressor::new(level).ok().map(|compressor| (compressor, Vec::new()));
        }
        let (compressor, output) = slot.as_mut()?;
        compressor.set_compression_level(level).ok()?;
        output.clear();
        output.reserve(zstd::zstd_safe::compress_bound(bytes.len()));
        let written = compressor.compress_to_buffer(bytes, output).ok()?;
        let packed = (written < bytes.len() / 10 * 9).then(|| output.clone());
        if output.capacity() > KEPT_BUFFER {
            *output = Vec::new();
        }
        packed
    });
    match packed {
        Some(_) => dull.store(0, Ordering::Relaxed),
        None => _ = dull.fetch_add(1, Ordering::Relaxed),
    }
    packed
}

#[cfg(test)]
mod tests {
    use udm_core::ContentHash;

    use super::*;

    #[test]
    fn runs_keep_order_and_respect_the_size() {
        let blob = |len| BlobRef { hash: ContentHash([0; 32]), len };
        let blobs: Vec<_> = [10, 20, 80, 5, 500, 1, 0, 99].map(blob).into();
        let runs = runs(blobs.clone(), 100);
        assert_eq!(runs.concat(), blobs);
        let sizes: Vec<Vec<u32>> = runs.iter().map(|run| run.iter().map(|b| b.len).collect()).collect();
        assert_eq!(sizes, [vec![10, 20], vec![80, 5], vec![500], vec![1, 0, 99]]);
        assert!(super::runs(Vec::new(), 100).is_empty());
    }

    #[test]
    fn slow_links_get_smaller_answers() {
        let program = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let size = |speed| {
            let blocks = program.chunks(BLOCK).take(100);
            blocks
                .map(|b| compress(b, level_for(speed), &AtomicU32::new(0)).map_or(b.len(), |p| p.len()))
                .sum::<usize>()
        };
        const BLOCK: usize = 64 * 1024;
        let (slow, medium, fast) = (size(1_000_000), size(50_000_000), size(u64::MAX));
        assert!(slow < medium && medium < fast, "{slow} {medium} {fast}");
    }

    #[test]
    fn dull_content_is_only_sampled() {
        let dull = AtomicU32::new(0);
        let noise = udm_core::testkit::random_bytes(1, 64 * 1024);
        assert!((0..100).all(|_| compress(&noise, 1, &dull).is_none()));
        // Within 16 blocks, compressible content is noticed again.
        let text = b"compressible ".repeat(5000);
        let skipped = (0..100).take_while(|_| compress(&text, 1, &dull).is_none()).count();
        assert!(skipped < 16, "{skipped}");
        assert!(compress(&text, 1, &dull).is_some());
    }
}
