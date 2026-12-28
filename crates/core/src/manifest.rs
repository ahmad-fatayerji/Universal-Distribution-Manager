//! The portable description of a folder's tracked content (spec 5).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::limits::{MAX_CHUNKS, MAX_FILE_BYTES, MAX_FILES};
use crate::{BuildId, ChunkingParams, ContentHash, Error, ErrorKind, Hasher, RelPath, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChunkRef {
    pub hash: ContentHash,
    pub len: u32,
}

/// Applied when a file is written, but not part of the build's identity: a
/// launcher, an archive tool and a plain copy set them differently for the same
/// content. Timestamps are absent altogether; they are cache hints.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FileAttributes(pub u8);

impl FileAttributes {
    pub const READ_ONLY: Self = Self(1);
    const KNOWN: u8 = 1;

    pub fn is_read_only(self) -> bool {
        self.0 & Self::READ_ONLY.0 != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: RelPath,
    pub size: u64,
    pub hash: ContentHash,
    pub attributes: FileAttributes,
    /// In file order; lengths sum to `size`. Empty only for an empty file.
    pub chunks: Vec<ChunkRef>,
}

impl FileEntry {
    /// Chunks paired with their byte offset in the file.
    pub fn located_chunks(&self) -> impl Iterator<Item = (u64, ChunkRef)> + '_ {
        self.chunks.iter().scan(0u64, |offset, chunk| {
            let at = *offset;
            *offset += u64::from(chunk.len);
            Some((at, *chunk))
        })
    }
}

/// A coherent snapshot. Invariants, enforced by [`Manifest::validate`]:
/// files and directories sorted by path and unique, no case collisions, no path
/// that is both a file and a directory, and chunk lengths that sum to file sizes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub chunking: ChunkingParams,
    pub files: Vec<FileEntry>,
    /// Folders without any tracked file. Created on install; not part of the
    /// identity, because programs create and remove such folders as they run.
    pub empty_dirs: Vec<RelPath>,
}

impl Manifest {
    pub fn empty(chunking: ChunkingParams) -> Self {
        Self { chunking, files: Vec::new(), empty_dirs: Vec::new() }
    }

    /// Sorts the entries and validates the result.
    pub fn new(chunking: ChunkingParams, mut files: Vec<FileEntry>, mut empty_dirs: Vec<RelPath>) -> Result<Self> {
        files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        empty_dirs.sort_unstable();
        let manifest = Self { chunking, files, empty_dirs };
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn file(&self, path: &RelPath) -> Option<&FileEntry> {
        self.files.binary_search_by(|f| f.path.cmp(path)).ok().map(|i| &self.files[i])
    }

    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    pub fn chunk_count(&self) -> usize {
        self.files.iter().map(|f| f.chunks.len()).sum()
    }

    /// Identity of the tracked content: normalised paths, sizes and hashes,
    /// under a domain string that fixes the identity version and algorithms.
    ///
    /// Everything that may differ between two installations of the same content
    /// is left out: how the tree was chunked, file attributes, timestamps and
    /// empty folders, as well as every name, label, date and publisher. Equal
    /// ids therefore always mean an empty update.
    pub fn build_id(&self) -> BuildId {
        let mut hasher = Hasher::with_domain("udm 2026-12 build identity v1 blake3");
        hasher.update(&(self.files.len() as u64).to_le_bytes());
        for file in &self.files {
            hasher.update(&(file.path.as_str().len() as u64).to_le_bytes());
            hasher.update(file.path.as_str().as_bytes());
            hasher.update(&file.size.to_le_bytes());
            hasher.update(file.hash.as_bytes());
        }
        BuildId(hasher.finish().0)
    }

    pub fn validate(&self) -> Result<()> {
        self.chunking.validate()?;
        if self.files.len() + self.empty_dirs.len() > MAX_FILES {
            return Err(Error::new(ErrorKind::LimitExceeded, "too many files"));
        }
        if self.chunk_count() > MAX_CHUNKS {
            return Err(Error::new(ErrorKind::LimitExceeded, "too many chunks"));
        }
        let sorted = self.files.is_sorted_by(|a, b| a.path < b.path) && self.empty_dirs.is_sorted_by(|a, b| a < b);
        if !sorted {
            return Err(Error::malformed("entries are not in canonical order"));
        }

        let mut total = 0u64;
        for file in &self.files {
            total = total.checked_add(file.size).ok_or_else(|| Error::malformed("total size overflows"))?;
            validate_file(file, &self.chunking)?;
        }
        self.validate_names()
    }

    fn validate_names(&self) -> Result<()> {
        let mut leaves = HashSet::with_capacity(self.files.len() + self.empty_dirs.len());
        for path in self.files.iter().map(|f| &f.path).chain(&self.empty_dirs) {
            if !leaves.insert(path.collision_key()) {
                return Err(Error::malformed(format!("{path} collides with another name")));
            }
        }
        // Every ancestor must be spelled one way and must not itself be a leaf.
        let mut dirs = std::collections::HashMap::new();
        for path in self.files.iter().map(|f| &f.path).chain(&self.empty_dirs) {
            for dir in path.ancestors() {
                let key = dir.collision_key();
                if leaves.contains(&key) {
                    return Err(Error::malformed(format!("{dir} is used as both a file and a folder")));
                }
                if *dirs.entry(key).or_insert_with(|| dir.clone()) != dir {
                    return Err(Error::malformed(format!("{dir} is spelled in more than one way")));
                }
            }
        }
        Ok(())
    }
}

fn validate_file(file: &FileEntry, chunking: &ChunkingParams) -> Result<()> {
    let bad = |what: &str| Err(Error::malformed(format!("{}: {what}", file.path)));
    if file.size > MAX_FILE_BYTES {
        return Err(Error::new(ErrorKind::LimitExceeded, format!("{} is too large", file.path)));
    }
    if file.attributes.0 & !FileAttributes::KNOWN != 0 {
        return bad("unknown attributes");
    }
    if file.chunks.iter().any(|c| c.len == 0 || c.len > chunking.max) {
        return bad("chunk length out of range");
    }
    if file.chunks.iter().map(|c| u64::from(c.len)).sum::<u64>() != file.size {
        return bad("chunks do not add up to the file size");
    }
    Ok(())
}
