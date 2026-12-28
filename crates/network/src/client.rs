//! Requests to a peer.

use std::io::{self, Read};
use std::sync::Arc;
use std::time::Duration;

use iroh::endpoint::{Connection, RecvStream, VarInt};
use tokio::sync::mpsc;
use udm_core::codec::decode_manifest;
use udm_core::{BuildId, CollectionId, DeviceId, Error, ErrorKind, Manifest, OpContext, Phase, Progress, Result};

use crate::peers::{Core, blocking, explain};
use crate::wire::{self, Request, Response, network, within};

/// Blocks of a received manifest that may wait to be unpacked.
const MANIFEST_QUEUE: usize = 16;

/// Abandons `work` as soon as the operation is cancelled.
pub(crate) async fn cancellable<T>(ctx: &OpContext, work: impl Future<Output = Result<T>>) -> Result<T> {
    ctx.check()?;
    let cancelled = async {
        while ctx.check().is_ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        result = work => result,
        () = cancelled => Err(Error::Cancelled),
    }
}

/// Sends a request on a new stream and reads the answer. Whatever follows the
/// answer is left in the returned stream. The caller decides whether an invalid
/// answer is held against the device.
pub(crate) async fn ask(core: &Core, connection: &Connection, request: &Request) -> Result<(Response, RecvStream)> {
    let idle = core.settings.request_timeout;
    let frame = wire::encode(request)?;
    let answer = async {
        let (mut send, mut recv) = within(idle, async { connection.open_bi().await.map_err(network) }).await?;
        // Ahead of any content we may be sending to the same device.
        send.set_priority(1).map_err(network)?;
        core.up.charge(frame.len());
        let mut rest = &frame[..];
        while !rest.is_empty() {
            let sent = within(idle, async { send.write(rest).await.map_err(network) }).await?;
            rest = &rest[sent..];
        }
        send.finish().map_err(network)?;
        let (response, size) = wire::read_message::<Response>(&mut recv, idle).await?;
        core.down.charge(size);
        Ok((response, recv))
    };
    answer.await.map_err(|error| explain(connection, error))
}

/// A request whose answer is a single message.
pub(crate) async fn call(core: &Arc<Core>, device: DeviceId, request: &Request) -> Result<Response> {
    let connection = core.connection(device).await?;
    let (response, mut recv) = ask(core, &connection, request).await?;
    let _ = recv.stop(VarInt::from_u32(0));
    Ok(response)
}

/// Turns an answer that does not fit the request into an error.
pub(crate) fn unexpected(response: &Response) -> Error {
    match response {
        Response::NotAvailable => Error::new(ErrorKind::NotFound, "the other device does not offer this"),
        Response::Refused => Error::new(ErrorKind::Unauthorized, "the other device refused"),
        Response::Failed => network("the other device could not answer"),
        _ => wire::invalid("an answer to a different question"),
    }
}

/// Fetches, unpacks and validates a manifest. It is unpacked while it arrives,
/// so only the manifest itself is ever held in memory.
pub(crate) async fn manifest(
    core: &Arc<Core>,
    device: DeviceId,
    collection: CollectionId,
    build: BuildId,
    ctx: &OpContext,
) -> Result<Manifest> {
    let connection = core.connection(device).await?;
    let (response, mut recv) = ask(core, &connection, &Request::Manifest { collection, build }).await?;
    let Response::Manifest { raw_len } = response else { return Err(unexpected(&response)) };
    let limit = wire::manifest_limit(raw_len)?;

    let (queue, blocks) = mpsc::channel::<Vec<u8>>(MANIFEST_QUEUE);
    let report = ctx.clone();
    let unpacking = blocking(move || unpack(Blocks { blocks, block: Vec::new(), at: 0 }, raw_len, build, &report));
    let receiving = async {
        let idle = core.settings.request_timeout;
        let mut total = 0;
        loop {
            let mut block = vec![0; core.down.piece()];
            let Some(read) = within(idle, async { recv.read(&mut block).await.map_err(network) }).await? else {
                break;
            };
            block.truncate(read);
            total += read as u64;
            if total > limit {
                return Err(wire::invalid("more data than announced"));
            }
            core.down.take(read).await;
            // The reader stops early only if it found something wrong.
            if queue.send(block).await.is_err() {
                break;
            }
        }
        drop(queue);
        Ok(())
    };
    let (received, unpacked) = tokio::join!(receiving, unpacking);
    // A broken connection also cuts the manifest short, which is not the
    // sender's mistake.
    received.map_err(|error| explain(&connection, error))?;
    unpacked?
}

/// The blocks of a channel as one stream.
struct Blocks {
    blocks: mpsc::Receiver<Vec<u8>>,
    block: Vec<u8>,
    at: usize,
}

impl Read for Blocks {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.at == self.block.len() {
            let Some(next) = self.blocks.blocking_recv() else { return Ok(0) };
            (self.block, self.at) = (next, 0);
        }
        let count = buffer.len().min(self.block.len() - self.at);
        buffer[..count].copy_from_slice(&self.block[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

fn unpack(packed: impl Read, raw_len: u64, build: BuildId, ctx: &OpContext) -> Result<Manifest> {
    let damaged = |_| wire::invalid("damaged version information");
    let mut progress = Progress::new(Phase::Downloading);
    progress.total_bytes = Some(raw_len);
    // Grows with what really arrives; the announced size is not trusted.
    let mut raw = Vec::new();
    let mut decoder = zstd::stream::read::Decoder::new(packed).map_err(damaged)?.take(raw_len + 1);
    while decoder.by_ref().take(1024 * 1024).read_to_end(&mut raw).map_err(damaged)? > 0 {
        ctx.check()?;
        progress.done_bytes = (raw.len() as u64).min(raw_len);
        ctx.report(progress.clone());
    }
    if raw.len() as u64 != raw_len {
        return Err(wire::invalid("version information of the wrong size"));
    }
    let manifest = decode_manifest(&raw)?;
    if manifest.build_id() != build {
        return Err(Error::new(ErrorKind::Corrupted, "the other device sent a different version than asked for"));
    }
    Ok(manifest)
}
