//! Serving the chunks of an installed folder to reconstruction and to peers.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use parking_lot::Mutex;
use rayon::prelude::*;
use udm_core::limits::MAX_BLOB_BYTES;
use udm_core::{BlobRef, BlobSource, ContentHash, Error, ErrorKind, Manifest, Result};
use udm_platform::SafeRoot;

use crate::read::read_at;

/// Files kept open for the next read. Windows lets an open file be replaced,
/// renamed or deleted, but not a folder above it.
const IDLE_FILES: usize = 32;

/// One place a chunk can be read from: 24 bytes, so that millions fit. Only the
/// front of the hash is kept; reading verifies all of it.
struct Location {
    prefix: u64,
    offset: u64,
    file: u32,
    len: u32,
}

fn prefix(hash: &ContentHash) -> u64 {
    u64::from_be_bytes(hash.0[..8].try_into().expect("a hash has 32 bytes"))
}

/// A [`BlobSource`] over a folder described by a manifest. Every read is checked
/// against the requested hash; a copy that no longer matches is skipped for the
/// next one. Reads from several threads do not wait for each other. Keeps some
/// files open, so drop it before renaming folders.
pub struct FolderBlobs {
    root: SafeRoot,
    manifest: Arc<Manifest>,
    /// Sorted by prefix, then file and offset.
    index: Vec<Location>,
    /// Open files nobody is reading from, the most recently used last. A reader
    /// takes one out, because Windows lets a handle do one read at a time.
    idle: Mutex<Vec<(u32, File)>>,
}

impl FolderBlobs {
    pub fn new(root: &Path, manifest: Arc<Manifest>) -> Result<Self> {
        let root = SafeRoot::open(root)?;
        let mut index = Vec::with_capacity(manifest.chunk_count());
        for (file, entry) in (0u32..).zip(&manifest.files) {
            index.extend(entry.located_chunks().map(|(offset, chunk)| Location {
                prefix: prefix(&chunk.hash),
                offset,
                file,
                len: chunk.len,
            }));
        }
        index.par_sort_unstable_by_key(|l| (l.prefix, l.file, l.offset));
        Ok(Self { root, manifest, index, idle: Mutex::default() })
    }

    fn locations(&self, blob: &BlobRef) -> impl Iterator<Item = &Location> {
        let wanted = prefix(&blob.hash);
        let len = blob.len;
        let start = self.index.partition_point(|l| l.prefix < wanted);
        self.index[start..].iter().take_while(move |l| l.prefix == wanted).filter(move |l| l.len == len)
    }

    fn take(&self, index: u32) -> Option<File> {
        let mut idle = self.idle.lock();
        let at = idle.iter().rposition(|(i, _)| *i == index)?;
        Some(idle.remove(at).1)
    }

    fn put_back(&self, index: u32, file: File) {
        let mut idle = self.idle.lock();
        let oldest = (idle.len() >= IDLE_FILES).then(|| idle.remove(0));
        idle.push((index, file));
        // Closed after the lock is released.
        drop(idle);
        drop(oldest);
    }

    /// Reads the chunk from one place, if it is still there.
    fn read_from(&self, location: &Location, blob: &BlobRef, buffer: &mut Vec<u8>) -> bool {
        buffer.resize(blob.len as usize, 0);
        let mut valid = |file: &File| {
            read_at(file, buffer, location.offset).unwrap_or(false) && ContentHash::of(buffer) == blob.hash
        };
        // A file kept open may have been replaced, so a failure is not final.
        let kept = self.take(location.file).filter(&mut valid);
        let path = &self.manifest.files[location.file as usize].path;
        // The quickest way to open a file. Its hint that reads are sequential
        // did not slow down reads in random order when measured.
        let open = || self.root.open_to_scan(path).ok().map(|(file, _)| file).filter(&mut valid);
        match kept.or_else(open) {
            Some(file) => {
                self.put_back(location.file, file);
                true
            }
            None => false,
        }
    }
}

impl BlobSource for FolderBlobs {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.locations(blob).next().is_some()
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        if u64::from(blob.len) > MAX_BLOB_BYTES {
            return Err(Error::new(ErrorKind::LimitExceeded, "a data block is too large"));
        }
        let mut buffer = Vec::new();
        if self.locations(blob).any(|location| self.read_from(location, blob, &mut buffer)) {
            return Ok(buffer);
        }
        Err(Error::new(ErrorKind::MissingData, "a needed data block is no longer in the folder"))
    }
}
