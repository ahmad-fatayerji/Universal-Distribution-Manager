//! Rebuilding every changed file in the work folder, verifying originals and
//! keeping history, on several threads.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;

use udm_core::plan::DeltaCodec;
use udm_core::{
    BlobRef, BlobSink, BlobSource, ContentHash, Error, ErrorKind, FilePlan, OpContext, Phase, RelPath, Result, Segment,
};
use udm_platform::{FileStamp, SafeRoot, file_stamp, set_read_only};

use crate::env::{Drive, Env};
use crate::fsutil::{entry, source_changed};
use crate::journal::{Job, Record, Transaction};
use crate::pool::{self, Budget};
use crate::progress::Tally;
use crate::source::{Output, Pace, SourcePass, hash_of, open, read_failed, read_range};

/// Open source files a thread keeps around; plans reuse few sources in a row.
const OPEN_SOURCES: usize = 8;
/// Memory all threads together may use for deltas and large blocks of data.
const DATA_MEMORY: u64 = 256 << 20;
/// Blocks of data below this size are not worth accounting for.
const SMALL_BLOB: u32 = 1 << 20;

/// Files below this size take next to no time.
const SMALL_FILE: u64 = 1 << 20;

/// What staging established about the files it read and wrote, so that later
/// steps recognise them without reading them again. Lost when the process ends.
pub(crate) struct Proofs {
    /// The state in which each original was read and found correct.
    originals: Vec<OnceLock<FileStamp>>,
    /// Modification time of each file that was rebuilt and found correct.
    staged: Vec<OnceLock<u64>>,
}

impl Proofs {
    pub fn new(record: &Record) -> Self {
        Self {
            originals: record.originals.iter().map(|_| OnceLock::new()).collect(),
            staged: record.jobs.iter().map(|_| OnceLock::new()).collect(),
        }
    }

    pub fn original(&self, index: usize) -> Option<&FileStamp> {
        self.originals[index].get()
    }

    pub fn staged(&self, index: usize) -> Option<u64> {
        self.staged[index].get().copied()
    }
}

pub(crate) struct Staging<'a> {
    pub root: &'a SafeRoot,
    pub transaction: &'a Transaction,
    pub record: &'a Record<'a>,
    pub blobs: &'a dyn BlobSource,
    pub history: Option<&'a dyn BlobSink>,
    pub env: &'a Env,
    pub drive: Drive,
    pub ctx: &'a OpContext,
}

#[derive(Clone, Copy)]
enum Item {
    Job(usize),
    /// Check, and keep, an original that no job reads in full.
    Verify(usize),
}

/// Buffers and handles a thread reuses from file to file.
#[derive(Default)]
struct Scratch {
    block: Vec<u8>,
    write: Vec<u8>,
    sources: Sources,
}

/// The files a thread copied from last, still open.
#[derive(Default)]
struct Sources(Vec<(RelPath, File, Pace)>);

impl Sources {
    fn get(&mut self, root: &SafeRoot, path: &RelPath, drive: Drive) -> Result<(&File, Pace)> {
        let found = match self.0.iter().position(|(known, ..)| known == path) {
            Some(at) => self.0.remove(at),
            None => {
                if self.0.len() == OPEN_SOURCES {
                    self.0.remove(0);
                }
                let (file, stamp) = open(root, path)?;
                (path.clone(), file, Pace::new(drive, stamp.size))
            }
        };
        self.0.push(found);
        let (_, file, pace) = self.0.last().expect("just pushed");
        Ok((file, *pace))
    }
}

struct Shared<'a> {
    proofs: &'a Proofs,
    /// Bytes are those of files that are rebuilt and of originals that are only
    /// read.
    tally: Tally<'a>,
    /// Which original each job reads in full, so that its verification needs no
    /// read of its own.
    claims: Vec<Option<usize>>,
    memory: Budget,
}

/// Memory needed to decode a delta, besides the buffers every thread has.
fn decode_memory(codec: DeltaCodec, source: u64, delta: &BlobRef, target: u64) -> u64 {
    let delta = u64::from(delta.len);
    match codec {
        // The whole old file, and a window over the new one.
        DeltaCodec::ZstdPrefix => delta.saturating_add(source).saturating_add(target),
        DeltaCodec::Rolling => delta,
    }
}

impl<'a> Staging<'a> {
    /// Recognises files that an earlier, interrupted run rebuilt completely.
    pub fn recover(&self, proofs: &Proofs) -> Result<()> {
        pool::for_each(self.drive.threads, self.record.jobs.len(), |index, block: &mut Vec<u8>| {
            self.ctx.check()?;
            let job = &self.record.jobs[index];
            if job.moved.is_none()
                && let Some(modified) = self.recover_one(index, job, block)?
            {
                _ = proofs.staged[index].set(modified);
            }
            Ok(())
        })
    }

    fn recover_one(&self, index: usize, job: &Job, block: &mut Vec<u8>) -> Result<Option<u64>> {
        let staged = self.transaction.staged(index);
        if !entry(&staged)?.is_some_and(|m| m.is_file() && m.len() == job.size) {
            return Ok(None);
        }
        set_read_only(&staged, false)?;
        let file = OpenOptions::new().read(true).write(true).open(&staged);
        let file = file.map_err(Error::io("could not open", &staged))?;
        let failed = |e| Error::io("could not read", &staged)(e);
        if hash_of(&file, job.size, self.drive, block, failed, |_| self.ctx.check())? != job.hash {
            return Ok(None);
        }
        // The earlier run may have died before flushing.
        self.seal(&file, &staged, job).map(Some)
    }

    /// Rebuilds every file that `proofs` does not list yet, and proves every
    /// original unchanged.
    pub fn run(&self, proofs: &Proofs) -> Result<()> {
        let claims = self.claims();
        let claimed: HashSet<usize> = claims.iter().filter_map(|c| *c).collect();
        let expected = |index: usize| self.record.originals[index].expected.map_or(0, |(_, size)| size);
        let jobs = self.record.jobs.iter().enumerate().map(|(index, job)| (Item::Job(index), job.size));
        let rest = (0..self.record.originals.len())
            .filter(|index| self.record.originals[*index].expected.is_some() && !claimed.contains(index))
            .map(|index| (Item::Verify(index), expected(index)));
        let mut items: Vec<(Item, u64)> = jobs.chain(rest).collect();
        if self.drive.threads > 1 {
            // Large files first, or the last one would run while the other
            // threads have nothing left to do. Small ones stay in order, which
            // spreads neighbours over the shards. A hard disk prefers path
            // order throughout.
            items.sort_by_key(|(_, size)| Reverse(*size / SMALL_FILE));
        }

        let total = items.iter().fold(0u64, |sum, (_, size)| sum.saturating_add(*size));
        let shared = Shared {
            proofs,
            claims,
            tally: Tally::new(self.ctx, Phase::Rebuilding, Some(total), self.record.jobs.len()),
            memory: Budget::new(DATA_MEMORY),
        };
        shared.tally.begin();
        pool::for_each(self.drive.threads, items.len(), |index, scratch: &mut Scratch| {
            self.ctx.check()?;
            match items[index].0 {
                Item::Job(index) => self.job(index, &shared, scratch),
                Item::Verify(index) => self.verify(index, &shared, scratch, true),
            }
        })
    }

    fn claims(&self) -> Vec<Option<usize>> {
        let originals: HashMap<&RelPath, usize> = self
            .record
            .originals
            .iter()
            .enumerate()
            .filter(|(_, o)| o.expected.is_some())
            .map(|(i, o)| (&o.path, i))
            .collect();
        let mut taken: HashSet<usize> = self.record.jobs.iter().filter_map(|j| j.moved.map(|m| m as usize)).collect();
        let claim = |job: &Job| {
            if let Some(moved) = job.moved {
                return Some(moved as usize);
            }
            let wanted = match job.plan.as_ref() {
                FilePlan::CopyOf { source, .. } | FilePlan::Delta { source, .. } => originals.get(source),
                // Modified in place: reuse mostly comes from the file itself.
                FilePlan::Assemble { path, segments } => originals
                    .get(path)
                    .filter(|_| segments.iter().any(|s| matches!(s, Segment::Local { source, .. } if source == path))),
            };
            wanted.copied().filter(|&index| taken.insert(index))
        };
        self.record.jobs.iter().map(claim).collect()
    }

    fn job(&self, index: usize, shared: &Shared, scratch: &mut Scratch) -> Result<()> {
        let job = &self.record.jobs[index];
        let claim = shared.claims[index];
        let done = shared.proofs.staged(index).is_some();
        if job.moved.is_none() && !done {
            self.rebuild(index, job, claim, shared, scratch)?;
        } else {
            if done {
                shared.tally.add(job.size, job.plan.path())?;
            }
            if let Some(original) = claim {
                self.verify(original, shared, scratch, !done)?;
            }
        }
        shared.tally.file_done(job.plan.path());
        Ok(())
    }

    fn pass(&self, index: usize) -> Result<SourcePass<'a>> {
        SourcePass::open(self.root, &self.record.originals[index], self.history, self.env, self.drive, self.ctx)
    }

    fn verify(&self, index: usize, shared: &Shared, scratch: &mut Scratch, count: bool) -> Result<()> {
        let mut pass = self.pass(index)?;
        let block = &mut scratch.block;
        let path = &pass.original.path;
        pass.advance(u64::MAX, block, |data| if count { shared.tally.add(data.len() as u64, path) } else { Ok(()) })?;
        _ = shared.proofs.originals[index].set(pass.finish(block)?);
        Ok(())
    }

    /// Applies attributes and hands the content to the drive. The transaction
    /// makes all files durable at once before it touches the first original.
    fn seal(&self, file: &File, path: &Path, job: &Job) -> Result<u64> {
        if job.attributes.is_read_only() {
            let mut permissions = file.metadata().map_err(Error::io("could not inspect", path))?.permissions();
            permissions.set_readonly(true);
            file.set_permissions(permissions).map_err(Error::io("could not change attributes of", path))?;
        }
        self.env.step()?;
        if self.drive.ordered {
            udm_platform::write_out(file).map_err(Error::io("could not save", path))?;
        } else {
            udm_platform::sync(file, path)?;
        }
        Ok(file_stamp(file).map_err(Error::io("could not inspect", path))?.modified)
    }

    fn rebuild(
        &self,
        index: usize,
        job: &Job,
        claim: Option<usize>,
        shared: &Shared,
        scratch: &mut Scratch,
    ) -> Result<()> {
        let path = job.plan.path();
        let staged = self.transaction.staged(index);
        self.env.step()?;
        let Scratch { block, write, sources } = scratch;
        let mut output = self.create(&staged, job.size, write)?;
        let mut pass = claim.map(|index| self.pass(index)).transpose()?;
        let failed_write = |e| Error::io("could not write", &staged)(e);

        match job.plan.as_ref() {
            FilePlan::CopyOf { source: from, .. } => {
                self.copy(from, 0..job.size, &mut pass, sources, block, &mut |data| {
                    output.push(data).map_err(failed_write)?;
                    shared.tally.add(data.len() as u64, path)
                })?;
            }
            FilePlan::Assemble { segments, .. } => {
                for segment in segments {
                    match segment {
                        Segment::Local { source: from, offset, len } => {
                            self.copy(from, *offset..offset + len, &mut pass, sources, block, &mut |data| {
                                output.push(data).map_err(failed_write)?;
                                shared.tally.add(data.len() as u64, path)
                            })?;
                        }
                        Segment::Blob(blob) => {
                            let _share = (blob.len >= SMALL_BLOB).then(|| shared.memory.take(blob.len.into()));
                            output.push(&self.blob(blob)?).map_err(failed_write)?;
                            shared.tally.add(blob.len.into(), path)?;
                        }
                    }
                }
            }
            FilePlan::Delta { source: from, source_hash, codec, delta, .. } => {
                // The source must be proven before it is decoded against.
                let size = match pass.take() {
                    Some(pass) => {
                        let stamp = pass.finish(block)?;
                        if let Some(original) = claim {
                            _ = shared.proofs.originals[original].set(stamp);
                        }
                        stamp.size
                    }
                    None => self.expect_content(from, *source_hash, block)?,
                };
                let _share = shared.memory.take(decode_memory(*codec, size, delta, job.size));
                let bytes = self.blob(delta)?;
                let mut base = open(self.root, from)?.0;
                udm_delta::decode(*codec, &mut base, &bytes, job.size, &mut output)?;
                shared.tally.add(job.size, path)?;
            }
        }
        if let (Some(pass), Some(original)) = (pass, claim) {
            _ = shared.proofs.originals[original].set(pass.finish(block)?);
        }

        let (file, hash, written) = output.finish().map_err(failed_write)?;
        if written != job.size || hash != job.hash {
            return Err(self.diagnose(job, block));
        }
        _ = shared.proofs.staged[index].set(self.seal(&file, &staged, job)?);
        Ok(())
    }

    fn blob(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        let bytes = self.blobs.read(blob)?;
        if bytes.len() as u64 == u64::from(blob.len) {
            Ok(bytes)
        } else {
            Err(Error::new(ErrorKind::Corrupted, "a data block has the wrong length"))
        }
    }

    /// Proves the content of a file that stays where it is. Returns its size.
    fn expect_content(&self, path: &RelPath, expected: ContentHash, block: &mut Vec<u8>) -> Result<u64> {
        let (file, stamp) = open(self.root, path)?;
        let actual = hash_of(&file, stamp.size, self.drive, block, read_failed(self.root, path), |_| self.ctx.check())?;
        if actual == expected { Ok(stamp.size) } else { Err(source_changed(path)) }
    }

    /// Tells a changed source file apart from bad data.
    fn diagnose(&self, job: &Job, block: &mut Vec<u8>) -> Error {
        let mut paths = Vec::new();
        match job.plan.as_ref() {
            FilePlan::CopyOf { source, .. } | FilePlan::Delta { source, .. } => paths.push(source),
            FilePlan::Assemble { segments, .. } => paths.extend(segments.iter().filter_map(|s| match s {
                Segment::Local { source, .. } => Some(source),
                Segment::Blob(_) => None,
            })),
        }
        paths.sort_unstable();
        paths.dedup();
        let originals = self.record.originals.iter().filter_map(|o| Some((&o.path, o.expected?.0)));
        let known: HashMap<_, _> =
            originals.chain(self.record.sources.iter().map(|(path, hash)| (path, *hash))).collect();
        for path in paths {
            if let Some(expected) = known.get(path)
                && let Err(error) = self.expect_content(path, *expected, block)
            {
                return error;
            }
        }
        Error::new(ErrorKind::Corrupted, format!("{} could not be rebuilt correctly", job.plan.path()))
    }

    /// Creates a staged file. What an interrupted run left there is deleted
    /// rather than opened, so that nothing planted in its place is written
    /// through.
    fn create<'b>(&self, path: &Path, size: u64, buffer: &'b mut Vec<u8>) -> Result<Output<'b>> {
        let pace = Pace::new(self.drive, size);
        let file = match pace.create(path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                set_read_only(path, false)?;
                fs::remove_file(path).map_err(Error::io("could not remove", path))?;
                pace.create(path)
            }
            result => result,
        };
        let file = file.map_err(Error::io("could not create", path))?;
        Output::new(file, size, pace, buffer).map_err(Error::io("could not reserve space for", path))
    }

    /// Copies a range of a source, through the verification pass where it lies
    /// ahead of what that has read.
    fn copy(
        &self,
        path: &RelPath,
        range: Range<u64>,
        pass: &mut Option<SourcePass<'_>>,
        sources: &mut Sources,
        block: &mut Vec<u8>,
        each: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let Range { start, end } = range;
        let failed = read_failed(self.root, path);
        match pass {
            Some(pass) if &pass.original.path == path => {
                let behind = pass.position.min(end);
                read_range(&pass.file, start, behind, pass.pace, block, failed, &mut *each)?;
                pass.advance(start, block, |_| Ok(()))?;
                pass.advance(end, block, each)
            }
            _ => {
                let (file, pace) = sources.get(self.root, path, self.drive)?;
                read_range(file, start, end, pace, block, failed, each)
            }
        }
    }
}
