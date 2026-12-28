//! Fixtures shared by the tests: a planner of their own, a folder to update
//! and snapshots to compare it with.

mod behaviour;
mod crash;
mod folders;
mod hostile;
mod races;
mod random;

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{
    BlobRef, BlobSink, ContentHash, FileAttributes, FilePlan, Manifest, MemoryBlobs, OpContext, PlanStats, RelPath,
    Removal, Result, Segment, TransactionId, UpdatePlan,
};

use crate::env::{Env, Fault};
use crate::{Apply, ApplyReport, ConflictPolicy};

/// Copies whole files, reuses any chunk the old version has and takes the rest
/// from blobs.
pub(crate) fn plan(base: &Manifest, target: &Manifest) -> UpdatePlan {
    let whole: HashMap<ContentHash, &RelPath> = base.files.iter().map(|f| (f.hash, &f.path)).collect();
    let mut chunks = HashMap::new();
    for file in &base.files {
        for (offset, chunk) in file.located_chunks() {
            chunks.entry(chunk.hash).or_insert((&file.path, offset));
        }
    }
    let files = target
        .files
        .iter()
        .filter(|f| base.file(&f.path).is_none_or(|b| b.hash != f.hash))
        .map(|file| match whole.get(&file.hash) {
            Some(&source) => FilePlan::CopyOf { path: file.path.clone(), source: source.clone() },
            None => FilePlan::Assemble {
                path: file.path.clone(),
                segments: file
                    .chunks
                    .iter()
                    .map(|chunk| match chunks.get(&chunk.hash) {
                        Some(&(source, offset)) => {
                            Segment::Local { source: source.clone(), offset, len: u64::from(chunk.len) }
                        }
                        None => Segment::Blob(BlobRef { hash: chunk.hash, len: chunk.len }),
                    })
                    .collect(),
            },
        })
        .collect();
    let removals = base
        .files
        .iter()
        .filter(|f| target.file(&f.path).is_none())
        .map(|f| Removal { path: f.path.clone(), expected: f.hash })
        .collect();
    UpdatePlan { base: base.build_id(), target: target.build_id(), files, removals, stats: PlanStats::default() }
}

/// A version of a folder: content and the files that are read-only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Version {
    pub tree: Tree,
    pub read_only: BTreeSet<String>,
}

impl Version {
    pub fn of(tree: Tree) -> Self {
        Self { tree, read_only: BTreeSet::new() }
    }

    pub fn manifest(&self) -> Manifest {
        let mut manifest = self.tree.manifest(TEST_CHUNKING);
        for file in &mut manifest.files {
            if self.read_only.contains(file.path.as_str()) {
                file.attributes = FileAttributes::READ_ONLY;
            }
        }
        manifest
    }

    pub fn write(&self, root: &Path) {
        self.tree.write_to(root);
        for path in &self.read_only {
            udm_platform::set_read_only(&root.join(path), true).unwrap();
        }
    }

    pub fn read(root: &Path) -> Self {
        let tree = Tree::read_from(root);
        let read_only = tree
            .0
            .keys()
            .filter(|p| !p.ends_with('/') && fs::metadata(root.join(p)).unwrap().permissions().readonly())
            .cloned()
            .collect();
        Self { tree, read_only }
    }

    /// This version with the user's own files added.
    pub fn with(&self, untracked: &Tree) -> Self {
        let mut all = self.clone();
        all.tree.0.extend(untracked.0.clone());
        all
    }
}

/// One update to try: versions, the user's own files and what is derived from
/// them.
pub(crate) struct Case {
    pub old: Version,
    pub new: Version,
    pub untracked: Tree,
    pub base: Manifest,
    pub target: Manifest,
    pub plan: UpdatePlan,
    pub blobs: MemoryBlobs,
}

impl Case {
    pub fn new(old: Version, new: Version, untracked: Tree) -> Self {
        let (base, target) = (old.manifest(), new.manifest());
        let plan = plan(&base, &target);
        plan.validate(&base, &target).unwrap();
        let blobs = new.tree.blobs(TEST_CHUNKING);
        Self { old, new, untracked, base, target, plan, blobs }
    }

    pub fn folder(&self) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        self.untracked.write_to(dir.path());
        self.old.write(dir.path());
        dir
    }

    pub fn request<'a>(&'a self, root: &'a Path, history: Option<&'a dyn BlobSink>) -> Apply<'a> {
        Apply {
            id: TransactionId::new(),
            root,
            installed: Some(&self.base),
            base: &self.base,
            target: &self.target,
            plan: &self.plan,
            blobs: &self.blobs,
            history,
            conflicts: ConflictPolicy::Stop,
        }
    }

    pub fn apply(&self, root: &Path) -> Result<ApplyReport> {
        crate::apply(self.request(root, None), &OpContext::detached())
    }

    pub fn assert_old(&self, root: &Path, context: &str) {
        assert_eq!(Version::read(root), self.old.with(&self.untracked), "old version expected: {context}");
    }

    pub fn assert_new(&self, root: &Path, context: &str) {
        assert_eq!(Version::read(root), self.new.with(&self.untracked), "new version expected: {context}");
    }
}

/// One thread, so that step numbers mean the same in every run.
pub(crate) fn faulty(error_at: Option<u64>, crash_at: Option<u64>) -> (Env, Arc<Fault>) {
    let fault = Arc::new(Fault::new(error_at, crash_at));
    (Env { workers: Some(1), fault: Some(fault.clone()), ..Env::real() }, fault)
}

/// Every kind of change at once, with the user's files next to the tracked
/// ones.
pub(crate) fn rich_case() -> Case {
    let big = random_bytes(1, 60_000);
    let mut patched = big.clone();
    patched[20_000..24_000].copy_from_slice(&random_bytes(2, 4_000));
    patched.extend_from_slice(&random_bytes(3, 7_000));
    let old = Tree::new()
        .file("keep.txt", "unchanged")
        .file("data/big.bin", big)
        .file("remove.txt", "goes away")
        .file("swap/a.bin", random_bytes(4, 9_000))
        .file("swap/b.bin", random_bytes(5, 11_000))
        .file("move/from.bin", random_bytes(6, 20_000))
        .file("ro.txt", "locked down")
        .file("Case.txt", "same content")
        .file("Folder/inner.txt", "folder spelled with a capital")
        .file("f2d", "a file that becomes a folder")
        .file("d2f/x.txt", "x")
        .file("d2f/sub/y.txt", "y")
        .file("gone/deep/only.txt", "the last file here")
        .file("shared/tracked.txt", "removed beside a user file")
        .file("emptied.txt", "soon empty")
        .dir("old-empty");
    let new = Tree::new()
        .file("keep.txt", "unchanged")
        .file("data/big.bin", patched)
        .file("swap/a.bin", random_bytes(5, 11_000))
        .file("swap/b.bin", random_bytes(4, 9_000))
        .file("move/to/deeper.bin", random_bytes(6, 20_000))
        .file("ro.txt", "new locked content")
        .file("case.txt", "same content")
        .file("folder/inner.txt", "folder spelled with a capital")
        .file("f2d/inside.txt", "inside")
        .file("d2f", "a folder that became a file")
        .file("added/fresh.bin", random_bytes(7, 15_000))
        .file("emptied.txt", "")
        .dir("new-empty");
    let untracked = Tree::new()
        .file("notes.txt", "my notes")
        .file("mods/mine.mod", random_bytes(8, 500))
        .file("shared/mine.sav", "my save")
        .file("swap/mine.cfg", "settings");
    let old = Version { tree: old, read_only: BTreeSet::from(["ro.txt".to_owned(), "move/from.bin".to_owned()]) };
    let new = Version { tree: new, read_only: BTreeSet::from(["ro.txt".to_owned(), "added/fresh.bin".to_owned()]) };
    Case::new(old, new, untracked)
}

/// Read-only files would otherwise survive the temporary folder.
pub(crate) fn unlock(root: &Path) {
    for path in Tree::read_from(root).0.keys().filter(|p| !p.ends_with('/')) {
        _ = udm_platform::set_read_only(&root.join(path), false);
    }
}
