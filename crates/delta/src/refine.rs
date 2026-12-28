//! Replacing expensive parts of a plan with per-file deltas.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use udm_core::limits::MAX_BLOB_BYTES;
use udm_core::plan::DeltaCodec;
use udm_core::{
    BlobRef, BlobSink, ContentHash, Error, FileEntry, FilePlan, Manifest, OpContext, Phase, Progress, RelPath, Result,
    Segment, UpdatePlan,
};
use udm_platform::{SafeRoot, seek_penalty};

use crate::attempt::{Attempt, Job, Old, Part, Scratch, Worker, fresh_bytes, old_bytes};
use crate::compress::Effort;
use crate::decode::PREFIX_LIMIT;
use crate::layout::{Piece, pieces};
use crate::ordered::Ordered;
use crate::signature::SignatureSet;
use crate::stats;

/// What the publisher has of the base version.
pub enum OldData<'a> {
    /// Only the base manifest: nothing to make deltas from.
    None,
    /// Rolling signatures of base files.
    Signatures(&'a SignatureSet),
    /// The base version itself. The parts used are checked against the manifest.
    Folder(&'a Path),
}

/// And save at least this much.
const MIN_GAIN: f64 = 512.0;
/// File content held at once.
const BUDGET: u64 = 192 << 20;
/// New data matched by one worker at a time.
const UNIT: u64 = 2 << 20;
/// About this much of the replaced data is compressed to learn what it costs.
const SAMPLE_BYTES: u64 = 8 << 20;
/// Files up to this size are also compared as a whole: it costs little, and
/// Zstandard finds the short repetitions of small text files. At the highest
/// effort this goes up to [`PREFIX_LIMIT`]; for larger files it takes minutes,
/// and matching is usually better anyway.
const SMALL: u64 = 256 << 10;
/// Old files up to this size are searched as a whole where much has changed.
/// With their table this leaves room in the budget for any part.
const SEARCHED_WHOLE: u64 = 128 << 20;
/// After this much new data of a file with next to nothing found, the rest will
/// not make up for it.
const HOPELESS_AFTER: u64 = 32 << 20;
const HOPELESS_SHARE: u64 = 32;

/// Whether a file with `blob_bytes` of data to send is worth a delta. The
/// recipient has to read the whole base file for it, so in a large file a tiny
/// saving is not worth having.
fn worthwhile(effort: Effort, blob_bytes: u64, size: u64) -> bool {
    match effort {
        Effort::Fast => blob_bytes >= (1 << 20).max(size / 64),
        Effort::Balanced => blob_bytes >= (4 << 10).max(size / 1024),
        Effort::Maximum => blob_bytes >= 1 << 10,
    }
}

/// The size that a delta may have, as a share of what it replaces.
fn margin(effort: Effort) -> f64 {
    match effort {
        Effort::Fast => 0.8,
        Effort::Balanced => 0.9,
        Effort::Maximum => 0.95,
    }
}

/// Replaces `Assemble` entries by `Delta` entries where that is clearly smaller
/// than the compressed blobs they stand for, and stores the deltas in `out`.
///
/// Of the new files, only the chunks that the plan could not find are read; of
/// the old ones the parts they replaced, or everything where that is no more to
/// read. Target chunks must match `target`
/// ([`ErrorKind::SourceChanged`] otherwise); an old file that does not match
/// `base` is simply not used. Blobs that other files still need are not counted
/// as savings. [`Effort`] decides which files are tried and how hard. Memory is
/// bounded, independent of file sizes, and the result does not depend on timing.
/// `out` is not flushed. The result passes [`UpdatePlan::validate`].
#[expect(clippy::too_many_arguments, reason = "the signature is fixed by docs/ARCHITECTURE.md")]
pub fn refine(
    mut plan: UpdatePlan,
    base: &Manifest,
    target: &Manifest,
    target_root: &Path,
    old: OldData,
    effort: Effort,
    out: &dyn BlobSink,
    ctx: &OpContext,
) -> Result<UpdatePlan> {
    let old_root = match old {
        OldData::Folder(path) => Some(SafeRoot::open(path)?),
        _ => None,
    };
    let signatures = match old {
        OldData::Signatures(set) => {
            set.validate()?;
            Some(set)
        }
        _ => None,
    };
    if old_root.is_none() && signatures.is_none() {
        return Ok(plan);
    }
    let (jobs, parts) = jobs(&plan, base, target, old_root.as_ref(), signatures, effort)?;
    if jobs.is_empty() {
        return Ok(plan);
    }
    let target_root = SafeRoot::open(target_root)?;
    let slow = |root: &SafeRoot| seek_penalty(root.path()) == Some(true);
    let ordered = Ordered {
        threads: effort.threads(),
        budget: BUDGET,
        one_reader: slow(&target_root) || old_root.as_ref().is_some_and(slow),
    };
    let mut users = blob_users(&plan, &jobs);
    let mut progress = Progress::new(Phase::Compressing);
    progress.total_bytes = Some(jobs.iter().map(|j| j.fresh).sum());
    progress.total_items = Some(jobs.len() as u64);

    let worker = Worker { target_root: &target_root, effort, ctx };
    let mut candidate = Candidate::default();
    ordered.run(
        parts.len(),
        |part| {
            let (part, job) = (&parts[part], &jobs[parts[part].job]);
            worker.weight(job, part) + if part.first_of_job { job.shared_weight() } else { 0 }
        },
        Scratch::default,
        |scratch, part| worker.load(scratch, &jobs[parts[part].job], &parts[part]),
        |scratch, part, loaded| {
            if loaded { worker.work(scratch, &jobs[parts[part].job], &parts[part]) } else { Ok(None) }
        },
        |part, attempt| {
            let (part, job) = (&parts[part], &jobs[parts[part].job]);
            progress.done_bytes += fresh_bytes(&part.pieces);
            candidate.add(job, attempt);
            if part.last_of_job {
                progress.done_items += 1;
                progress.current = Some(job.entry.path.clone());
                job.drop_shared();
                if let Some((codec, bytes)) = std::mem::take(&mut candidate).accept(job, &users, margin(effort)) {
                    for blob in &job.blobs {
                        *users.get_mut(&blob.hash).expect("counted above") -= 1;
                    }
                    let delta = BlobRef { hash: ContentHash::of(&bytes), len: bytes.len() as u32 };
                    out.put(&delta, &bytes)?;
                    for &(at, source) in &job.files {
                        plan.files[at] = FilePlan::Delta {
                            path: plan.files[at].path().clone(),
                            source: source.path.clone(),
                            source_hash: source.hash,
                            codec,
                            delta,
                        };
                    }
                }
            }
            ctx.report(progress.clone());
            Ok(worker.weight(job, part) + if part.last_of_job { job.shared_weight() } else { 0 })
        },
    )?;
    plan.stats = stats(&plan, base, target);
    plan.validate(base, target)?;
    Ok(plan)
}

/// How many files need each blob. The files of a job count as one.
fn blob_users(plan: &UpdatePlan, jobs: &[Job]) -> HashMap<ContentHash, u32> {
    let mut counted = vec![true; plan.files.len()];
    jobs.iter().flat_map(|job| &job.files[1..]).for_each(|&(at, _)| counted[at] = false);
    // The count, and the last file that was counted.
    let mut users: HashMap<ContentHash, (u32, usize)> = HashMap::new();
    for (at, file) in plan.files.iter().enumerate().filter(|(at, _)| counted[*at]) {
        let FilePlan::Assemble { segments, .. } = file else { continue };
        for segment in segments {
            if let Segment::Blob(blob) = segment {
                let user = users.entry(blob.hash).or_insert((0, usize::MAX));
                if user.1 != at {
                    *user = (user.0 + 1, at);
                }
            }
        }
    }
    users.into_iter().map(|(hash, (count, _))| (hash, count)).collect()
}

/// The best delta of the file whose parts are arriving.
#[derive(Default)]
struct Candidate {
    /// Packets of the matched parts, joined only when they are used.
    matched: Vec<Vec<u8>>,
    matched_len: usize,
    whole: Option<Vec<u8>>,
    new_bytes: u64,
    found: u64,
    sample: (u64, u64),
}

impl Candidate {
    /// Takes the next part of `job`; `None` if the old file could not be used.
    fn add(&mut self, job: &Job, part: Option<Attempt>) {
        if job.is_given_up() {
            return;
        }
        let Some(part) = part else { return job.give_up() };
        self.sample.0 += part.sample.0;
        self.sample.1 += part.sample.1;
        self.new_bytes += part.new_bytes;
        self.found += part.found;
        self.whole = self.whole.take().or(part.whole);
        self.matched_len += part.matched.len();
        let too_large = self.matched_len > job.limit;
        if too_large {
            self.matched = Vec::new();
        } else {
            self.matched.push(part.matched);
        }
        let hopeless = self.new_bytes >= HOPELESS_AFTER && self.found.saturating_mul(HOPELESS_SHARE) < self.new_bytes;
        if hopeless || too_large && !job.whole {
            job.give_up();
        }
    }

    /// The smallest delta, if it is worth replacing the blobs of `job`.
    fn accept(self, job: &Job, users: &HashMap<ContentHash, u32>, margin: f64) -> Option<(DeltaCodec, Vec<u8>)> {
        if job.is_given_up() {
            return None;
        }
        let matched = (self.matched_len <= job.limit).then_some(self.matched_len);
        let whole = self.whole.filter(|whole| matched.is_none_or(|matched| whole.len() < matched));
        let cost = whole.as_ref().map(Vec::len).or(matched)? as f64;
        let exclusive: u64 = job.blobs.iter().filter(|b| users[&b.hash] == 1).map(|b| u64::from(b.len)).sum();
        let ratio = if self.sample.0 == 0 { 1.0 } else { self.sample.1 as f64 / self.sample.0 as f64 };
        let replaced = exclusive as f64 * ratio;
        if cost > replaced * margin || replaced - cost < MIN_GAIN {
            return None;
        }
        Some(match whole {
            Some(whole) => (DeltaCodec::ZstdPrefix, whole),
            None => {
                let mut joined = Vec::with_capacity(self.matched_len);
                // Each packet is freed as soon as it is copied.
                self.matched.into_iter().for_each(|packet| joined.extend_from_slice(&packet));
                (DeltaCodec::Rolling, joined)
            }
        })
    }
}

/// The files worth attempting, in plan order, and their parts.
fn jobs<'a>(
    plan: &UpdatePlan,
    base: &'a Manifest,
    target: &'a Manifest,
    old_root: Option<&'a SafeRoot>,
    signatures: Option<&'a SignatureSet>,
    effort: Effort,
) -> Result<(Vec<Job<'a>>, Vec<Part>)> {
    // Removed base files by name, for files that were moved and changed.
    let removed: HashMap<&str, &FileEntry> = plan
        .removals
        .iter()
        .rev()
        .filter_map(|r| base.file(&r.path))
        .map(|file| (file.path.file_name(), file))
        .collect();
    let (mut jobs, mut parts): (Vec<Job>, Vec<Part>) = (Vec::new(), Vec::new());
    // The same change in several folders is worked on once.
    let mut same_change: HashMap<(ContentHash, ContentHash), usize> = HashMap::new();
    for (at, file) in plan.files.iter().enumerate() {
        let FilePlan::Assemble { path, segments } = file else { continue };
        let entry = target.file(path).ok_or_else(|| Error::malformed("the plan is for a different version"))?;
        let blob = |segment: &Segment| if let Segment::Blob(blob) = segment { Some(*blob) } else { None };
        let mut blobs: Vec<BlobRef> = segments.iter().filter_map(blob).collect();
        blobs.sort_unstable();
        blobs.dedup();
        let blob_bytes: u64 = blobs.iter().map(|b| u64::from(b.len)).sum();
        if !worthwhile(effort, blob_bytes, entry.size) {
            continue;
        }
        let source = base
            .file(path)
            .or_else(|| base.file(main_source(segments)?))
            .or_else(|| removed.get(path.file_name()).copied());
        let Some(source) = source.filter(|s| s.size > 0) else { continue };
        if let Some(&job) = same_change.get(&(entry.hash, source.hash)) {
            jobs[job].files.push((at, source));
            continue;
        }
        let Some(pieces) = pieces(entry, source, segments) else { continue };
        let compare_up_to = if effort == Effort::Maximum { PREFIX_LIMIT } else { SMALL };
        let whole = old_root.is_some() && entry.size.max(source.size) <= compare_up_to;
        let old = match (old_root, signatures) {
            (Some(root), _) => {
                let search_all = effort == Effort::Maximum || old_bytes(&pieces) >= source.size;
                if whole || search_all && source.size <= SEARCHED_WHOLE {
                    Old::Whole(root, Mutex::default())
                } else {
                    Old::Near(root)
                }
            }
            (None, Some(set)) => match set.get(&source.path) {
                Some(s) if s.hash() == source.hash && s.size() == source.size => Old::Signed(s, Mutex::default()),
                _ => continue,
            },
            (None, None) => continue,
        };
        let fresh = fresh_bytes(&pieces);
        let limit = (blob_bytes as f64 * margin(effort)).min(MAX_BLOB_BYTES as f64) as usize;
        let job = jobs.len();
        let sample_every = fresh.div_ceil(SAMPLE_BYTES).max(1) as usize;
        let mut units = units(pieces);
        if whole && units.len() > 1 {
            // Takes long enough to be worth a part of its own.
            units.push(Vec::new());
        }
        let last = units.len() - 1;
        parts.extend(units.into_iter().enumerate().map(|(unit, pieces)| Part {
            job,
            pieces,
            whole: whole && unit == last,
            sample: unit % sample_every == 0,
            first_of_job: unit == 0,
            last_of_job: unit == last,
        }));
        same_change.insert((entry.hash, source.hash), job);
        let files = vec![(at, source)];
        jobs.push(Job { files, entry, source, blobs, fresh, limit, old, whole, given_up: AtomicBool::new(false) });
    }
    Ok((jobs, parts))
}

/// The base file that most of the local data comes from.
fn main_source(segments: &[Segment]) -> Option<&RelPath> {
    let mut found: HashMap<&RelPath, u64> = HashMap::new();
    for segment in segments {
        if let Segment::Local { source, len, .. } = segment {
            *found.entry(source).or_default() += len;
        }
    }
    found.into_iter().max_by_key(|&(path, len)| (len, std::cmp::Reverse(path))).map(|(path, _)| path)
}

/// Groups the pieces of a file by the work they are.
fn units(pieces: Vec<Piece>) -> Vec<Vec<Piece>> {
    let mut units = vec![Vec::new()];
    let mut size = 0;
    for piece in pieces {
        let more = fresh_bytes(std::slice::from_ref(&piece));
        if size > 0 && more > 0 && size + more > UNIT {
            units.push(Vec::new());
            size = 0;
        }
        size += more;
        units.last_mut().expect("never empty").push(piece);
    }
    units
}
