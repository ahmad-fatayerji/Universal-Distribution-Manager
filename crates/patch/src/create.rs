//! Making a patch from a base manifest and a target folder.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use udm_core::plan::DeltaCodec;
use udm_core::release::SignedBytes;
use udm_core::{
    BlobRef, BlobSink, BuildId, CollectionId, ContentHash, Error, ErrorKind, FilePlan, FileTree, Manifest, OpContext,
    Phase, PlanStats, Progress, RelPath, Result, Segment, TreeFile, UpdatePlan, VersionClaim,
};
use udm_delta::{Effort, OldData};
use udm_platform::seek_penalty;

use crate::layout::{FEATURE_PREFIX_DELTA, FEATURE_ROLLING_DELTA, PATCH_MAGIC};
use crate::patch::{META_MAGIC, META_VERSION, PatchMeta, check_claims, check_release};
use crate::positional::{read_exact_at, write_all_at};
use crate::write::{ContainerWriter, Existing, folder_of};

/// What [`create`] needs.
pub struct PatchInputs<'a> {
    pub base: &'a Manifest,
    pub target: &'a Manifest,
    pub target_files: &'a dyn FileTree,
    pub old: OldData<'a>,
    pub effort: Effort,
    /// Claims about the base or target build; others are left out.
    pub claims: Vec<VersionClaim>,
    pub release: Option<SignedBytes>,
    pub collection: Option<CollectionId>,
}

/// What [`create`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchReport {
    pub base: BuildId,
    pub target: BuildId,
    /// Size of the patch file.
    pub bytes: u64,
    /// Statistics of the embedded plan, for a recipient with the expected base.
    pub stats: PlanStats,
    /// Files rebuilt from a delta.
    pub delta_files: u64,
    /// Size of all packed data before compression.
    pub payload_bytes: u64,
}

/// Writes the patch that turns `base` into the content of `target_files`.
///
/// Only the parts of the target files that the patch needs are read, and
/// checked against `target` ([`ErrorKind::SourceChanged`] if they differ or are
/// gone); parts that are the same as in `base` are not looked at. The patch
/// appears at `output` only when it is complete and on disk. It never replaces
/// a file: if one has that name by then, this fails with an [`Error::Io`] of
/// [`io::ErrorKind::AlreadyExists`].
/// Memory is bounded, apart from the manifests and the plan.
pub fn create(inputs: PatchInputs, output: &Path, ctx: &OpContext) -> Result<PatchReport> {
    let PatchInputs { base, target, target_files, old, effort, mut claims, release, collection } = inputs;
    check_release(release.as_ref())?;
    let (base_valid, target_valid) = rayon::join(|| base.validate(), || target.validate());
    base_valid.and(target_valid)?;

    ctx.report(Progress::new(Phase::Planning));
    let plan = udm_delta::plan(base, target)?;
    let (base_id, target_id) = (plan.base, plan.target);
    claims.retain(|claim| claim.build == base_id || claim.build == target_id);
    check_claims(&claims, base_id, target_id)?;
    let deltas = Spool::new(folder_of(output))?;
    let plan = udm_delta::refine(plan, base, target, target_files, old, effort, &deltas, ctx)?;
    let Contents { blobs, places, features, delta_files } = contents(&plan)?;
    let payload_bytes = blobs.iter().map(|b| u64::from(b.len)).sum();

    let one_reader = target_files.folder().is_some_and(|folder| seek_penalty(folder) == Some(true));
    let mut writer = ContainerWriter::new(output, Existing::Keep)?;
    let wanted = blobs.clone();
    let reader = || TargetReader { files: target_files, open: None };
    let table = writer.pack(blobs, effort, one_reader, ctx, reader, |source, range, into| {
        read_blobs(source, &deltas, &wanted, &places, range, into)
    })?;
    drop(wanted);
    let meta = PatchMeta {
        base: base_id,
        claims: Cow::Borrowed(&claims),
        release,
        collection,
        target: Cow::Borrowed(target),
        plan: Cow::Borrowed(&plan),
        table,
    };
    let bytes = writer.finish(PATCH_MAGIC, META_MAGIC, META_VERSION, &meta, features, ctx)?;
    Ok(PatchReport { base: base_id, target: target_id, bytes, stats: plan.stats, delta_files, payload_bytes })
}

/// The distinct blobs of a plan in the order it needs them.
struct Contents<'a> {
    blobs: Vec<BlobRef>,
    /// Where each of them is found.
    places: Vec<Place<'a>>,
    features: u32,
    delta_files: u64,
}

#[derive(Clone, Copy)]
enum Place<'a> {
    File(&'a RelPath, u64),
    Delta,
}

fn contents(plan: &UpdatePlan) -> Result<Contents<'_>> {
    let mut contents = Contents { blobs: Vec::new(), places: Vec::new(), features: 0, delta_files: 0 };
    let mut seen: HashMap<ContentHash, u32> = HashMap::new();
    for file in &plan.files {
        let mut add = |blob: BlobRef, place| match seen.insert(blob.hash, blob.len) {
            None => {
                contents.blobs.push(blob);
                contents.places.push(place);
                Ok(())
            }
            Some(len) if len == blob.len => Ok(()),
            Some(_) => Err(Error::malformed("the version information gives one block two lengths")),
        };
        match file {
            FilePlan::Assemble { path, segments } => {
                let mut offset = 0;
                for segment in segments {
                    if let Segment::Blob(blob) = segment {
                        add(*blob, Place::File(path, offset))?;
                    }
                    offset += segment.len();
                }
            }
            FilePlan::Delta { codec, delta, .. } => {
                add(*delta, Place::Delta)?;
                contents.delta_files += 1;
                contents.features |= match codec {
                    DeltaCodec::ZstdPrefix => FEATURE_PREFIX_DELTA,
                    DeltaCodec::Rolling => FEATURE_ROLLING_DELTA,
                };
            }
            FilePlan::CopyOf { .. } => {}
        }
    }
    Ok(contents)
}

/// Appends the bytes of a range of blobs. Neighbours in a file are one read.
fn read_blobs<'a>(
    source: &mut TargetReader<'a>,
    deltas: &Spool,
    blobs: &[BlobRef],
    places: &[Place<'a>],
    range: Range<usize>,
    into: &mut Vec<u8>,
) -> Result<()> {
    let mut at = range.start;
    while at < range.end {
        let blob = &blobs[at];
        at += 1;
        let Place::File(path, offset) = places[at - 1] else {
            deltas.read(blob, into)?;
            continue;
        };
        let mut len = u64::from(blob.len);
        while at < range.end && matches!(places[at], Place::File(p, o) if p == path && o == offset + len) {
            len += u64::from(blobs[at].len);
            at += 1;
        }
        source.read(path, offset, len, into)?;
    }
    Ok(())
}

/// Reads ranges of target files. Keeps the last file open, since the next range
/// is usually in the same one.
struct TargetReader<'a> {
    files: &'a dyn FileTree,
    open: Option<(&'a RelPath, Box<dyn TreeFile>)>,
}

impl<'a> TargetReader<'a> {
    fn read(&mut self, path: &'a RelPath, offset: u64, len: u64, into: &mut Vec<u8>) -> Result<()> {
        let changed = || Error::new(ErrorKind::SourceChanged, format!("{path} changed since it was scanned"));
        let file = match &mut self.open {
            Some((open, file)) if *open == path => file,
            slot => {
                let file = self.files.open(path).map_err(|e| match e.kind() {
                    ErrorKind::NotFound => changed(),
                    _ => e,
                })?;
                &mut slot.insert((path, file)).1
            }
        };
        let start = into.len();
        into.resize(start + len as usize, 0);
        let read = file.seek(SeekFrom::Start(offset)).and_then(|_| file.read_exact(&mut into[start..]));
        read.map_err(|e| match e.kind() {
            io::ErrorKind::UnexpectedEof => changed(),
            // A reader that puts a file together says itself what went wrong.
            _ => e.downcast::<Error>().unwrap_or_else(|e| Error::io("could not read", path.as_str())(e)),
        })
    }
}

/// Keeps deltas in an unnamed temporary file until they are packed. Nothing in
/// it has to survive a crash.
struct Spool {
    file: File,
    index: Mutex<SpoolIndex>,
}

#[derive(Default)]
struct SpoolIndex {
    offsets: HashMap<ContentHash, u64>,
    end: u64,
}

impl Spool {
    fn new(folder: &Path) -> Result<Self> {
        let file = tempfile::tempfile_in(folder).map_err(Error::io("could not create a file in", folder))?;
        Ok(Self { file, index: Mutex::default() })
    }

    fn failed(error: io::Error) -> Error {
        Error::io("could not use", "a temporary file")(error)
    }

    fn read(&self, blob: &BlobRef, into: &mut Vec<u8>) -> Result<()> {
        let offset = self.index.lock().unwrap_or_else(PoisonError::into_inner).offsets.get(&blob.hash).copied();
        let offset = offset.ok_or_else(|| Error::internal("a delta was not kept"))?;
        let start = into.len();
        into.resize(start + blob.len as usize, 0);
        read_exact_at(&self.file, &mut into[start..], offset).map_err(Self::failed)
    }
}

impl BlobSink for Spool {
    fn put(&self, blob: &BlobRef, bytes: &[u8]) -> Result<()> {
        let offset = {
            let mut index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
            let end = index.end;
            if index.offsets.contains_key(&blob.hash) {
                return Ok(());
            }
            index.offsets.insert(blob.hash, end);
            index.end += bytes.len() as u64;
            end
        };
        write_all_at(&self.file, bytes, offset).map_err(Self::failed)
    }

    fn flush(&self) -> Result<()> {
        Ok(())
    }
}
