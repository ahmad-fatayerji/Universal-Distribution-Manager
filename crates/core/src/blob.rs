//! Hash-addressed bytes. Patches, peers and the local history store all provide
//! blobs through the same interface, so reconstruction does not care where the
//! missing data comes from.

use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use crate::{ContentHash, Error, ErrorKind, OpContext, RelPath, Result};

/// A chunk, or an encoded per-file delta, identified by the hash of its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BlobRef {
    pub hash: ContentHash,
    pub len: u32,
}

pub trait BlobSource: Send + Sync {
    /// Whether [`BlobSource::read`] is expected to succeed.
    fn contains(&self, blob: &BlobRef) -> bool;

    /// Returns exactly the referenced bytes. Implementations MUST verify the
    /// length and hash before returning, and MUST reject blobs longer than
    /// [`crate::limits::MAX_BLOB_BYTES`] without allocating for them.
    /// A blob that is not available is [`ErrorKind::MissingData`].
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>>;

    /// Announces everything an operation will need, so that remote sources can
    /// download ahead and report progress. Blobs may be requested repeatedly.
    fn prepare(&self, blobs: &[BlobRef], ctx: &OpContext) -> Result<()> {
        let _ = (blobs, ctx);
        Ok(())
    }
}

pub trait BlobSink: Send + Sync {
    /// Stores bytes under their hash. Storing the same blob twice is a no-op.
    fn put(&self, blob: &BlobRef, bytes: &[u8]) -> Result<()>;

    /// Returns once everything stored so far survives a power loss.
    fn flush(&self) -> Result<()>;
}

/// A file of a [`FileTree`], read at any position.
pub trait TreeFile: Read + Seek + Send {}

impl<T: Read + Seek + Send> TreeFile for T {}

/// The files of one version, wherever their content is: in a folder, or put
/// together from stored blocks. Whoever reads them checks what it gets against
/// the version's file list.
pub trait FileTree: Send + Sync {
    /// [`ErrorKind::NotFound`] if the file cannot be had. A later read error
    /// may carry an [`Error`] inside the [`std::io::Error`].
    fn open(&self, path: &RelPath) -> Result<Box<dyn TreeFile>>;

    /// The folder most of it is read from, if any, to tell how its drive reads.
    fn folder(&self) -> Option<&Path>;
}

/// Checks bytes against a reference.
pub fn verify_blob(blob: &BlobRef, bytes: &[u8]) -> Result<()> {
    let actual = ContentHash::of(bytes);
    if bytes.len() as u64 == u64::from(blob.len) && actual == blob.hash {
        Ok(())
    } else {
        Err(Error::HashMismatch { what: "a data block".into(), expected: blob.hash, actual })
    }
}

/// In-memory store for tests and small operations.
#[derive(Default)]
pub struct MemoryBlobs(RwLock<HashMap<ContentHash, Vec<u8>>>);

impl MemoryBlobs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, bytes: impl Into<Vec<u8>>) -> BlobRef {
        let bytes = bytes.into();
        let blob = BlobRef { hash: ContentHash::of(&bytes), len: bytes.len() as u32 };
        self.0.write().unwrap().insert(blob.hash, bytes);
        blob
    }

    pub fn len(&self) -> usize {
        self.0.read().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl BlobSource for MemoryBlobs {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.0.read().unwrap().contains_key(&blob.hash)
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        let guard = self.0.read().unwrap();
        let bytes = guard
            .get(&blob.hash)
            .ok_or_else(|| Error::new(ErrorKind::MissingData, "a needed data block is not available"))?;
        verify_blob(blob, bytes)?;
        Ok(bytes.clone())
    }
}

impl BlobSink for MemoryBlobs {
    fn put(&self, blob: &BlobRef, bytes: &[u8]) -> Result<()> {
        verify_blob(blob, bytes)?;
        self.0.write().unwrap().insert(blob.hash, bytes.to_vec());
        Ok(())
    }
    fn flush(&self) -> Result<()> {
        Ok(())
    }
}
