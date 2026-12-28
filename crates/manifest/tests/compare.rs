//! Diffing, similarity and serving chunks from a folder.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::sync::Arc;

use proptest::prelude::*;
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{BlobRef, BlobSource, ContentHash, ErrorKind, Manifest, RelPath};
use udm_manifest::{FolderBlobs, diff, similarity};

fn manifest(tree: &Tree) -> Manifest {
    tree.manifest(TEST_CHUNKING)
}

#[test]
fn classifies_differences_and_pairs_moves_predictably() {
    let old = manifest(
        &Tree::new()
            .file("same", "s")
            .file("edited", "1")
            .file("gone", "g")
            .file("Readme.md", "r")
            .file("a/dup", "d")
            .file("b/dup", "d")
            .file("z/old-name", "n"),
    );
    let new = manifest(
        &Tree::new()
            .file("same", "s")
            .file("edited", "2")
            .file("fresh", "f")
            .file("README.md", "r")
            .file("c/other", "d")
            .file("d/dup", "d")
            .file("new-name", "n"),
    );
    let result = diff(&old, &new);
    let text = |p: &[RelPath]| p.iter().map(ToString::to_string).collect::<Vec<_>>();
    assert_eq!(result.unchanged, 1);
    assert_eq!(text(&result.modified), ["edited"]);
    assert_eq!(text(&result.added), ["fresh"]);
    assert_eq!(text(&result.removed), ["gone"]);
    let moved: Vec<String> = result.moved.iter().map(|(a, b)| format!("{a}>{b}")).collect();
    assert_eq!(moved, ["Readme.md>README.md", "a/dup>d/dup", "b/dup>c/other", "z/old-name>new-name"]);
    assert!(diff(&old, &old).is_empty());
}

#[test]
fn similarity_is_symmetric_and_bounded() {
    let a = manifest(&Tree::new().file("x", "1234").file("y", "12").file("only-a", "1"));
    let b = manifest(&Tree::new().file("X", "1234").file("y", "1234"));
    let empty = manifest(&Tree::new());
    assert_eq!(similarity(&a, &a), 1.0);
    assert_eq!(similarity(&a, &b), similarity(&b, &a));
    // x matches fully, y half as large counts 0.75, one name of three is alone.
    assert!((similarity(&a, &b) - 1.75 / 3.0).abs() < 1e-6);
    assert_eq!(similarity(&a, &empty), 0.0);
    assert_eq!(similarity(&empty, &empty), 0.0);
}

/// Trees with few names, spellings and contents, so that all kinds of
/// differences and many ambiguous moves occur.
fn small_tree() -> impl Strategy<Value = Tree> {
    let file = ("[ab]/[xyz]", any::<bool>(), 0u8..4);
    proptest::collection::vec(file, 0..8).prop_map(|files| {
        let mut taken = HashSet::new();
        files.into_iter().filter(|(name, ..)| taken.insert(name.clone())).fold(Tree::new(), |tree, (name, upper, n)| {
            let (folder, file) = name.split_once('/').unwrap();
            let file = if upper { file.to_uppercase() } else { file.to_owned() };
            tree.file(&format!("{folder}/{file}"), vec![b'x'; n.into()])
        })
    })
}

proptest! {
    #[test]
    fn differences_account_for_every_file(a in small_tree(), b in small_tree()) {
        let (old, new) = (manifest(&a), manifest(&b));
        let result = diff(&old, &new);
        let hash = |m: &Manifest, p: &RelPath| m.file(p).map(|f| f.hash);
        // Applying the differences to the old tree gives the new one.
        let mut tree: BTreeMap<RelPath, ContentHash> =
            old.files.iter().map(|f| (f.path.clone(), f.hash)).collect();
        for path in &result.removed {
            prop_assert!(tree.remove(path).is_some());
        }
        let moved: Vec<_> = result.moved.iter().map(|(from, to)| (to, tree.remove(from).unwrap())).collect();
        for (to, hash) in moved {
            prop_assert!(tree.insert(to.clone(), hash).is_none());
        }
        for path in &result.added {
            prop_assert!(tree.insert(path.clone(), hash(&new, path).unwrap()).is_none());
        }
        for path in &result.modified {
            prop_assert_ne!(tree.insert(path.clone(), hash(&new, path).unwrap()), hash(&new, path));
        }
        let expected: BTreeMap<RelPath, ContentHash> = new.files.iter().map(|f| (f.path.clone(), f.hash)).collect();
        prop_assert_eq!(tree, expected);
        // No content is both removed and added: that would be a move.
        let removed: HashSet<_> = result.removed.iter().map(|p| hash(&old, p)).collect();
        prop_assert!(result.added.iter().all(|p| !removed.contains(&hash(&new, p))));
        prop_assert!(result.added.is_sorted() && result.removed.is_sorted() && result.moved.is_sorted());

        let alike = similarity(&old, &new);
        prop_assert_eq!(alike, similarity(&new, &old));
        prop_assert!((0.0..=1.0).contains(&alike));
        prop_assert_eq!(similarity(&old, &old), if old.files.is_empty() { 0.0 } else { 1.0 });
    }
}

fn all_blobs(tree: &Tree) -> Vec<BlobRef> {
    manifest(tree).files.iter().flat_map(|f| &f.chunks).map(|c| BlobRef { hash: c.hash, len: c.len }).collect()
}

#[test]
fn serves_verified_chunks_and_falls_back_to_other_copies() {
    let shared = random_bytes(1, 200_000);
    let tree = Tree::new().file("first", shared.clone()).file("second", shared).file("third", random_bytes(2, 30_000));
    let dir = tree.materialize();
    let blobs = FolderBlobs::new(dir.path(), Arc::new(manifest(&tree))).unwrap();
    let wanted = all_blobs(&tree);
    let read_all = || {
        wanted.iter().all(|blob| {
            assert!(blobs.contains(blob));
            blobs.read(blob).is_ok_and(|bytes| bytes.len() == blob.len as usize && ContentHash::of(&bytes) == blob.hash)
        })
    };
    assert!(read_all());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| (0..20).for_each(|_| assert!(read_all())));
        }
    });

    // Open handles must not stop files from being replaced.
    fs::rename(dir.path().join("first"), dir.path().join("moved-away")).unwrap();
    assert!(read_all(), "served from the second copy");
    fs::write(dir.path().join("first"), random_bytes(3, 200_000)).unwrap();
    assert!(read_all());
    fs::write(dir.path().join("second"), "short").unwrap();
    fs::remove_file(dir.path().join("moved-away")).unwrap();
    let lost = all_blobs(&tree)[0];
    let fresh = FolderBlobs::new(dir.path(), Arc::new(manifest(&tree))).unwrap();
    assert_eq!(fresh.read(&lost).unwrap_err().kind(), ErrorKind::MissingData);

    let unknown = BlobRef { hash: ContentHash::of(b"never"), len: 5 };
    assert!(!blobs.contains(&unknown));
    assert_eq!(blobs.read(&unknown).unwrap_err().kind(), ErrorKind::MissingData);
    let oversized = BlobRef { hash: unknown.hash, len: u32::MAX };
    assert_eq!(blobs.read(&oversized).unwrap_err().kind(), ErrorKind::LimitExceeded);
}

#[test]
fn does_not_read_through_a_junction() {
    let tree = Tree::new().file("sub/data", random_bytes(1, 10_000));
    let outside = tree.materialize();
    let dir = tempfile::tempdir().unwrap();
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(dir.path().join("sub"))
        .arg(outside.path().join("sub"))
        .output()
        .unwrap();
    assert!(status.status.success());
    let blobs = FolderBlobs::new(dir.path(), Arc::new(manifest(&tree))).unwrap();
    assert_eq!(blobs.read(&all_blobs(&tree)[0]).unwrap_err().kind(), ErrorKind::MissingData);
}
