//! Matching a target manifest against a base manifest.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use rayon::prelude::*;
use udm_core::{
    ChunkRef, ContentHash, Error, ErrorKind, FileEntry, FilePlan, Manifest, PlanStats, Removal, Result, Segment,
    UpdatePlan,
};

/// Position of a chunk in the base build.
#[derive(Clone, Copy)]
struct Location {
    file: u32,
    chunk: u32,
    offset: u64,
}

/// Where each wanted target chunk first occurs in the base. Only chunks of files
/// that must be assembled are indexed, so memory follows the size of the change.
/// Split by hash, so that the parts are built side by side.
struct ChunkIndex<'a>(Vec<HashMap<&'a ChunkRef, Option<Location>>>);

/// Fewer wanted chunks than this are not worth splitting.
const SPLIT_FROM: usize = 64 * 1024;
const MAX_PARTS: usize = 16;

impl ChunkIndex<'_> {
    fn part(chunk: &ChunkRef, parts: usize) -> usize {
        usize::from(chunk.hash.0[0]) % parts
    }

    fn get(&self, chunk: &ChunkRef) -> Option<Location> {
        self.0[Self::part(chunk, self.0.len())].get(chunk).copied().flatten()
    }
}

/// Plans how to turn `base` into `target` using only the two manifests.
///
/// Deterministic and free of file access. Both manifests must be valid (see
/// [`Manifest::validate`]); the result then passes [`UpdatePlan::validate`].
/// Files already correct in place are absent. A whole file present elsewhere in
/// the base becomes [`FilePlan::CopyOf`]; anything else is assembled from base
/// ranges and blobs. Chunks are only matched when both manifests were chunked
/// alike; otherwise only whole files are reused.
pub fn plan(base: &Manifest, target: &Manifest) -> Result<UpdatePlan> {
    if base.files.len() > u32::MAX as usize || base.files.iter().any(|f| f.chunks.len() > u32::MAX as usize) {
        return Err(Error::new(ErrorKind::LimitExceeded, "the old version has too many files"));
    }
    let ((in_base, in_target), (base_id, target_id)) = rayon::join(
        || rayon::join(|| counterparts(&target.files, &base.files), || counterparts(&base.files, &target.files)),
        || rayon::join(|| base.build_id(), || target.build_id()),
    );
    let changed: Vec<(&FileEntry, Option<usize>)> = target
        .files
        .iter()
        .zip(&in_base)
        .filter(|(entry, same)| same.is_none_or(|i| base.files[i as usize].hash != entry.hash))
        .map(|(entry, same)| (entry, same.map(|i| i as usize)))
        .collect();

    let copies = copy_sources(base, &in_target, &changed);
    let chunked_alike = base.chunking == target.chunking;
    let index = chunked_alike.then(|| index_chunks(base, &changed, &copies));
    let files = changed
        .par_iter()
        .map(|&(entry, same)| {
            let path = entry.path.clone();
            match copies.get(&entry.hash).filter(|c| entry.size > 0 && c.size == entry.size) {
                Some(copy) => FilePlan::CopyOf { path, source: base.files[copy.best()].path.clone() },
                None => FilePlan::Assemble { path, segments: assemble(base, entry, same, index.as_ref()) },
            }
        })
        .collect();
    let removals = base
        .files
        .iter()
        .zip(&in_target)
        .filter(|(_, same)| same.is_none())
        .map(|(f, _)| Removal { path: f.path.clone(), expected: f.hash })
        .collect();
    let mut plan = UpdatePlan { base: base_id, target: target_id, files, removals, stats: PlanStats::default() };
    plan.stats = stats(&plan, base, target);
    Ok(plan)
}

/// For every file, the position of the file with the same path among `others`.
/// Both lists are sorted by path.
fn counterparts(files: &[FileEntry], others: &[FileEntry]) -> Vec<Option<u32>> {
    files
        .par_chunks(4096)
        .flat_map_iter(|part| {
            let mut at = others.partition_point(|other| other.path < part[0].path);
            part.iter().map(move |file| {
                loop {
                    match others.get(at).map(|other| other.path.cmp(&file.path)) {
                        Some(Ordering::Less) => at += 1,
                        Some(Ordering::Equal) => break Some(at as u32),
                        _ => break None,
                    }
                }
            })
        })
        .collect()
}

/// Base files that hold the whole content of a changed target file.
struct CopySource {
    size: u64,
    first: Option<usize>,
    /// A source that the target no longer has, so that the copy is a move.
    removed: Option<usize>,
}

impl CopySource {
    fn best(&self) -> usize {
        self.removed.or(self.first).expect("only kept when a source was found")
    }
}

/// `in_target` holds the counterpart of every base file in the target.
fn copy_sources(
    base: &Manifest,
    in_target: &[Option<u32>],
    changed: &[(&FileEntry, Option<usize>)],
) -> HashMap<ContentHash, CopySource> {
    let mut sources: HashMap<ContentHash, CopySource> = changed
        .iter()
        .map(|(entry, _)| (entry.hash, CopySource { size: entry.size, first: None, removed: None }))
        .collect();
    let found: Vec<usize> = (0..base.files.len())
        .into_par_iter()
        .filter(|&at| sources.get(&base.files[at].hash).is_some_and(|s| s.size == base.files[at].size))
        .collect();
    for at in found {
        let source = sources.get_mut(&base.files[at].hash).expect("just found");
        source.first.get_or_insert(at);
        if in_target[at].is_none() {
            source.removed.get_or_insert(at);
        }
    }
    sources.retain(|_, source| source.first.is_some());
    sources
}

/// Where the chunks of changed files are that are not in their old place.
fn index_chunks<'a>(
    base: &Manifest,
    changed: &[(&'a FileEntry, Option<usize>)],
    copies: &HashMap<ContentHash, CopySource>,
) -> ChunkIndex<'a> {
    let wanted: Vec<Vec<&ChunkRef>> = changed
        .par_iter()
        .filter(|(entry, _)| !copies.contains_key(&entry.hash))
        .map(|&(entry, same)| {
            let mut in_place = in_place(base, same);
            let mut offset = 0;
            let elsewhere = |chunk: &&ChunkRef| {
                offset += u64::from(chunk.len);
                in_place(offset - u64::from(chunk.len), chunk).is_none()
            };
            entry.chunks.iter().filter(elsewhere).collect()
        })
        .collect();
    let count: usize = wanted.iter().map(Vec::len).sum();
    let parts = if count < SPLIT_FROM { 1 } else { rayon::current_num_threads().clamp(1, MAX_PARTS) };
    let build = |part: usize| {
        let mine = |chunk: &ChunkRef| parts == 1 || ChunkIndex::part(chunk, parts) == part;
        let mut index = HashMap::with_capacity(count / parts + count / parts / 8);
        for chunks in &wanted {
            index.extend(chunks.iter().filter(|c| mine(c)).map(|&chunk| (chunk, None)));
        }
        if index.is_empty() {
            return index;
        }
        for (file, entry) in base.files.iter().enumerate() {
            for (chunk, (offset, reference)) in entry.located_chunks().enumerate() {
                if mine(&reference)
                    && let Some(slot) = index.get_mut(&reference)
                    && slot.is_none()
                {
                    *slot = Some(Location { file: file as u32, chunk: chunk as u32, offset });
                }
            }
        }
        index
    };
    ChunkIndex((0..parts).into_par_iter().map(build).collect())
}

/// Finds chunks of a target file at the same offset of the base file `same`.
/// Must be asked in ascending order of offsets.
fn in_place(base: &Manifest, same: Option<usize>) -> impl FnMut(u64, &ChunkRef) -> Option<Location> + '_ {
    let mut chunks = same.map(|file| (file as u32, base.files[file].located_chunks().enumerate().peekable()));
    move |offset, chunk| {
        let (file, chunks) = chunks.as_mut()?;
        while chunks.next_if(|(_, (at, _))| *at < offset).is_some() {}
        let (position, (at, found)) = chunks.peek()?;
        (*at == offset && found == chunk).then_some(Location { file: *file, chunk: *position as u32, offset })
    }
}

/// Chooses a source for every chunk of `entry`, preferring the same path at the
/// same position, then the continuation of the previous range, so that local
/// reads form long sequential runs.
fn assemble(base: &Manifest, entry: &FileEntry, same: Option<usize>, index: Option<&ChunkIndex>) -> Vec<Segment> {
    // Without an index the chunk sizes differ and nothing can be matched.
    let same = same.filter(|_| index.is_some());
    let mut in_place = in_place(base, same);
    let mut next: Option<Location> = None;
    let mut segments: Vec<Segment> = Vec::new();
    // The base file behind the last segment, if that segment is local.
    let mut last_file: Option<u32> = None;

    for (offset, chunk) in entry.located_chunks() {
        let found = in_place(offset, &chunk)
            .or_else(|| next.filter(|l| base.files[l.file as usize].chunks.get(l.chunk as usize) == Some(&chunk)))
            .or_else(|| index.and_then(|index| index.get(&chunk)));

        let Some(found) = found else {
            segments.push(Segment::Blob(udm_core::BlobRef { hash: chunk.hash, len: chunk.len }));
            (next, last_file) = (None, None);
            continue;
        };
        let len = u64::from(chunk.len);
        match segments.last_mut() {
            Some(Segment::Local { offset: start, len: run, .. })
                if last_file == Some(found.file) && *start + *run == found.offset =>
            {
                *run += len;
            }
            _ => segments.push(Segment::Local {
                source: base.files[found.file as usize].path.clone(),
                offset: found.offset,
                len,
            }),
        }
        last_file = Some(found.file);
        next = Some(Location { file: found.file, chunk: found.chunk + 1, offset: found.offset + len });
    }
    segments
}

/// The statistics of a plan between these two manifests. [`plan`] and
/// [`crate::refine`] fill them; callers that edit a plan use this to keep them
/// true. A copy of a removed file to a new path counts as a move, not as an
/// addition plus a removal.
pub fn stats(plan: &UpdatePlan, base: &Manifest, target: &Manifest) -> PlanStats {
    let mut stats = PlanStats::default();
    let mut moved: HashSet<&str> = HashSet::new();
    let mut planned = plan.files.iter().peekable();
    for entry in &target.files {
        let Some(file) = planned.next_if(|p| p.path() == &entry.path) else {
            stats.unchanged_files += 1;
            stats.unchanged_bytes += entry.size;
            continue;
        };
        stats.staging_bytes += entry.size;
        if base.file(&entry.path).is_some() {
            stats.modified_files += 1;
        } else if let FilePlan::CopyOf { source, .. } = file
            && target.file(source).is_none()
            && moved.insert(source.as_str())
        {
            stats.moved_files += 1;
        } else {
            stats.added_files += 1;
        }
        stats.reused_bytes += match file {
            FilePlan::CopyOf { .. } => entry.size,
            FilePlan::Delta { delta, .. } => entry.size.saturating_sub(u64::from(delta.len)),
            FilePlan::Assemble { segments, .. } => {
                segments.iter().filter(|s| matches!(s, Segment::Local { .. })).map(Segment::len).sum()
            }
        };
    }
    stats.removed_files = plan.removals.len().saturating_sub(moved.len()) as u64;
    let needed = plan.needed_blobs();
    stats.needed_blobs = needed.len() as u64;
    stats.needed_bytes = needed.iter().map(|b| u64::from(b.len)).sum();
    stats
}
