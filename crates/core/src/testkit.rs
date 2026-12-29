//! Deterministic fixtures. Test-only: the scanner here is naive on purpose, so
//! that it can serve as an independent oracle for the real one.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::path::WORK_DIR;
use crate::{
    BlobRef, ChunkingParams, ContentHash, FileAttributes, FileEntry, Manifest, MemoryBlobs, RelPath, chunk_reader,
};

/// Small chunks, so that small fixtures still exercise multi-chunk paths.
pub const TEST_CHUNKING: ChunkingParams = ChunkingParams::with_average(4 * 1024);

/// Incompressible, reproducible bytes.
pub fn random_bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    blake3::Hasher::new_derive_key("udm testkit").update(&seed.to_le_bytes()).finalize_xof().fill(&mut out);
    out
}

/// Also what another program, such as a virus scanner, is still looking at because it
/// has just been written.
fn read_patiently(path: &Path) -> Vec<u8> {
    const IN_USE: i32 = 32;
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        match fs::read(path) {
            Err(error) if error.raw_os_error() == Some(IN_USE) && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(20));
            }
            read => return read.unwrap_or_else(|error| panic!("{}: {error}", path.display())),
        }
    }
}

/// An in-memory folder: path to content. A path ending in `/` is an empty folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tree(pub BTreeMap<String, Vec<u8>>);

impl Tree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn file(mut self, path: &str, bytes: impl Into<Vec<u8>>) -> Self {
        self.0.insert(path.into(), bytes.into());
        self
    }

    pub fn dir(mut self, path: &str) -> Self {
        self.0.insert(format!("{path}/"), Vec::new());
        self
    }

    pub fn without(mut self, path: &str) -> Self {
        self.0.remove(path);
        self
    }

    pub fn write_to(&self, root: &Path) {
        for (path, bytes) in &self.0 {
            let native = root.join(path);
            if path.ends_with('/') {
                fs::create_dir_all(native).unwrap();
            } else {
                fs::create_dir_all(native.parent().unwrap()).unwrap();
                fs::write(native, bytes).unwrap();
            }
        }
    }

    /// A fresh temporary folder holding this tree.
    pub fn materialize(&self) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        self.write_to(dir.path());
        dir
    }

    /// Reads a folder back, ignoring the application's own work directory.
    pub fn read_from(root: &Path) -> Self {
        let mut tree = Self::new();
        tree.read_dir(root, "");
        tree
    }

    fn read_dir(&mut self, dir: &Path, prefix: &str) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            if prefix.is_empty() && name.eq_ignore_ascii_case(WORK_DIR) {
                continue;
            }
            let path = format!("{prefix}{name}");
            if entry.file_type().unwrap().is_dir() {
                if fs::read_dir(entry.path()).unwrap().next().is_none() {
                    self.0.insert(format!("{path}/"), Vec::new());
                } else {
                    self.read_dir(&entry.path(), &format!("{path}/"));
                }
            } else {
                self.0.insert(path, read_patiently(&entry.path()));
            }
        }
    }

    pub fn manifest(&self, params: ChunkingParams) -> Manifest {
        let (mut files, mut dirs) = (Vec::new(), Vec::new());
        for (path, bytes) in &self.0 {
            if let Some(dir) = path.strip_suffix('/') {
                dirs.push(RelPath::parse(dir).unwrap());
                continue;
            }
            let mut chunks = Vec::new();
            chunk_reader(
                &bytes[..],
                params,
                |e| panic!("{e}"),
                |chunk, _| {
                    chunks.push(chunk);
                    Ok(())
                },
            )
            .unwrap();
            files.push(FileEntry {
                path: RelPath::parse(path).unwrap(),
                size: bytes.len() as u64,
                hash: ContentHash::of(bytes),
                attributes: FileAttributes::default(),
                chunks,
            });
        }
        Manifest::new(params, files, dirs).unwrap()
    }

    /// Every chunk of every file, as a peer that has this tree would serve.
    pub fn blobs(&self, params: ChunkingParams) -> MemoryBlobs {
        let blobs = MemoryBlobs::new();
        for bytes in self.0.values() {
            chunk_reader(
                &bytes[..],
                params,
                |e| panic!("{e}"),
                |chunk, data| {
                    let stored = blobs.insert(data);
                    assert_eq!(stored, BlobRef { hash: chunk.hash, len: chunk.len });
                    Ok(())
                },
            )
            .unwrap();
        }
        blobs
    }
}
