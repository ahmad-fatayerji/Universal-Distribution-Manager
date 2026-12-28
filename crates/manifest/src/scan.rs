//! Turning a folder into a [`Manifest`].

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use parking_lot::Mutex;
use udm_core::limits::{MAX_FILE_BYTES, MAX_FILES};
use udm_core::scope::ScopeMatcher;
use udm_core::{
    ChunkingParams, Error, ErrorKind, FileAttributes, FileEntry, Manifest, OpContext, Phase, Progress, RelPath, Result,
};
use udm_platform::{FileStamp, SafeRoot};

use crate::cache::{CacheEntry, ScanCache, ScanRecord};
use crate::meter::Meter;
use crate::pool;
use crate::read::{Content, Job, Outcome, Request};
use crate::steady::{self, Steady};
use crate::walk::{self, Listed, Listing};

/// Cache writes are grouped into transactions of about this many files or chunks.
const BATCH_FILES: usize = 4000;
const BATCH_CHUNKS: usize = 100_000;

pub struct ScanOptions<'a> {
    pub scope: &'a ScopeMatcher,
    pub chunking: ChunkingParams,
    /// Skips reading files that have not changed since they were last read.
    pub cache: Option<&'a dyn ScanCache>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanStats {
    /// Tracked files and their total size.
    pub files: u64,
    pub bytes: u64,
    /// Files whose content was read, as opposed to taken from the cache.
    pub read_files: u64,
    pub read_bytes: u64,
}

#[derive(Debug)]
pub struct ScanResult {
    pub manifest: Manifest,
    pub excluded_files: u64,
    /// A few of the excluded paths, to show the user.
    pub excluded_examples: Vec<RelPath>,
    /// Paths that cannot be tracked, with a plain reason. Nothing is dropped
    /// without appearing here or in the excluded count.
    pub unsupported: Vec<(String, String)>,
    pub stats: ScanStats,
}

/// Takes a stable snapshot of the folder. Fails with
/// [`ErrorKind::SourceChanged`] if files keep changing while being read, or are
/// added, removed or changed before the scan ends.
///
/// The manifest describes one moment, the one after the last file was read:
/// every file is inspected before and after it, and must not have changed in
/// between. That holds for files whose content comes from the cache as well.
/// If all of it does, the moment is the one before the first inspection, because
/// the cache only knows files that had not changed for a while.
pub fn scan(root: &Path, options: &ScanOptions, ctx: &OpContext) -> Result<ScanResult> {
    options.chunking.validate()?;
    ctx.check()?;
    ctx.report(Progress::new(Phase::Discovering));
    let safe = SafeRoot::open(root)?;
    let threads = pool::threads(root);
    let listing = walk::list(&safe, Some(options.scope), threads, ctx)?;
    if listing.files.len() > MAX_FILES {
        return Err(Error::new(ErrorKind::LimitExceeded, "the folder has too many files"));
    }
    let restamp = |path: &RelPath| safe.stamp(path).map_err(|e| gone(path, e));
    // The listing can lag behind a program that still has a file open, so sizes
    // and times are only ever taken from here.
    let mut stamps = pool::for_each(&listing.files, threads, |file| {
        ctx.check()?;
        let stamp = restamp(&file.path)?;
        if stamp.size > MAX_FILE_BYTES {
            return Err(Error::new(ErrorKind::LimitExceeded, format!("{} is too large", file.path)));
        }
        Ok(stamp)
    })?;
    let paths: Vec<&RelPath> = listing.files.iter().map(|f| &f.path).collect();
    let bytes = stamps.iter().map(|s| s.size).sum();
    let meter = Meter::new(ctx, Phase::Scanning, paths.len(), bytes);

    let mut contents: Vec<Option<Content>> = std::iter::repeat_with(|| None).take(paths.len()).collect();
    if let Some(cache) = options.cache {
        let files: Vec<_> = paths.iter().copied().zip(stamps.iter().copied()).collect();
        cache.recall(safe.path(), options.chunking, &files, &mut |index, known| {
            contents[index] = Some(Content { hash: known.hash, chunks: known.chunks() });
        });
        let known = || contents.iter().zip(&stamps).filter(|(content, _)| content.is_some());
        if let Some(last) = contents.iter().rposition(Option::is_some) {
            meter.add(known().map(|(_, stamp)| stamp.size).sum(), known().count() as u64, paths[last])?;
        }
    }

    let notebook = Notebook::new(&safe, options);
    let missing: Vec<_> = stamps.iter().copied().enumerate().filter(|(index, _)| contents[*index].is_none()).collect();
    let all_known = missing.is_empty();
    let result = steady::read_until_steady(
        &Request {
            root: &safe,
            chunking: Some(options.chunking),
            threads,
            meter: &meter,
            on_read: &|job, content| notebook.add(job, content),
        },
        ctx,
        &paths,
        missing,
        |path| restamp(path).map(Some),
    );
    // What was read is worth remembering even if the scan then fails.
    notebook.flush();
    let Steady { read, restless } = result?;
    match restless.into_iter().next() {
        None => {}
        Some((_, Outcome::InUse(error))) => return Err(error),
        Some((index, _)) => return Err(changed(paths[index], "keeps changing while it is read")),
    }
    for (index, stamp, content) in read {
        stamps[index] = stamp;
        contents[index] = Some(content);
    }

    verify_listing(&safe, options, &listing, threads, ctx)?;
    if !all_known {
        verify_files(&safe, &paths, &stamps, threads, ctx)?;
    }

    let stats = ScanStats {
        files: paths.len() as u64,
        bytes: stamps.iter().map(|s| s.size).sum(),
        read_files: notebook.read_files.into_inner(),
        read_bytes: notebook.read_bytes.into_inner(),
    };
    let entry = |((file, stamp), content): ((Listed, FileStamp), Option<Content>)| {
        let content = content.ok_or_else(|| Error::internal("a file was not read"))?;
        let attributes = if file.read_only { FileAttributes::READ_ONLY } else { FileAttributes::default() };
        Ok(FileEntry { path: file.path, size: stamp.size, hash: content.hash, attributes, chunks: content.chunks })
    };
    let files = listing.files.into_iter().zip(stamps).zip(contents).map(entry).collect::<Result<_>>()?;
    let manifest = Manifest::new(options.chunking, files, listing.empty_dirs)?;
    if let Some(cache) = options.cache {
        remember(cache, &safe, options.scope, &manifest, listing.ignored);
    }
    Ok(ScanResult {
        manifest,
        excluded_files: listing.excluded_files,
        excluded_examples: listing.excluded_examples,
        unsupported: listing.unsupported,
        stats,
    })
}

/// Collects what was read, for the cache and the statistics.
struct Notebook<'a> {
    root: &'a SafeRoot,
    options: &'a ScanOptions<'a>,
    started: u64,
    batch: Mutex<Batch>,
    /// After one failure, trying again for every batch would only cost time.
    cache_failed: AtomicBool,
    read_files: AtomicU64,
    read_bytes: AtomicU64,
}

#[derive(Default)]
struct Batch {
    entries: Vec<CacheEntry>,
    chunks: usize,
}

impl<'a> Notebook<'a> {
    fn new(root: &'a SafeRoot, options: &'a ScanOptions<'a>) -> Self {
        Self {
            root,
            options,
            started: steady::now_ticks(),
            batch: Mutex::default(),
            cache_failed: AtomicBool::new(options.cache.is_none()),
            read_files: AtomicU64::new(0),
            read_bytes: AtomicU64::new(0),
        }
    }

    fn add(&self, job: &Job, content: &Content) {
        self.read_files.fetch_add(1, Ordering::Relaxed);
        self.read_bytes.fetch_add(job.stamp.size, Ordering::Relaxed);
        if self.cache_failed.load(Ordering::Relaxed) || !steady::is_lasting(&job.stamp, self.started) {
            return;
        }
        let entry =
            CacheEntry { path: job.path.clone(), stamp: job.stamp, hash: content.hash, chunks: content.chunks.clone() };
        let full = {
            let mut batch = self.batch.lock();
            batch.chunks += entry.chunks.len();
            batch.entries.push(entry);
            (batch.entries.len() >= BATCH_FILES || batch.chunks >= BATCH_CHUNKS).then(|| std::mem::take(&mut *batch))
        };
        if let Some(batch) = full {
            self.store(&batch.entries);
        }
    }

    fn flush(&self) {
        let batch = std::mem::take(&mut *self.batch.lock());
        self.store(&batch.entries);
    }

    fn store(&self, entries: &[CacheEntry]) {
        let Some(cache) = self.options.cache else { return };
        if !entries.is_empty()
            && !self.cache_failed.load(Ordering::Relaxed)
            && let Err(error) = cache.store(self.root.path(), self.options.chunking, entries)
        {
            tracing::warn!(%error, "the scan cache could not be updated");
            self.cache_failed.store(true, Ordering::Relaxed);
        }
    }
}

fn remember(cache: &dyn ScanCache, root: &SafeRoot, scope: &ScopeMatcher, manifest: &Manifest, ignored: Vec<String>) {
    let present: Vec<&RelPath> = manifest.files.iter().map(|f| &f.path).collect();
    let absent = scope.only().unwrap_or_default();
    let record = ScanRecord {
        only: scope.only().is_some(),
        absent: absent.iter().filter(|p| manifest.file(p).is_none()).cloned().collect(),
        ignored,
    };
    if let Err(error) = cache.finish(root.path(), &present, &record) {
        tracing::warn!(%error, "the scan cache could not be updated");
    }
}

/// Fails unless the folder still has the same files and folders.
fn verify_listing(
    root: &SafeRoot,
    options: &ScanOptions,
    before: &Listing,
    threads: usize,
    ctx: &OpContext,
) -> Result<()> {
    let after = walk::list(root, Some(options.scope), threads, ctx)?;
    let differing = before.files.iter().zip(&after.files).find(|(a, b)| a.path != b.path);
    let longer = if before.files.len() > after.files.len() { &before.files } else { &after.files };
    let path = match differing {
        Some((a, b)) => Some((&a.path).min(&b.path)),
        None => longer.get(before.files.len().min(after.files.len())).map(|f| &f.path),
    };
    if let Some(path) = path {
        return Err(changed(path, "was added or removed while the folder was read"));
    }
    if before.empty_dirs != after.empty_dirs || before.unsupported != after.unsupported {
        return Err(Error::new(ErrorKind::SourceChanged, "folders changed while the folder was read"));
    }
    Ok(())
}

/// Fails unless every file is still in the state it was read in.
fn verify_files(
    root: &SafeRoot,
    paths: &[&RelPath],
    stamps: &[FileStamp],
    threads: usize,
    ctx: &OpContext,
) -> Result<()> {
    let meter = Meter::new(ctx, Phase::Verifying, stamps.len(), stamps.iter().map(|s| s.size).sum());
    let jobs: Vec<_> = paths.iter().zip(stamps).collect();
    pool::for_each(&jobs, threads, |&(path, stamp)| {
        if root.stamp(path).map_err(|e| gone(path, e))? != *stamp {
            return Err(changed(path, "changed while the folder was read"));
        }
        meter.add(stamp.size, 1, path)
    })?;
    Ok(())
}

fn changed(path: &RelPath, what: &str) -> Error {
    Error::new(ErrorKind::SourceChanged, format!("{path} {what}"))
}

/// A listed file that can no longer be opened as a file has changed.
fn gone(path: &RelPath, error: Error) -> Error {
    match error.kind() {
        ErrorKind::NotFound | ErrorKind::UnsafePath => {
            changed(path, "was removed or replaced while the folder was read")
        }
        _ => error,
    }
}
