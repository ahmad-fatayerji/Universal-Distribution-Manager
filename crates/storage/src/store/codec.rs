//! How one chunk is stored: as it is, or compressed when that pays. Compressors
//! and buffers are kept per thread.

use std::cell::{Cell, RefCell};
use std::thread::LocalKey;

use udm_core::blob::verify_blob;
use udm_core::{BlobRef, Error, Result};

pub(crate) const RAW: u8 = 0;
pub(crate) const ZSTD: u8 = 1;
/// Fast enough to keep up with an SSD on a few cores.
const LEVEL: i32 = 1;
/// Buffers larger than this are not kept; common chunks are far smaller.
const KEEP: usize = 4 << 20;

type Compressor = zstd::bulk::Compressor<'static>;
type Decompressor = zstd::bulk::Decompressor<'static>;
type Buffer = LocalKey<Cell<Vec<u8>>>;

thread_local! {
    static COMPRESSOR: RefCell<Option<Compressor>> = const { RefCell::new(None) };
    static DECOMPRESSOR: RefCell<Option<Decompressor>> = const { RefCell::new(None) };
    static PACKED: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
    static UNPACKED: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
}

/// Lends the thread's buffer, with whatever is in it.
fn with<T>(buffer: &'static Buffer, work: impl FnOnce(&mut Vec<u8>) -> T) -> T {
    let mut bytes = buffer.take();
    let result = work(&mut bytes);
    if bytes.capacity() <= KEEP {
        buffer.set(bytes);
    }
    result
}

fn failed(cause: std::io::Error) -> Error {
    Error::internal(format!("compression failed: {cause}"))
}

/// Calls `write` with the codec and the bytes to store. Compression must save
/// at least a sixteenth to be worth undoing on every read.
pub(crate) fn encode<T>(bytes: &[u8], write: impl FnOnce(u8, &[u8]) -> Result<T>) -> Result<T> {
    with(&PACKED, |buffer| {
        let size = COMPRESSOR.with_borrow_mut(|slot| {
            let compressor = match slot {
                Some(ready) => ready,
                None => slot.insert(Compressor::new(LEVEL).map_err(failed)?),
            };
            buffer.clear();
            buffer.reserve(zstd::zstd_safe::compress_bound(bytes.len()));
            compressor.compress_to_buffer(bytes, buffer).map_err(failed)
        })?;
        let pays = size < bytes.len() - bytes.len() / 16;
        if pays { write(ZSTD, buffer) } else { write(RAW, bytes) }
    })
}

/// Reads and undoes [`encode`]: `fill` gets a buffer of `stored` bytes to fill.
/// The inner result is `None` if they cannot be decoded to exactly `len` bytes.
pub(crate) fn decode_with<E>(
    codec: u8,
    stored: usize,
    len: usize,
    fill: impl FnOnce(&mut [u8]) -> std::result::Result<(), E>,
) -> std::result::Result<Option<Vec<u8>>, E> {
    if codec == RAW {
        // Straight to where it is wanted.
        let mut bytes = vec![0u8; stored];
        fill(&mut bytes)?;
        return Ok((stored == len).then_some(bytes));
    }
    with(&PACKED, |buffer| {
        buffer.resize(stored, 0);
        fill(buffer)?;
        let mut bytes = Vec::new();
        Ok((codec == ZSTD && unpack(buffer, len, &mut bytes)).then_some(bytes))
    })
}

/// Whether the stored bytes still are this chunk.
pub(crate) fn is_intact(blob: &BlobRef, codec: u8, stored: &[u8]) -> bool {
    match codec {
        RAW => verify_blob(blob, stored).is_ok(),
        ZSTD => with(&UNPACKED, |bytes| unpack(stored, blob.len as usize, bytes) && verify_blob(blob, bytes).is_ok()),
        _ => false,
    }
}

/// Decompresses into `out`, replacing what it holds. False unless that gives
/// exactly `len` bytes; never allocates for more.
fn unpack(stored: &[u8], len: usize, out: &mut Vec<u8>) -> bool {
    out.clear();
    out.reserve_exact(len);
    DECOMPRESSOR.with_borrow_mut(|slot| {
        if slot.is_none() {
            *slot = Decompressor::new().ok();
        }
        slot.as_mut().is_some_and(|d| d.decompress_to_buffer(stored, out).is_ok_and(|size| size == len))
    })
}
