//! Names: spelling, normalisation, length, and folders that change into files.

use std::fs;

use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{ChunkingParams, Manifest, MemoryBlobs, OpContext, RelPath};

use super::{Case, Version, faulty, plan, unlock};
use crate::engine::apply_in;
use crate::env::Env;
use crate::{Apply, ConflictPolicy, InterruptedStage, interrupted, managed_base, preflight, restore, resume};

/// A folder whose name changes case but which also holds the user's files.
fn respelled() -> Case {
    Case::new(
        Version::of(Tree::new().file("Folder/Sub/a.txt", "same").file("Folder/b.txt", "old")),
        Version::of(Tree::new().file("folder/sub/a.txt", "same").file("folder/b.txt", "new")),
        Tree::new(),
    )
}

#[test]
fn a_folder_kept_alive_by_the_users_files_still_gets_its_new_spelling() {
    let case = respelled();
    let mine = |tree: &Tree, dir: &str| Version::of(tree.clone().file(&format!("{dir}/mine.txt"), "mine"));
    let expected = mine(&case.new.tree, "folder/sub");
    let before = mine(&case.old.tree, "Folder/Sub");
    let folder = || {
        let dir = case.folder();
        fs::write(dir.path().join("Folder/Sub/mine.txt"), "mine").unwrap();
        dir
    };
    let dir = folder();
    case.apply(dir.path()).unwrap();
    assert_eq!(Version::read(dir.path()), expected);
    // What the next scan finds is exactly the version.
    let scan = Version::read(dir.path()).manifest();
    let base = managed_base(&scan, Some(&case.target), &case.target).unwrap();
    assert_eq!(base.build_id(), case.target.build_id());

    for step in 0.. {
        for undo in [false, true] {
            let dir = folder();
            let (env, _) = faulty(None, Some(step));
            if apply_in(case.request(dir.path(), None), &env, &OpContext::detached()).is_ok() {
                return;
            }
            if interrupted(dir.path()).unwrap().is_none() {
                continue;
            }
            if undo {
                restore(dir.path(), &OpContext::detached()).unwrap();
                assert_eq!(Version::read(dir.path()), before, "restored after a crash at {step}");
            } else {
                resume(dir.path(), &case.blobs, None, &OpContext::detached()).unwrap();
                assert_eq!(Version::read(dir.path()), expected, "resumed after a crash at {step}");
            }
        }
    }
}

#[test]
fn a_users_folder_takes_the_spelling_of_the_version() {
    let case = Case::new(
        Version::of(Tree::new().file("x", "x")),
        Version::of(Tree::new().file("x", "x").file("mods/core/readme.txt", "read me")),
        Tree::new().file("Mods/Core/mine.txt", "mine"),
    );
    let dir = case.folder();
    case.apply(dir.path()).unwrap();
    let expected = case.new.tree.clone().file("mods/core/mine.txt", "mine");
    assert_eq!(Version::read(dir.path()).tree, expected);
}

#[test]
fn a_changed_file_in_a_folder_that_becomes_a_file_is_kept() {
    let case = Case::new(
        Version::of(Tree::new().file("thing/deep/a.txt", "old a").file("thing/b.txt", "old b")),
        Version::of(Tree::new().file("thing", "a file now")),
        Tree::new(),
    );
    for (policy, kept) in [(ConflictPolicy::KeepCopies, true), (ConflictPolicy::Overwrite, false)] {
        let dir = case.folder();
        fs::write(dir.path().join("thing/deep/a.txt"), "my a").unwrap();
        let scan = Version::read(dir.path()).manifest();
        let base = managed_base(&scan, Some(&case.base), &case.target).unwrap();
        let update = plan(&base, &case.target);
        let check = preflight(dir.path(), Some(&case.base), &base, &case.target, &update).unwrap();
        let conflicts: Vec<_> = check.conflicts.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(conflicts, ["thing/deep/a.txt"], "the folder itself holds nothing unknown");
        let request = Apply { base: &base, plan: &update, conflicts: policy, ..case.request(dir.path(), None) };
        let report = crate::apply(request, &OpContext::detached()).unwrap();
        let mut expected = case.new.tree.clone();
        if kept {
            expected = expected.file("thing (your copy)/deep/a (your copy).txt", "my a");
            assert!(report.kept_copies.iter().any(|c| c.as_str() == "thing (your copy)/deep/a (your copy).txt"));
        }
        assert_eq!(Version::read(dir.path()).tree, expected, "{policy:?}");
        for copy in &report.kept_copies {
            assert!(copy.to_native(dir.path()).exists(), "{copy} was reported");
        }
    }
}

/// Windows tells the two apart, but no version may contain both.
#[test]
fn a_name_that_only_changes_its_normalisation_can_be_updated() {
    let case = Case::new(
        Version::of(Tree::new().file("cafe\u{301}.txt", "old").file("cafe\u{301}/x", "x")),
        Version::of(Tree::new().file("caf\u{e9}.txt", "new").file("caf\u{e9}/x", "x")),
        Tree::new(),
    );
    let dir = case.folder();
    case.apply(dir.path()).unwrap();
    case.assert_new(dir.path(), "renormalised");
}

#[test]
fn paths_beyond_the_classic_limit_work_throughout() {
    let part = "a folder name of some length ".repeat(4).trim_end().to_owned();
    let deep = [part.as_str(); 3].join("/");
    let case = Case::new(
        Version::of(Tree::new().file(&format!("{deep}/old.bin"), random_bytes(1, 20_000)).file("Case/x", "x")),
        Version::of(Tree::new().file(&format!("{deep}/more/new.bin"), random_bytes(1, 20_000)).file("case/x", "y")),
        Tree::new().file(&format!("{deep}/mine.txt"), "mine"),
    );
    let outer = tempfile::tempdir().unwrap();
    // The work folder itself lies beyond the limit too.
    let root = [part.as_str(); 2].iter().fold(outer.path().to_owned(), |path, part| path.join(part));
    let create = || {
        _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        case.untracked.write_to(&root);
        case.old.write(&root);
    };
    create();
    assert!(root.join(".udm/tx").as_os_str().len() > 240 && root.join(&deep).as_os_str().len() > 500);
    let (env, fault) = faulty(None, None);
    apply_in(case.request(&root, None), &env, &OpContext::detached()).unwrap();
    case.assert_new(&root, "applied");
    create();
    // Late enough for files to be on the move.
    let (env, _) = faulty(None, Some(fault.steps() - 6));
    apply_in(case.request(&root, None), &env, &OpContext::detached()).unwrap_err();
    assert_eq!(interrupted(&root).unwrap().unwrap().stage, InterruptedStage::Installing);
    restore(&root, &OpContext::detached()).unwrap();
    case.assert_old(&root, "restored");
}

/// Everything is flushed by itself where the order of changes is not kept.
#[test]
fn a_file_system_without_ordered_changes_gives_the_same_result() {
    let case = super::rich_case();
    let dir = case.folder();
    let env = Env { ordered: Some(false), ..Env::real() };
    apply_in(case.request(dir.path(), None), &env, &OpContext::detached()).unwrap();
    case.assert_new(dir.path(), "applied");
    unlock(dir.path());
}

/// The two versions share no chunk, but the file is the same.
#[test]
fn a_file_that_stays_whole_needs_no_history_however_it_was_chunked() {
    let content = random_bytes(5, 90_000);
    let old = Version::of(Tree::new().file("from.bin", content.clone()).file("gone.bin", random_bytes(6, 30_000)));
    let new = Tree::new().file("to.bin", content);
    let target: Manifest = new.manifest(ChunkingParams::with_average(16 * 1024));
    let base = old.manifest();
    let update = plan(&base, &target);
    let dir = old.tree.materialize();
    let (history, none) = (MemoryBlobs::new(), MemoryBlobs::new());
    let case = Case::new(old, Version::of(new.clone()), Tree::new());
    let request =
        Apply { base: &base, target: &target, plan: &update, blobs: &none, ..case.request(dir.path(), Some(&history)) };
    let report = crate::apply(request, &OpContext::detached()).unwrap();
    assert_eq!((report.files_moved, report.files_written), (1, 0));
    assert_eq!(Version::read(dir.path()).tree, new);
    let gone = base.file(&RelPath::parse("gone.bin").unwrap()).unwrap();
    assert_eq!(history.len(), gone.chunks.len());
    assert_eq!(base.chunking, TEST_CHUNKING);
}
