//! What the threads of [`crate::refine`] do: read a part of a file and try to
//! make a delta of it.

use std::io::{self, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rayon::prelude::*;
use udm_core::{BlobRef, ContentHash, Error, ErrorKind, FileEntry, FileTree, OpContext, Result, TreeFile};
use zstd::bulk::Compressor;
use zstd::zstd_safe::{CParameter, ResetDirective};

use crate::compress::{Effort, compress};
use crate::instructions::DeltaWriter;
use crate::layout::{ChunkRun, Piece};
use crate::matching::{AnchorTable, BlockTable, OldBytes, match_blocks, match_bytes};
use crate::read_failed;
use crate::signature::FileSignature;

/// Added to the weight of every part, so that the number of tiny ones that wait
/// for a slow one is bounded too.
const PART_OVERHEAD: u64 = 128 << 10;
/// Buffers larger than this are not kept for the next part.
const KEPT: u64 = 8 << 20;

/// New content for which a delta is attempted.
pub(crate) struct Job<'a> {
    /// The files that get this content, by position in the plan, each with a
    /// base file of the content of `source`.
    pub files: Vec<(usize, &'a FileEntry)>,
    pub entry: &'a FileEntry,
    pub source: &'a FileEntry,
    /// Distinct blobs of the current plan entry.
    pub blobs: Vec<BlobRef>,
    /// Bytes that have to be matched.
    pub fresh: u64,
    /// Largest delta that can still be worth it.
    pub limit: usize,
    pub old: Old<'a>,
    /// Whether the last part compares the file as a whole.
    pub whole: bool,
    /// Set when no delta can succeed any more; the remaining parts are then
    /// skipped.
    pub given_up: AtomicBool,
}

pub(crate) enum Old<'a> {
    /// Each part reads the piece of the old file it probably came from.
    Near(&'a dyn FileTree),
    /// All parts search the whole old file.
    Whole(&'a dyn FileTree, Shared<OldFile>),
    /// Only the signature is known.
    Signed(&'a FileSignature, Shared<BlockTable<'a>>),
}

/// Made when it is first needed, and dropped with the last part of the file.
type Shared<T> = Mutex<Option<Arc<T>>>;

pub(crate) struct OldFile {
    bytes: Vec<u8>,
    table: AnchorTable,
}

impl Job<'_> {
    /// What stays in memory from the first to the last part.
    pub fn shared_weight(&self) -> u64 {
        match &self.old {
            Old::Whole(..) => self.source.size + AnchorTable::bytes_for(self.source.size),
            Old::Near(_) | Old::Signed(..) => 0,
        }
    }

    pub fn drop_shared(&self) {
        match &self.old {
            Old::Near(_) => {}
            Old::Whole(_, shared) => *shared.lock().unwrap_or_else(PoisonError::into_inner) = None,
            Old::Signed(_, shared) => *shared.lock().unwrap_or_else(PoisonError::into_inner) = None,
        }
    }

    pub fn give_up(&self) {
        self.given_up.store(true, Ordering::Relaxed);
    }

    pub fn is_given_up(&self) -> bool {
        self.given_up.load(Ordering::Relaxed)
    }

    fn changed(&self) -> Error {
        Error::new(ErrorKind::SourceChanged, format!("{} changed since it was scanned", self.entry.path))
    }

    /// Notes why there will be no delta for a file. Always `false`.
    fn unusable(&self) -> bool {
        tracing::warn!(path = %self.source.path, "the old folder does not hold this file as listed; no delta");
        false
    }
}

/// What one worker does at a time.
pub(crate) struct Part {
    pub job: usize,
    /// To be matched with the old file.
    pub pieces: Vec<Piece>,
    /// Whether to also compress the new file with the old one as its prefix.
    pub whole: bool,
    /// Whether to measure how well the new data compresses.
    pub sample: bool,
    pub first_of_job: bool,
    pub last_of_job: bool,
}

#[derive(Default)]
pub(crate) struct Attempt {
    /// Instructions for the pieces.
    pub matched: Vec<u8>,
    pub whole: Option<Vec<u8>>,
    pub new_bytes: u64,
    /// How many of them the old file has.
    pub found: u64,
    /// Bytes compressed as a sample, before and after.
    pub sample: (u64, u64),
}

pub(crate) fn fresh_bytes(pieces: &[Piece]) -> u64 {
    let len = |piece: &Piece| if let Piece::Fresh { new, .. } = piece { new.len } else { 0 };
    pieces.iter().map(len).sum()
}

/// Memory that a worker uses again for its next part.
#[derive(Default)]
pub(crate) struct Scratch {
    new: Vec<u8>,
    old: Vec<u8>,
    table: AnchorTable,
    compressor: Option<Compressor<'static>>,
}

pub(crate) struct Worker<'a> {
    pub target_files: &'a dyn FileTree,
    pub effort: Effort,
    pub ctx: &'a OpContext,
}

impl Worker<'_> {
    /// Without what the parts of the job share.
    pub fn weight(&self, job: &Job, part: &Part) -> u64 {
        let new = if part.whole {
            // The file, the result, and the tables of the compressor.
            4 * (job.entry.size + job.source.size)
        } else {
            let read = |run| surroundings(job, run).1 - surroundings(job, run).0;
            part.pieces.iter().map(|p| if let Piece::Fresh { new, .. } = p { read(new) } else { 0 }).sum()
        };
        let old = if matches!(job.old, Old::Near(_)) { old_bytes(&part.pieces) } else { 0 };
        PART_OVERHEAD + new + old
    }

    /// Reads what a part needs. `false` if the part is not needed any more, or
    /// its old file cannot be used.
    pub fn load(&self, scratch: &mut Scratch, job: &Job, part: &Part) -> Result<bool> {
        self.ctx.check()?;
        if job.is_given_up() {
            return Ok(false);
        }
        scratch.new.clear();
        scratch.old.clear();
        let mut near = match &job.old {
            Old::Near(files) => match open_old(*files, job)? {
                Some(file) => Some(file),
                None => return Ok(job.unusable()),
            },
            Old::Whole(files, shared) => {
                // Others that need the file wait here until it is ready.
                let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
                if job.is_given_up() {
                    return Ok(false);
                }
                if shared.is_none() {
                    let Some(old) = OldFile::load(*files, job)? else {
                        // Before the others get their turn, so that they do not try too.
                        job.give_up();
                        return Ok(job.unusable());
                    };
                    *shared = Some(Arc::new(old));
                }
                None
            }
            Old::Signed(..) => None,
        };
        let mut new = self.target_files.open(&job.entry.path).map_err(|e| match e.kind() {
            ErrorKind::NotFound => job.changed(),
            _ => e,
        })?;
        if part.whole && !append(&mut *new, 0, job.entry.size, &mut scratch.new)? {
            return Err(job.changed());
        }
        for piece in &part.pieces {
            let Piece::Fresh { new: run, old: windows, .. } = piece else { continue };
            let (from, to) = surroundings(job, run);
            if !part.whole && !append(&mut *new, from, to - from, &mut scratch.new)? {
                return Err(job.changed());
            }
            let Some(file) = &mut near else { continue };
            for window in windows {
                if !append(&mut **file, window.offset, window.len, &mut scratch.old)? {
                    return Ok(job.unusable());
                }
            }
        }
        Ok(true)
    }

    /// Makes the deltas of a loaded part. `None` if the old file turned out to
    /// be a different one.
    pub fn work(&self, scratch: &mut Scratch, job: &Job, part: &Part) -> Result<Option<Attempt>> {
        self.ctx.check()?;
        let mut attempt = Attempt::default();
        if !self.match_pieces(scratch, job, part, &mut attempt)? {
            job.unusable();
            return Ok(None);
        }
        if part.whole {
            if ContentHash::of(&scratch.new) != job.entry.hash {
                return Err(job.changed());
            }
            let Old::Whole(_, old) = &job.old else { return Err(Error::internal("the old file was not loaded")) };
            attempt.whole =
                prefix_delta(&loaded(old).bytes, &scratch.new, self.effort, job.limit, &mut scratch.compressor)?;
            if job.entry.size.max(job.source.size) > KEPT {
                *scratch = Scratch::default();
            }
        }
        Ok(Some(attempt))
    }

    /// `false` if the old bytes are not the expected ones.
    fn match_pieces(&self, scratch: &mut Scratch, job: &Job, part: &Part, attempt: &mut Attempt) -> Result<bool> {
        let mut writer = DeltaWriter::new(self.effort);
        let (mut new, mut near) = (&scratch.new[..], &scratch.old[..]);
        let whole = match &job.old {
            Old::Whole(_, shared) => Some(loaded(shared)),
            _ => None,
        };
        for piece in &part.pieces {
            let (run, windows, expected) = match piece {
                Piece::Known { offset, len } => {
                    writer.copy(*offset, *len)?;
                    continue;
                }
                Piece::Fresh { new, old, expected } => (new, old, *expected),
            };
            let (from, to) = surroundings(job, run);
            let around = if part.whole {
                &new[from as usize..to as usize]
            } else {
                let (around, rest) = new.split_at((to - from) as usize);
                new = rest;
                around
            };
            let wanted = (run.offset - from) as usize..(run.end() - from) as usize;
            let fresh = &around[wanted.clone()];
            if !verified(job.entry, run, fresh) {
                return Err(job.changed());
            }
            if part.sample {
                attempt.sample.0 += fresh.len() as u64;
                attempt.sample.1 += compress(fresh, self.effort)?.map_or(fresh.len(), |packed| packed.len()) as u64;
            }
            attempt.new_bytes += run.len;
            attempt.found += match &job.old {
                Old::Near(_) => {
                    let (bytes, rest) = near.split_at((windows[0].len + windows[1].len) as usize);
                    near = rest;
                    let seam = windows[0].len as usize;
                    if !verified(job.source, &windows[0], &bytes[..seam])
                        || !verified(job.source, &windows[1], &bytes[seam..])
                    {
                        return Ok(false);
                    }
                    scratch.table.index(bytes);
                    let offsets = [windows[0].offset, windows[1].offset];
                    let expected = expected.saturating_sub(offsets[0]) as usize;
                    let old = OldBytes { bytes, table: &scratch.table, offsets, seam, expected };
                    match_bytes(&old, around, &mut writer)?
                }
                Old::Whole(..) => {
                    let OldFile { bytes, table } = &**whole.as_ref().expect("taken above");
                    let old =
                        OldBytes { bytes, table, offsets: [0; 2], seam: bytes.len(), expected: expected as usize };
                    match_bytes(&old, around, &mut writer)?
                }
                Old::Signed(signature, table) => {
                    let table = {
                        // Made by one thread while the others wait for it.
                        let mut table = table.lock().unwrap_or_else(PoisonError::into_inner);
                        table.get_or_insert_with(|| Arc::new(BlockTable::new(signature))).clone()
                    };
                    match_blocks(&table, around, wanted, to == job.entry.size, &mut writer)?
                }
            };
        }
        attempt.matched = writer.finish()?;
        Ok(true)
    }
}

/// Bytes of the old file next to the pieces.
pub(crate) fn old_bytes(pieces: &[Piece]) -> u64 {
    let len = |piece: &Piece| if let Piece::Fresh { old, .. } = piece { old[0].len + old[1].len } else { 0 };
    pieces.iter().map(len).sum()
}

impl OldFile {
    /// `None` if the file is not there or not the one in the manifest.
    fn load(files: &dyn FileTree, job: &Job) -> Result<Option<Self>> {
        let Some(mut file) = open_old(files, job)? else { return Ok(None) };
        let mut bytes = Vec::new();
        if !append(&mut *file, 0, job.source.size, &mut bytes)? {
            return Ok(None);
        }
        let mut table = AnchorTable::default();
        let (true_to_manifest, ()) = rayon::join(
            || {
                let chunks: Vec<_> = job.source.located_chunks().collect();
                chunks
                    .par_iter()
                    .all(|(at, chunk)| ContentHash::of(&bytes[*at as usize..][..chunk.len as usize]) == chunk.hash)
            },
            || table.index(&bytes),
        );
        Ok(true_to_manifest.then_some(Self { bytes, table }))
    }
}

/// What `load` has prepared for this part.
fn loaded(shared: &Shared<OldFile>) -> Arc<OldFile> {
    shared.lock().unwrap_or_else(PoisonError::into_inner).clone().expect("kept until the last part is done")
}

fn open_old(files: &dyn FileTree, job: &Job) -> Result<Option<Box<dyn TreeFile>>> {
    match files.open(&job.source.path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The range of the new file to read for `run`: with signatures, blocks that
/// only partly lie in it must be recognised too.
fn surroundings(job: &Job, run: &ChunkRun) -> (u64, u64) {
    match &job.old {
        Old::Near(_) | Old::Whole(..) => (run.offset, run.end()),
        Old::Signed(signature, _) => {
            let around = u64::from(signature.block_size()) - 1;
            (run.offset.saturating_sub(around), (run.end() + around).min(job.entry.size))
        }
    }
}

/// Appends a range of a file. `false` if the file ends before it.
fn append(file: &mut dyn TreeFile, offset: u64, len: u64, into: &mut Vec<u8>) -> Result<bool> {
    if len == 0 {
        return Ok(true);
    }
    into.try_reserve(len as usize)
        .map_err(|_| Error::new(ErrorKind::LimitExceeded, "not enough memory to compare a file"))?;
    let start = into.len();
    into.resize(start + len as usize, 0);
    file.seek(SeekFrom::Start(offset)).map_err(read_failed)?;
    match file.read_exact(&mut into[start..]) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(read_failed(e)),
    }
}

/// Whether `bytes` are these chunks of `file`.
fn verified(file: &FileEntry, run: &ChunkRun, mut bytes: &[u8]) -> bool {
    file.chunks[run.chunks.clone()].iter().all(|chunk| {
        let (part, rest) = bytes.split_at(chunk.len as usize);
        bytes = rest;
        ContentHash::of(part) == chunk.hash
    })
}

/// A Zstandard frame of `new` that uses `old` as its prefix, unless it would be
/// larger than `limit`.
fn prefix_delta(
    old: &[u8],
    new: &[u8],
    effort: Effort,
    limit: usize,
    reused: &mut Option<Compressor<'static>>,
) -> Result<Option<Vec<u8>>> {
    let setup = |e: io::Error| Error::internal(format!("compression is not available: {e}"));
    let compressor = match reused {
        Some(compressor) => compressor,
        empty => {
            let mut compressor = Compressor::new(effort.level()).map_err(setup)?;
            compressor.set_parameter(CParameter::EnableLongDistanceMatching(true)).map_err(setup)?;
            empty.insert(compressor)
        }
    };
    // Large enough to reach every byte of the old file from any position.
    let window = (old.len() + new.len()).max(1024).next_power_of_two().ilog2();
    compressor.set_parameter(CParameter::WindowLog(window)).map_err(setup)?;
    let mut out = Vec::new();
    out.try_reserve_exact(limit)
        .map_err(|_| Error::new(ErrorKind::LimitExceeded, "not enough memory to compare a file"))?;
    if compressor.compress_to_buffer_with_prefix(new, &mut out, old).is_err() {
        // Larger than the limit. The frame has to be abandoned.
        let _ = compressor.context_mut().reset(ResetDirective::SessionOnly);
        return Ok(None);
    }
    out.shrink_to_fit();
    Ok(Some(out))
}
