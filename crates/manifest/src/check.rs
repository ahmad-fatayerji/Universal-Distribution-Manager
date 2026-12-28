//! Comparing a folder on disk with a manifest.

use std::collections::HashSet;
use std::path::Path;

use udm_core::scope::ScopeMatcher;
use udm_core::{ContentHash, ErrorKind, Manifest, OpContext, Phase, RelPath, Result};
use udm_platform::{FileStamp, SafeRoot, is_link};

use crate::cache::{ScanCache, ScanRecord};
use crate::meter::Meter;
use crate::read::{Content, Job, Outcome, Request};
use crate::steady::{self, Steady};
use crate::{pool, walk};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckResult {
    /// Present, but with different content, or changing all the time.
    pub modified: Vec<RelPath>,
    /// Not there, or no longer an ordinary file reached without links.
    pub missing: Vec<RelPath>,
    /// Tracked files that the manifest does not have.
    pub extra: Vec<RelPath>,
    /// Tracked places that cannot be judged, such as links, with a plain reason.
    pub unsupported: Vec<(String, String)>,
    pub checked_files: u64,
    /// Bytes read. Files whose size already differs are not read.
    pub checked_bytes: u64,
}

impl CheckResult {
    /// Every file of the manifest is there with the right content. Extra files
    /// do not count against this.
    pub fn is_intact(&self) -> bool {
        self.modified.is_empty() && self.missing.is_empty()
    }
}

/// Reads every byte of every file in the manifest. Ignores any cache.
pub fn check(root: &Path, manifest: &Manifest, scope: &ScopeMatcher, ctx: &OpContext) -> Result<CheckResult> {
    ctx.check()?;
    let safe = SafeRoot::open(root)?;
    let threads = pool::threads(root);
    let listing = walk::list(&safe, Some(scope), threads, ctx)?;
    let extra = extra_files(manifest, listing.files.into_iter().map(|f| f.path));

    let files = &manifest.files;
    let present = |path: &RelPath| existing(&safe, path);
    let stamps = pool::for_each(files, threads, |entry| {
        ctx.check()?;
        present(&entry.path)
    })?;
    let meter = Meter::new(ctx, Phase::Verifying, files.len(), manifest.total_size());
    let mut readable = Vec::with_capacity(files.len());
    for ((index, entry), stamp) in files.iter().enumerate().zip(stamps) {
        match stamp {
            Some(stamp) if stamp.size == entry.size => readable.push((index, stamp)),
            _ => meter.add(entry.size, 1, &entry.path)?,
        }
    }
    let paths: Vec<&RelPath> = files.iter().map(|f| &f.path).collect();
    let on_read = |_: &Job, _: &Content| {};
    let request = Request { root: &safe, chunking: None, threads, meter: &meter, on_read: &on_read };
    let Steady { read, restless } = steady::read_until_steady(&request, ctx, &paths, readable, present)?;
    if let Some(Outcome::InUse(error)) = restless.into_iter().map(|(_, o)| o).find(|o| matches!(o, Outcome::InUse(_))) {
        return Err(error);
    }

    let mut found: Vec<Option<ContentHash>> = vec![None; files.len()];
    let mut result = CheckResult { extra, unsupported: listing.unsupported, ..CheckResult::default() };
    for (index, stamp, content) in read {
        result.checked_bytes += stamp.size;
        found[index] = Some(content.hash);
    }
    for (entry, hash) in files.iter().zip(found) {
        result.checked_files += 1;
        if hash == Some(entry.hash) {
            continue;
        }
        // Looked up again, because it may have gone since the first look.
        let list =
            if hash.is_some() || present(&entry.path)?.is_some() { &mut result.modified } else { &mut result.missing };
        list.push(entry.path.clone());
    }
    Ok(result)
}

/// The stamp of an ordinary file, or `None` if there is none at this path.
fn existing(root: &SafeRoot, path: &RelPath) -> Result<Option<FileStamp>> {
    match root.stamp(path) {
        Ok(stamp) => Ok(Some(stamp)),
        Err(error) if matches!(error.kind(), ErrorKind::UnsafePath | ErrorKind::NotFound) => Ok(None),
        // A folder in the file's place cannot be opened either.
        Err(error) => match root.metadata(path) {
            Ok(Some(found)) if found.is_file() && !is_link(&found) => Err(error),
            Ok(_) => Ok(None),
            Err(_) => Err(error),
        },
    }
}

/// The files that the manifest does not have. Spelling that differs only in
/// case is the same file on Windows.
fn extra_files(manifest: &Manifest, present: impl Iterator<Item = RelPath>) -> Vec<RelPath> {
    let mut extra: Vec<RelPath> = present.filter(|path| manifest.file(path).is_none()).collect();
    if !extra.is_empty() {
        let known: HashSet<String> = manifest.files.iter().map(|f| f.path.collision_key()).collect();
        extra.retain(|path| !known.contains(&path.collision_key()));
    }
    extra
}

/// Whether a rescan is unlikely to find anything new, judged without reading
/// any content: every file is still the one `cache` saw when it had the content
/// the manifest describes, and nothing has appeared. `false` when in doubt, for
/// instance right after files were written.
pub fn looks_unchanged(root: &Path, manifest: &Manifest, cache: &dyn ScanCache) -> Result<bool> {
    let Some(record) = cache.record(root) else { return Ok(false) };
    let safe = SafeRoot::open(root)?;
    let threads = pool::threads(root);
    let settled = if record.only {
        record.absent.iter().all(|p| matches!(safe.metadata(p), Ok(None)))
    } else {
        nothing_appeared(&safe, manifest, &record, threads)?
    };
    if !settled {
        return Ok(false);
    }
    let files = &manifest.files;
    let stamps = pool::for_each(files, threads, |entry| Ok(safe.stamp(&entry.path).ok()))?;
    let Some(stamps) = stamps.into_iter().collect::<Option<Vec<_>>>() else { return Ok(false) };
    let states: Vec<_> = files.iter().map(|f| &f.path).zip(stamps).collect();
    let mut same = 0;
    cache.recall(safe.path(), manifest.chunking, &states, &mut |index, known| {
        same += usize::from(known.hash == files[index].hash);
    });
    Ok(same == files.len())
}

fn nothing_appeared(root: &SafeRoot, manifest: &Manifest, record: &ScanRecord, threads: usize) -> Result<bool> {
    let listing = walk::list(root, None, threads, &OpContext::detached())?;
    let ignored: HashSet<&str> = record.ignored.iter().map(String::as_str).collect();
    let is_ignored =
        |path: &str| ignored.contains(path) || path.match_indices('/').any(|(at, _)| ignored.contains(&path[..at]));
    let new_file = listing.files.iter().any(|f| manifest.file(&f.path).is_none() && !is_ignored(f.path.as_str()));
    // One that took the place of a known file is noticed when that is looked up.
    let is_known = |path: &str| manifest.files.binary_search_by(|f| f.path.as_str().cmp(path)).is_ok();
    let new_oddity = listing.unsupported.iter().any(|(path, _)| !is_ignored(path) && !is_known(path));
    Ok(!new_file && !new_oddity)
}
