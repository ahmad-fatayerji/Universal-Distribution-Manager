//! Reading a container: everything but the payload is checked on open.

use std::fs::File;
use std::path::{Path, PathBuf};

use udm_core::blob::verify_blob;
use udm_core::limits::MAX_BLOB_BYTES;
use udm_core::{BlobRef, BlobSource, ContentHash, Error, ErrorKind, OpContext, Phase, Progress, Result};
use udm_delta::{Effort, Ordered, compress};
use udm_platform::seek_penalty;

use crate::cache::BlockCache;
use crate::layout::{BLOCK_TARGET, BlockAt, Index, MAX_GROUP, PRELUDE_BYTES, Prelude, Table};
use crate::positional::read_exact_at;

/// Content held at once while verifying.
const VERIFY_BUDGET: u64 = 128 << 20;

/// Two blocks for every thread that may be reading, within bounds.
fn cache_bytes() -> usize {
    (Effort::Fast.threads() * 2 * BLOCK_TARGET as usize).clamp(32 << 20, 128 << 20)
}

/// A file whose prelude and metadata bytes have been checked.
pub(crate) struct Opened {
    file: File,
    path: PathBuf,
    pub prelude: Prelude,
    /// The unpacked metadata record.
    pub meta: Vec<u8>,
}

impl Opened {
    pub fn open(path: &Path, magic: [u8; 8]) -> Result<Self> {
        let failed = |e| Error::io("could not read", path)(e);
        let file = File::open(path).map_err(Error::io("could not open", path))?;
        let len = file.metadata().map_err(failed)?.len();
        if len < PRELUDE_BYTES as u64 {
            return Err(Error::malformed("the file is cut short"));
        }
        let mut bytes = [0u8; PRELUDE_BYTES];
        read_exact_at(&file, &mut bytes, 0).map_err(failed)?;
        let prelude = Prelude::decode(&bytes, magic, len)?;
        let stored = read_range(&file, path, prelude.meta_offset, prelude.meta_len)?;
        if ContentHash::of(&stored) != prelude.meta_hash {
            return Err(Error::new(ErrorKind::Corrupted, "the file's information is damaged"));
        }
        let meta = if prelude.meta_len == prelude.meta_raw_len {
            stored
        } else {
            compress::decompress(&stored, prelude.meta_raw_len as usize)?
        };
        Ok(Self { file, path: path.to_owned(), prelude, meta })
    }

    pub fn into_container(self, table: Table) -> Result<Container> {
        let index = table.index(&self.prelude)?;
        Ok(Container { file: self.file, path: self.path, index, cache: BlockCache::new(cache_bytes()) })
    }
}

fn read_range(file: &File, path: &Path, offset: u64, len: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len as usize)
        .map_err(|_| Error::new(ErrorKind::LimitExceeded, "not enough memory to read the file"))?;
    bytes.resize(len as usize, 0);
    read_exact_at(file, &mut bytes, offset).map_err(Error::io("could not read", path))?;
    Ok(bytes)
}

/// The payload of an opened container, a [`BlobSource`] usable from many
/// threads at once.
pub(crate) struct Container {
    file: File,
    path: PathBuf,
    index: Index,
    cache: BlockCache,
}

impl Container {
    pub fn holds(&self, blob: &BlobRef) -> bool {
        self.index.blobs.get(&blob.hash).is_some_and(|at| at.len == blob.len)
    }

    fn stored(&self, block: &BlockAt) -> Result<Vec<u8>> {
        read_range(&self.file, &self.path, block.offset, u64::from(block.record.stored_len))
    }

    /// Checks the stored bytes of a block and unpacks them.
    fn unpack(block: &BlockAt, stored: Vec<u8>) -> Result<Vec<u8>> {
        if ContentHash::of(&stored) != block.record.hash {
            return Err(Error::new(ErrorKind::Corrupted, "the file's data is damaged"));
        }
        if block.record.stored_len == block.record.raw_len {
            Ok(stored)
        } else {
            compress::decompress(&stored, block.record.raw_len as usize)
        }
    }

    /// Reads the whole payload once and checks every block and blob on all
    /// cores.
    pub fn verify(&self, ctx: &OpContext) -> Result<()> {
        let blocks = &self.index.blocks;
        let mut progress = Progress::new(Phase::Verifying);
        progress.total_bytes = Some(blocks.iter().map(|b| u64::from(b.record.stored_len)).sum());
        let ordered = Ordered {
            threads: Effort::Fast.threads(),
            budget: VERIFY_BUDGET,
            one_reader: seek_penalty(&self.path) == Some(true),
        };
        let weight = |at: usize| u64::from(blocks[at].record.stored_len) + u64::from(blocks[at].record.raw_len);
        ordered.run(
            blocks.len(),
            weight,
            || (),
            |(), at| {
                ctx.check()?;
                self.stored(&blocks[at])
            },
            |(), at, stored| {
                let bytes = Self::unpack(&blocks[at], stored)?;
                let mut rest = &bytes[..];
                self.index.blobs_of(&blocks[at]).iter().try_for_each(|blob| {
                    let (part, after) = rest.split_at(blob.len as usize);
                    rest = after;
                    verify_blob(blob, part)
                })
            },
            |at, ()| {
                progress.done_bytes += u64::from(blocks[at].record.stored_len);
                ctx.report(progress.clone());
                Ok(weight(at))
            },
        )
    }
}

impl BlobSource for Container {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.holds(blob)
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        if u64::from(blob.len) > MAX_BLOB_BYTES {
            return Err(Error::new(ErrorKind::LimitExceeded, "a data block is too large"));
        }
        let at = self
            .index
            .blobs
            .get(&blob.hash)
            .filter(|at| at.len == blob.len)
            .ok_or_else(|| Error::new(ErrorKind::MissingData, "the file does not contain a needed data block"))?;
        let block = &self.index.blocks[at.block as usize];
        let size = block.record.raw_len as usize;
        let load = || Self::unpack(block, self.stored(block)?);
        let bytes = if block.record.blobs == 1 && size as u64 > MAX_GROUP {
            // One large blob, usually a delta: nothing to share, and nothing to copy.
            load()?
        } else {
            self.cache.get(at.block, size, load)?[at.offset as usize..][..at.len as usize].to_vec()
        };
        verify_blob(blob, &bytes)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With fewer blocks than readers, each blob read would drop the block that
    /// another thread is about to use again.
    #[test]
    fn the_cache_has_room_for_a_block_of_every_thread() {
        let threads = Effort::Fast.threads().min(64);
        assert!(cache_bytes() >= threads * BLOCK_TARGET as usize);
    }
}
