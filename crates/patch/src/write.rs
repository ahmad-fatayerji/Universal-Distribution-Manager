//! Writing containers: beside the output first, and into place when complete.

use std::ops::Range;
use std::path::Path;

use serde::Serialize;
use tempfile::TempPath;
use udm_core::blob::verify_blob;
use udm_core::codec::encode_framed;
use udm_core::{BlobRef, ContentHash, Error, ErrorKind, OpContext, Phase, Progress, Result};
use udm_delta::{Effort, Ordered, compress};

use crate::direct::DirectFile;
use crate::layout::{
    BLOCK_TARGET, BlockRecord, FEATURE_ZSTD, PRELUDE_BYTES, Prelude, Table, block_ratio_ok, meta_ratio_ok,
};

/// Content held at once: raw, and compressed until it is written.
const BUDGET: u64 = 192 << 20;

/// What happens to a file that has the output's name when the container is
/// complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Existing {
    Replace,
    /// It stays, and writing fails.
    Keep,
}

/// A container being written beside its destination. Dropping it before
/// [`ContainerWriter::finish`] removes the partial file.
pub(crate) struct ContainerWriter<'a> {
    output: &'a Path,
    existing: Existing,
    file: DirectFile,
    temporary: TempPath,
    payload_end: u64,
    features: u32,
}

impl<'a> ContainerWriter<'a> {
    pub fn new(output: &'a Path, existing: Existing) -> Result<Self> {
        // Not a file that Windows regards as temporary: that would outlast the
        // renaming, and backup programs skip such files.
        let (mut file, temporary) = tempfile::Builder::new()
            .prefix(".udm-")
            .suffix(".partial")
            .make_in(folder_of(output), DirectFile::create)
            .map_err(Error::io("could not create", output))?
            .into_parts();
        file.append(&[0; PRELUDE_BYTES]).map_err(Error::io("could not write", output))?;
        Ok(Self { output, existing, file, temporary, payload_end: PRELUDE_BYTES as u64, features: 0 })
    }

    /// Writes `blobs`, which must be distinct, grouped into blocks.
    ///
    /// `read` appends the bytes of a range of blobs. It runs on many threads,
    /// each with its own `state`, or on one at a time with `one_reader`. The
    /// bytes are checked, compressed and hashed on all cores and written in
    /// order.
    pub fn pack<S>(
        &mut self,
        blobs: Vec<BlobRef>,
        effort: Effort,
        one_reader: bool,
        ctx: &OpContext,
        state: impl Fn() -> S + Sync,
        read: impl Fn(&mut S, Range<usize>, &mut Vec<u8>) -> Result<()> + Sync,
    ) -> Result<Table> {
        let groups = group(&blobs);
        let mut progress = Progress::new(Phase::Compressing);
        progress.total_bytes = Some(groups.iter().map(|g| g.size).sum());
        let mut blocks = Vec::with_capacity(groups.len());
        let ordered = Ordered { threads: effort.threads(), budget: BUDGET, one_reader };
        ordered.run(
            groups.len(),
            // The compressed form comes on top, and is never larger.
            |at| groups[at].size * 2,
            || (state(), Vec::new()),
            |(state, raw), at| {
                ctx.check()?;
                let group = &groups[at];
                raw.clear();
                raw.try_reserve_exact(group.size as usize)
                    .map_err(|_| Error::new(ErrorKind::LimitExceeded, "not enough memory to pack the data"))?;
                read(state, group.blobs.clone(), raw)
            },
            |(_, raw), at, ()| {
                ctx.check()?;
                pack_block(raw, &blobs[groups[at].blobs.clone()], effort)
            },
            |at, (record, stored)| {
                self.file.append(&stored).map_err(Error::io("could not write", self.output))?;
                self.payload_end += stored.len() as u64;
                if record.stored_len < record.raw_len {
                    self.features |= FEATURE_ZSTD;
                }
                blocks.push(record);
                progress.done_bytes += groups[at].size;
                ctx.report(progress.clone());
                Ok(groups[at].size * 2)
            },
        )?;
        Ok(Table { blocks, blobs })
    }

    /// Appends the metadata, completes the prelude and moves the file into
    /// place once it is on disk. Returns its size.
    pub fn finish(
        mut self,
        magic: [u8; 8],
        meta_magic: [u8; 8],
        meta_version: u16,
        meta: &impl Serialize,
        features: u32,
        ctx: &OpContext,
    ) -> Result<u64> {
        let raw = encode_framed(meta_magic, meta_version, meta)?;
        // Mostly hashes: trying harder takes long and finds nothing.
        let packed = compress::compress(&raw, Effort::Balanced)?
            .filter(|packed| meta_ratio_ok(raw.len() as u64, packed.len() as u64));
        self.features |= features | if packed.is_some() { FEATURE_ZSTD } else { 0 };
        let stored = packed.as_deref().unwrap_or(&raw);
        let prelude = Prelude {
            features: self.features,
            meta_offset: self.payload_end,
            meta_len: stored.len() as u64,
            meta_raw_len: raw.len() as u64,
            meta_hash: ContentHash::of(stored),
        };
        let failed = |e| Error::io("could not write", self.output)(e);
        self.file.append(stored).map_err(failed)?;
        let file = self.file.finish(&prelude.encode(magic)).map_err(failed)?;
        ctx.check()?;
        udm_platform::sync(&file, self.output)?;
        drop(file);
        match self.existing {
            Existing::Replace => udm_platform::replace_file(&self.temporary, self.output)?,
            // The file system decides, so nothing can appear there in between.
            Existing::Keep => udm_platform::move_new(&self.temporary, self.output, true)
                .map_err(Error::io("could not save", self.output))?,
        }
        Ok(self.payload_end + prelude.meta_len)
    }
}

pub(crate) fn folder_of(output: &Path) -> &Path {
    output.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// Consecutive blobs that share a block, and their raw size.
struct Group {
    blobs: Range<usize>,
    size: u64,
}

fn group(blobs: &[BlobRef]) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for (at, blob) in blobs.iter().enumerate() {
        let len = u64::from(blob.len);
        match groups.last_mut() {
            Some(group) if group.size + len <= BLOCK_TARGET => {
                group.blobs.end = at + 1;
                group.size += len;
            }
            _ => groups.push(Group { blobs: at..at + 1, size: len }),
        }
    }
    groups
}

/// Checks the content of a block and returns its record and the bytes to store.
/// `raw` is emptied, or taken where it is stored as it is.
fn pack_block(raw: &mut Vec<u8>, blobs: &[BlobRef], effort: Effort) -> Result<(BlockRecord, Vec<u8>)> {
    let mut rest = &raw[..];
    for blob in blobs {
        let (part, after) = rest
            .split_at_checked(blob.len as usize)
            .ok_or_else(|| Error::internal("a block is shorter than its contents"))?;
        rest = after;
        verify_blob(blob, part)
            .map_err(|_| Error::new(ErrorKind::SourceChanged, "the files changed since they were scanned"))?;
    }
    let raw_len = raw.len() as u32;
    let packed = compress::compress(raw, effort)?.filter(|p| block_ratio_ok(u64::from(raw_len), p.len() as u64));
    let stored = match packed {
        Some(packed) => {
            // A buffer that held an unusually large blob is not worth keeping.
            raw.clear();
            raw.shrink_to(BLOCK_TARGET as usize);
            packed
        }
        None => std::mem::take(raw),
    };
    let hash = ContentHash::of(&stored);
    Ok((BlockRecord { stored_len: stored.len() as u32, raw_len, blobs: blobs.len() as u32, hash }, stored))
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::random_bytes;

    use super::*;

    #[test]
    fn blobs_share_blocks_up_to_the_target_size() {
        let blob = |len: u64| BlobRef { hash: ContentHash::of(&len.to_le_bytes()), len: len as u32 };
        let sizes = |lens: &[u64]| -> Vec<(usize, u64)> {
            let blobs: Vec<_> = lens.iter().map(|&len| blob(len)).collect();
            group(&blobs).iter().map(|g| (g.blobs.len(), g.size)).collect()
        };
        let t = BLOCK_TARGET;
        assert_eq!(sizes(&[]), []);
        assert_eq!(sizes(&[1]), [(1, 1)]);
        assert_eq!(sizes(&[t - 1, 1, 1]), [(2, t), (1, 1)]);
        assert_eq!(sizes(&[5, t * 20, 5, 6]), [(1, 5), (1, t * 20), (2, 11)]);
    }

    fn write(output: &Path, existing: Existing) -> Result<u64> {
        let ctx = OpContext::detached();
        let mut writer = ContainerWriter::new(output, existing).unwrap();
        let data = random_bytes(1, 5000);
        let blobs = vec![BlobRef { hash: ContentHash::of(&data), len: 5000 }];
        let read = |(): &mut (), _, into: &mut Vec<u8>| {
            into.extend_from_slice(&data);
            Ok(())
        };
        let table = writer.pack(blobs, Effort::Fast, false, &ctx, || (), read).unwrap();
        assert_eq!(std::fs::read_dir(folder_of(output)).unwrap().count(), 2);
        writer.finish(*b"12345678", *b"12345678", 1, &table, 0, &ctx)
    }

    #[test]
    fn a_failure_while_writing_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("taken");
        // The output cannot be replaced: it is a folder that is not empty.
        std::fs::create_dir(&output).unwrap();
        std::fs::write(output.join("inside"), "x").unwrap();
        for existing in [Existing::Replace, Existing::Keep] {
            assert!(write(&output, existing).is_err());
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
            assert!(output.join("inside").exists());
            assert!(ContainerWriter::new(&dir.path().join("no/such/folder/file"), existing).is_err());
        }
    }

    #[test]
    fn a_file_with_the_same_name_is_replaced_only_where_that_is_wanted() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("file");
        std::fs::write(&output, "somebody's").unwrap();
        let Err(Error::Io { source, .. }) = write(&output, Existing::Keep) else { panic!("it was replaced") };
        assert_eq!(source.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&output).unwrap(), b"somebody's");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        let size = write(&output, Existing::Replace).unwrap();
        assert_eq!(std::fs::metadata(&output).unwrap().len(), size);
    }
}
