//! Reconstruction instructions: how to turn one build into another.

use serde::{Deserialize, Serialize};

use crate::{BlobRef, BuildId, ContentHash, Error, FileEntry, Manifest, RelPath, Result};

/// Where the next bytes of a rebuilt file come from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Segment {
    /// A byte range of a file in the *base* build, at its base path.
    Local { source: RelPath, offset: u64, len: u64 },
    /// A chunk obtained from a [`crate::BlobSource`].
    Blob(BlobRef),
}

impl Segment {
    pub fn len(&self) -> u64 {
        match self {
            Self::Local { len, .. } => *len,
            Self::Blob(blob) => u64::from(blob.len),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeltaCodec {
    /// Zstandard frame that uses the whole base file as its prefix.
    ZstdPrefix,
    /// Copy/insert instructions from a rolling-checksum match.
    Rolling,
}

/// One target file that is not already correct in place. Size, hash and
/// attributes come from the target manifest entry with the same path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilePlan {
    /// Whole content equals a base file at another path (move, rename, copy).
    CopyOf { path: RelPath, source: RelPath },
    /// Concatenation of segments.
    Assemble { path: RelPath, segments: Vec<Segment> },
    /// Decode a delta against one base file, whose hash must match first.
    Delta { path: RelPath, source: RelPath, source_hash: ContentHash, codec: DeltaCodec, delta: BlobRef },
}

impl FilePlan {
    pub fn path(&self) -> &RelPath {
        match self {
            Self::CopyOf { path, .. } | Self::Assemble { path, .. } | Self::Delta { path, .. } => path,
        }
    }
}

/// A tracked base file that the target no longer contains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removal {
    pub path: RelPath,
    /// Only a file that still has this content may be deleted without asking.
    pub expected: ContentHash,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStats {
    pub unchanged_files: u64,
    pub unchanged_bytes: u64,
    pub added_files: u64,
    pub modified_files: u64,
    pub moved_files: u64,
    pub removed_files: u64,
    /// Bytes of rebuilt files that come from data already on this device.
    pub reused_bytes: u64,
    /// Distinct blobs that must be obtained, and their uncompressed size.
    pub needed_blobs: u64,
    pub needed_bytes: u64,
    /// Total size of files that are rebuilt in staging before the swap. This is
    /// the peak temporary space, not counting retained history.
    pub staging_bytes: u64,
}

/// Deterministic: equal inputs give equal plans.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePlan {
    pub base: BuildId,
    pub target: BuildId,
    /// Sorted by path. Files that are already correct are absent.
    pub files: Vec<FilePlan>,
    /// Sorted by path.
    pub removals: Vec<Removal>,
    pub stats: PlanStats,
}

impl UpdatePlan {
    pub fn is_noop(&self) -> bool {
        self.files.is_empty() && self.removals.is_empty() && self.base == self.target
    }

    /// Distinct blobs the plan needs, sorted by hash.
    pub fn needed_blobs(&self) -> Vec<BlobRef> {
        let mut blobs: Vec<BlobRef> = Vec::new();
        for file in &self.files {
            match file {
                FilePlan::Assemble { segments, .. } => blobs.extend(segments.iter().filter_map(|s| match s {
                    Segment::Blob(blob) => Some(*blob),
                    Segment::Local { .. } => None,
                })),
                FilePlan::Delta { delta, .. } => blobs.push(*delta),
                FilePlan::CopyOf { .. } => {}
            }
        }
        blobs.sort_unstable();
        blobs.dedup();
        blobs
    }

    /// Checks an untrusted plan against the manifests it claims to connect.
    /// After this, every source range is in bounds, every rebuilt file has the
    /// right length, and applying the plan touches exactly the difference
    /// between the two manifests.
    pub fn validate(&self, base: &Manifest, target: &Manifest) -> Result<()> {
        if self.base != base.build_id() || self.target != target.build_id() {
            return Err(Error::malformed("the plan is for a different version"));
        }
        if !self.files.is_sorted_by(|a, b| a.path() < b.path()) || !self.removals.is_sorted_by(|a, b| a.path < b.path) {
            return Err(Error::malformed("plan entries are not in canonical order"));
        }
        for plan in &self.files {
            let path = plan.path();
            let entry =
                target.file(path).ok_or_else(|| Error::malformed(format!("{path} is not in the new version")))?;
            validate_file(plan, entry, base)?;
        }
        for entry in &target.files {
            let planned = self.files.binary_search_by(|p| p.path().cmp(&entry.path)).is_ok();
            let in_place = base.file(&entry.path).is_some_and(|b| b.hash == entry.hash);
            if !planned && !in_place {
                return Err(Error::malformed(format!("the plan does not produce {}", entry.path)));
            }
        }
        let expected = base.files.iter().filter(|f| target.file(&f.path).is_none());
        if !expected.map(|f| (&f.path, &f.hash)).eq(self.removals.iter().map(|r| (&r.path, &r.expected))) {
            return Err(Error::malformed("the plan removes the wrong files"));
        }
        Ok(())
    }
}

fn validate_file(plan: &FilePlan, entry: &FileEntry, base: &Manifest) -> Result<()> {
    let bad = |what: &str| Error::malformed(format!("{}: {what}", entry.path));
    let source = |path: &RelPath| base.file(path).ok_or_else(|| bad("source file is not in the old version"));
    match plan {
        FilePlan::CopyOf { source: from, .. } => {
            if source(from)?.hash != entry.hash {
                return Err(bad("copy source has different content"));
            }
        }
        FilePlan::Delta { source: from, source_hash, .. } => {
            if source(from)?.hash != *source_hash {
                return Err(bad("delta source has different content"));
            }
        }
        FilePlan::Assemble { segments, .. } => {
            let mut total = 0u64;
            for segment in segments {
                if segment.is_empty() {
                    return Err(bad("empty segment"));
                }
                if let Segment::Local { source: from, offset, len } = segment {
                    let end = offset.checked_add(*len).ok_or_else(|| bad("source range overflows"))?;
                    if end > source(from)?.size {
                        return Err(bad("source range is out of bounds"));
                    }
                }
                total = total.checked_add(segment.len()).ok_or_else(|| bad("length overflows"))?;
            }
            if total != entry.size {
                return Err(bad("segments do not add up to the file size"));
            }
        }
    }
    Ok(())
}
