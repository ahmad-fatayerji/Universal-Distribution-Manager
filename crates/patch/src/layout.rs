//! The fixed prelude, the block and blob tables, and their bounds.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use udm_core::limits::{MAX_BLOB_BYTES, MAX_CHUNKS, MAX_MANIFEST_BYTES};
use udm_core::{BlobRef, ContentHash, Error, ErrorKind, Result};

pub(crate) const PATCH_MAGIC: [u8; 8] = *b"UDMPATCH";
pub(crate) const ADDON_MAGIC: [u8; 8] = *b"UDMADDON";
pub(crate) const FORMAT_VERSION: u16 = 1;
pub(crate) const PRELUDE_BYTES: usize = 104;
const HASHED_BYTES: usize = 72;

/// Some blocks or the metadata are Zstandard frames.
pub(crate) const FEATURE_ZSTD: u32 = 1;
/// The plan uses Zstandard prefix deltas.
pub(crate) const FEATURE_PREFIX_DELTA: u32 = 2;
/// The plan uses rolling-checksum deltas.
pub(crate) const FEATURE_ROLLING_DELTA: u32 = 4;
const KNOWN_FEATURES: u32 = FEATURE_ZSTD | FEATURE_PREFIX_DELTA | FEATURE_ROLLING_DELTA;

/// Blobs are gathered into blocks of at most this size. Twice as much would save
/// less than 1 %, and cost twice as much for every blob read out of order.
pub(crate) const BLOCK_TARGET: u64 = 2 * 1024 * 1024;
/// Largest block that holds more than one blob.
pub(crate) const MAX_GROUP: u64 = 8 * 1024 * 1024;
const MAX_META: u64 = MAX_MANIFEST_BYTES + (1 << 30);

/// Whether a compressed block may claim to expand this much. Zstandard cannot
/// exceed about 32 768 to 1.
pub(crate) fn block_ratio_ok(raw: u64, stored: u64) -> bool {
    raw <= stored.saturating_mul(40_000).saturating_add(64 * 1024)
}

/// The same for the metadata. It is mostly hashes and compresses little, so a
/// small file that claims a lot of it is not a real one. Writers store metadata
/// uncompressed where this would not hold.
pub(crate) fn meta_ratio_ok(raw: u64, stored: u64) -> bool {
    raw <= stored.saturating_mul(8).saturating_add(8 << 20)
}

fn bad(what: &str) -> Error {
    Error::malformed(format!("the file is damaged: {what}"))
}

pub(crate) struct Prelude {
    pub features: u32,
    pub meta_offset: u64,
    pub meta_len: u64,
    pub meta_raw_len: u64,
    pub meta_hash: ContentHash,
}

impl Prelude {
    pub fn encode(&self, magic: [u8; 8]) -> [u8; PRELUDE_BYTES] {
        let mut out = [0u8; PRELUDE_BYTES];
        out[..8].copy_from_slice(&magic);
        out[8..10].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
        out[12..16].copy_from_slice(&self.features.to_le_bytes());
        out[16..24].copy_from_slice(&self.meta_offset.to_le_bytes());
        out[24..32].copy_from_slice(&self.meta_len.to_le_bytes());
        out[32..40].copy_from_slice(&self.meta_raw_len.to_le_bytes());
        out[40..HASHED_BYTES].copy_from_slice(&self.meta_hash.0);
        let check = ContentHash::of(&out[..HASHED_BYTES]);
        out[HASHED_BYTES..].copy_from_slice(&check.0);
        out
    }

    /// Checks everything that can be known before reading further.
    pub fn decode(bytes: &[u8; PRELUDE_BYTES], magic: [u8; 8], file_len: u64) -> Result<Self> {
        if bytes[..8] != magic {
            return Err(Error::malformed("this is not the expected kind of file"));
        }
        let number = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight bytes"));
        let version = u16::from_le_bytes([bytes[8], bytes[9]]);
        if version != FORMAT_VERSION {
            return Err(Error::new(
                ErrorKind::Unsupported,
                format!("the file uses format version {version}, which this app cannot read"),
            ));
        }
        if ContentHash::of(&bytes[..HASHED_BYTES]).0 != bytes[HASHED_BYTES..] {
            return Err(bad("its header does not match its checksum"));
        }
        let features = u32::from_le_bytes(bytes[12..16].try_into().expect("four bytes"));
        if bytes[10..12] != [0, 0] || features & !KNOWN_FEATURES != 0 {
            return Err(Error::new(ErrorKind::Unsupported, "the file needs a newer version of this app"));
        }
        let prelude = Self {
            features,
            meta_offset: number(16),
            meta_len: number(24),
            meta_raw_len: number(32),
            meta_hash: ContentHash(bytes[40..HASHED_BYTES].try_into().expect("32 bytes")),
        };
        if prelude.meta_offset < PRELUDE_BYTES as u64
            || prelude.meta_offset.checked_add(prelude.meta_len) != Some(file_len)
        {
            return Err(bad("it is cut short or has extra data"));
        }
        let (raw, stored) = (prelude.meta_raw_len, prelude.meta_len);
        if raw > MAX_META || stored > raw || !meta_ratio_ok(raw, stored) {
            return Err(Error::new(ErrorKind::LimitExceeded, "the version information is too large"));
        }
        Ok(prelude)
    }
}

/// One block of the payload. Blocks follow the prelude without gaps, and a
/// block is compressed exactly when `stored_len < raw_len`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct BlockRecord {
    pub stored_len: u32,
    pub raw_len: u32,
    /// How many entries of the blob table lie in this block, in order.
    pub blobs: u32,
    /// Of the stored bytes.
    pub hash: ContentHash,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Table {
    pub blocks: Vec<BlockRecord>,
    pub blobs: Vec<BlobRef>,
}

#[derive(Clone, Copy)]
pub(crate) struct BlobAt {
    pub block: u32,
    pub offset: u32,
    pub len: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct BlockAt {
    pub offset: u64,
    /// Position of its first blob in [`Index::order`].
    pub first_blob: usize,
    pub record: BlockRecord,
}

/// A checked table: where everything is.
pub(crate) struct Index {
    pub blocks: Vec<BlockAt>,
    /// As they lie in the blocks.
    pub order: Vec<BlobRef>,
    pub blobs: HashMap<ContentHash, BlobAt>,
}

impl Index {
    pub fn blobs_of(&self, block: &BlockAt) -> &[BlobRef] {
        &self.order[block.first_blob..][..block.record.blobs as usize]
    }
}

impl Table {
    /// Offsets are implied by the order, so ranges can neither overlap nor
    /// leave the file; this checks the sizes and that they add up.
    pub fn index(self, prelude: &Prelude) -> Result<Index> {
        if self.blobs.len() > MAX_CHUNKS || self.blocks.len() > self.blobs.len() {
            return Err(Error::new(ErrorKind::LimitExceeded, "the file lists too many data blocks"));
        }
        let mut blocks = Vec::with_capacity(self.blocks.len());
        let mut blobs = HashMap::with_capacity(self.blobs.len());
        let mut first_blob = 0;
        let mut offset = PRELUDE_BYTES as u64;
        for (number, record) in self.blocks.iter().enumerate() {
            let (raw, stored) = (u64::from(record.raw_len), u64::from(record.stored_len));
            let sized = stored > 0
                && stored <= raw
                && raw <= MAX_BLOB_BYTES
                && (record.blobs == 1 || raw <= MAX_GROUP)
                && block_ratio_ok(raw, stored);
            let inside = self.blobs[first_blob..].get(..record.blobs as usize).filter(|b| sized && !b.is_empty());
            let inside = inside.ok_or_else(|| bad("a data block has impossible sizes"))?;
            let mut at = 0u64;
            for blob in inside {
                if blob.len == 0 || u64::from(blob.len) > raw - at {
                    return Err(bad("a data block holds more than it can"));
                }
                let place = BlobAt { block: number as u32, offset: at as u32, len: blob.len };
                if blobs.insert(blob.hash, place).is_some() {
                    return Err(bad("data is listed twice"));
                }
                at += u64::from(blob.len);
            }
            if at != raw {
                return Err(bad("a data block is not filled"));
            }
            blocks.push(BlockAt { offset, first_blob, record: *record });
            first_blob += inside.len();
            offset += stored;
        }
        if first_blob != self.blobs.len() || offset != prelude.meta_offset {
            return Err(bad("the data tables do not add up"));
        }
        Ok(Index { blocks, order: self.blobs, blobs })
    }
}
