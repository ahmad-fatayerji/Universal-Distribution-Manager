//! The portable description of a folder's tracked content (spec 5).

use std::collections::HashSet;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::codec::at_most;
use crate::limits::{MAX_CHUNKS, MAX_FILE_BYTES, MAX_FILES, MAX_PATH_BYTES};
use crate::{BuildId, ChunkingParams, ContentHash, Error, ErrorKind, Hasher, RelPath, Result, names};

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
    #[serde(deserialize_with = "at_most::<MAX_FILES, _, _>")]
    pub files: Vec<FileEntry>,
    /// Folders without any tracked file. Created on install; not part of the
    /// identity, because programs create and remove such folders as they run.
    #[serde(deserialize_with = "at_most::<MAX_FILES, _, _>")]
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
        // Hashing is several times faster in large pieces than field by field.
        const PIECE: usize = 128 * 1024;
        let mut hasher = Hasher::with_domain("udm 2026-12 build identity v1 blake3");
        let mut piece = Vec::with_capacity(PIECE + 2 * MAX_PATH_BYTES);
        piece.extend_from_slice(&(self.files.len() as u64).to_le_bytes());
        for file in &self.files {
            piece.extend_from_slice(&(file.path.as_str().len() as u64).to_le_bytes());
            piece.extend_from_slice(file.path.as_str().as_bytes());
            piece.extend_from_slice(&file.size.to_le_bytes());
            piece.extend_from_slice(file.hash.as_bytes());
            if piece.len() >= PIECE {
                hasher.update(&piece);
                piece.clear();
            }
        }
        hasher.update(&piece);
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

        let (files, names) = rayon::join(
            || self.files.par_iter().with_min_len(1024).try_for_each(|file| validate_file(file, &self.chunking)),
            || if names::all_distinct(&self.files, &self.empty_dirs) { Ok(()) } else { self.explain_names() },
        );
        files?;
        self.files
            .iter()
            .try_fold(0u64, |total, file| total.checked_add(file.size))
            .ok_or_else(|| Error::malformed("total size overflows"))?;
        names
    }

    /// Finds out what is wrong with the names, if anything.
    fn explain_names(&self) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn entry(path: RelPath) -> FileEntry {
        FileEntry {
            path,
            size: 0,
            hash: ContentHash::of(b""),
            attributes: FileAttributes::default(),
            chunks: Vec::new(),
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]

        /// The fast check agrees with the plain one, including at the borders
        /// of the parts that are checked in parallel.
        #[test]
        fn the_fast_name_check_agrees_with_the_plain_one(
            files in prop::collection::btree_set("[aAbÄä-]{1,2}(/[aAbÄä.-]{1,2}x){0,3}", 0..9),
            dirs in prop::collection::btree_set("[aAbÄä]{1,2}(/[aAb]{1,2}x){0,2}", 0..4),
            filler in prop_oneof![9 => Just(0usize), 1 => 8180..8200usize],
        ) {
            let filler = (0..filler).map(|i| format!("!{:02}/{i:05}", i % 7));
            let mut files: Vec<_> = files.into_iter().chain(filler).map(|p| entry(RelPath::parse(&p).unwrap())).collect();
            files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
            let empty_dirs = dirs.iter().map(|p| RelPath::parse(p).unwrap()).collect();
            let manifest = Manifest { chunking: ChunkingParams::DEFAULT, files, empty_dirs };
            let plain = manifest.explain_names();
            prop_assert_eq!(names::all_distinct(&manifest.files, &manifest.empty_dirs), plain.is_ok(), "{:?}", plain);
        }
    }

    #[test]
    fn sizes_that_overflow_are_refused() {
        let huge = |path: &str| FileEntry { size: MAX_FILE_BYTES + 1, ..entry(RelPath::parse(path).unwrap()) };
        let manifest = Manifest { chunking: ChunkingParams::DEFAULT, files: vec![huge("a")], empty_dirs: Vec::new() };
        assert_eq!(manifest.validate().unwrap_err().kind(), ErrorKind::LimitExceeded);
    }
}
