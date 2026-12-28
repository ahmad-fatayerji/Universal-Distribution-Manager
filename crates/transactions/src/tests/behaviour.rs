//! Ordinary runs, refusals and hostile surroundings.

use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{
    BlobRef, BlobSource, CancelToken, Error, ErrorKind, MemoryBlobs, OpContext, Phase, Progress, RelPath, Result,
};

use super::{Case, Version, faulty, plan, rich_case, unlock};
use crate::engine::apply_in;
use crate::env::Env;
use crate::{Apply, ConflictPolicy, ConflictReason, InterruptedStage, interrupted, managed_base, preflight, restore};

fn path(text: &str) -> RelPath {
    RelPath::parse(text).unwrap()
}

fn simple() -> Case {
    Case::new(
        Version::of(Tree::new().file("a.bin", random_bytes(1, 30_000)).file("b.txt", "old b").file("c.txt", "c")),
        Version::of(Tree::new().file("a.bin", random_bytes(2, 30_000)).file("b.txt", "new b").file("d.txt", "d")),
        Tree::new().file("user.sav", "save"),
    )
}

/// The update fails with `kind` and the folder is exactly as before.
fn refused(case: &Case, root: &Path, request: Apply, env: &Env, kind: ErrorKind) -> Error {
    let before = Version::read(root);
    let error = apply_in(request, env, &OpContext::detached()).unwrap_err();
    assert_eq!(error.kind(), kind, "{error}");
    assert_eq!(Version::read(root), before);
    assert!(interrupted(root).unwrap().is_none());
    assert!(case.plan.validate(&case.base, &case.target).is_ok());
    error
}

#[test]
fn an_update_changes_exactly_what_differs() {
    let case = rich_case();
    let dir = case.folder();
    let report = case.apply(dir.path()).unwrap();
    case.assert_new(dir.path(), "applied");
    // The swapped pair and the moved file were renamed, not rewritten.
    assert!(report.files_moved >= 3, "{report:?}");
    assert!(report.kept_copies.is_empty());
    assert!(!dir.path().join(".udm/tx").read_dir().unwrap().any(|_| true));
    assert!(crate::resume(dir.path(), &case.blobs, None, &OpContext::detached()).unwrap().id.is_none());
    restore(dir.path(), &OpContext::detached()).unwrap();
    case.assert_new(dir.path(), "nothing left to undo");
    unlock(dir.path());
}

/// What the report says about a file can be relied on without reading it again.
#[test]
fn written_files_are_reported_as_they_are_in_place() {
    let case = rich_case();
    let dir = case.folder();
    let report = case.apply(dir.path()).unwrap();
    assert_eq!(report.verified.len() as u64, report.files_written);
    for (path, stamp) in &report.verified {
        let file = std::fs::File::open(dir.path().join(path.as_str())).unwrap();
        assert_eq!(udm_platform::file_stamp(&file).unwrap(), *stamp, "{path}");
        assert_eq!(case.target.file(path).unwrap().size, stamp.size);
    }
    unlock(dir.path());

    // Other file systems have times too coarse to tell.
    let dir = case.folder();
    let env = Env { ordered: Some(false), ..Env::real() };
    let report = apply_in(case.request(dir.path(), None), &env, &OpContext::detached()).unwrap();
    assert!(report.files_written > 0 && report.verified.is_empty());
    unlock(dir.path());
}

#[test]
fn moving_a_file_needs_no_space_and_no_data() {
    let content = random_bytes(3, 100_000);
    let case = Case::new(
        Version::of(Tree::new().file("old/name.bin", content.clone())),
        Version::of(Tree::new().file("new/name.bin", content)),
        Tree::new(),
    );
    let dir = case.folder();
    let check = preflight(dir.path(), Some(&case.base), &case.base, &case.target, &case.plan).unwrap();
    assert_eq!((check.staging_bytes, check.final_change), (0, 0));
    let empty = MemoryBlobs::new();
    let request = Apply { blobs: &empty, ..case.request(dir.path(), None) };
    let report = crate::apply(request, &OpContext::detached()).unwrap();
    assert_eq!((report.files_moved, report.files_written, report.files_removed), (1, 0, 0));
    case.assert_new(dir.path(), "moved");
}

#[test]
fn parallel_staging_gives_the_same_result() {
    let mut old = Tree::new();
    let mut new = Tree::new();
    for i in 0..200u64 {
        old = old.file(&format!("d{}/f{i}", i % 7), random_bytes(i, 9_000));
        new = new.file(&format!("d{}/f{i}", i % 7), random_bytes(i + 1, 9_000));
    }
    let case = Case::new(Version::of(old), Version::of(new), Tree::new());
    let dir = case.folder();
    let env = Env { workers: Some(8), ..Env::real() };
    let history = MemoryBlobs::new();
    apply_in(case.request(dir.path(), Some(&history)), &env, &OpContext::detached()).unwrap();
    case.assert_new(dir.path(), "parallel");
    for blob in plan(&case.target, &case.base).needed_blobs() {
        assert!(history.contains(&blob));
    }
}

#[test]
fn deltas_are_decoded_against_the_verified_old_file() {
    let old = random_bytes(4, 200_000);
    let mut new = old.clone();
    // Small edits everywhere: no chunk survives, but almost every byte does.
    new.iter_mut().step_by(1_500).for_each(|byte| *byte ^= 0x55);
    let case = Case::new(
        Version::of(Tree::new().file("f.bin", old)),
        Version::of(Tree::new().file("f.bin", new)),
        Tree::new(),
    );
    let (old_dir, new_dir) = (case.old.tree.materialize(), case.new.tree.materialize());
    let blobs = case.new.tree.blobs(TEST_CHUNKING);
    let refined = udm_delta::refine(
        udm_delta::plan(&case.base, &case.target).unwrap(),
        &case.base,
        &case.target,
        &udm_platform::SafeRoot::open(new_dir.path()).unwrap(),
        udm_delta::OldData::Files(&udm_platform::SafeRoot::open(old_dir.path()).unwrap()),
        udm_delta::Effort::Maximum,
        &blobs,
        &OpContext::detached(),
    )
    .unwrap();
    assert!(refined.files.iter().any(|f| matches!(f, udm_core::FilePlan::Delta { .. })), "{refined:?}");
    let dir = case.folder();
    let request = Apply { plan: &refined, blobs: &blobs, ..case.request(dir.path(), None) };
    crate::apply(request, &OpContext::detached()).unwrap();
    case.assert_new(dir.path(), "from a delta");
}

#[test]
fn not_enough_space_is_refused_before_anything_happens() {
    let case = simple();
    let dir = case.folder();
    let env = Env { free_space: |_| Ok(1000), ..Env::real() };
    let error = refused(&case, dir.path(), case.request(dir.path(), None), &env, ErrorKind::InsufficientSpace);
    assert!(matches!(error, Error::InsufficientSpace { available: 1000, needed } if needed > 30_000), "{error}");
    // Whoever shows an update beforehand comes to the same number.
    let request = case.request(dir.path(), None);
    let shown = crate::preflight(dir.path(), request.installed, request.base, request.target, request.plan).unwrap();
    let expected = crate::space_needed(shown.staging_bytes, request.plan.files.len());
    assert!(matches!(error, Error::InsufficientSpace { needed, .. } if needed == expected), "{error}");
}

struct Damaged(MemoryBlobs);

impl BlobSource for Damaged {
    fn contains(&self, _: &BlobRef) -> bool {
        true
    }
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        let mut bytes = self.0.read(blob)?;
        bytes[0] ^= 1;
        Ok(bytes)
    }
}

#[test]
fn bad_or_missing_data_changes_nothing() {
    let case = simple();
    let dir = case.folder();
    let damaged = Damaged(case.new.tree.blobs(TEST_CHUNKING));
    let request = Apply { blobs: &damaged, ..case.request(dir.path(), None) };
    refused(&case, dir.path(), request, &Env::real(), ErrorKind::Corrupted);
    let empty = MemoryBlobs::new();
    let request = Apply { blobs: &empty, ..case.request(dir.path(), None) };
    refused(&case, dir.path(), request, &Env::real(), ErrorKind::MissingData);
}

#[test]
fn an_original_changed_after_the_scan_stops_the_update() {
    let case = rich_case();
    // Replaced, removed, moved and partly reused originals.
    for victim in ["data/big.bin", "remove.txt", "move/from.bin", "d2f/sub/y.txt"] {
        let dir = case.folder();
        unlock(dir.path());
        let mut bytes = fs::read(dir.path().join(victim)).unwrap();
        bytes[0] ^= 1;
        fs::write(dir.path().join(victim), bytes).unwrap();
        let request = case.request(dir.path(), None);
        let error = refused(&case, dir.path(), request, &Env::real(), ErrorKind::SourceChanged);
        assert!(error.to_string().contains(victim), "{error}");
        fs::remove_file(dir.path().join(victim)).unwrap();
        refused(&case, dir.path(), case.request(dir.path(), None), &Env::real(), ErrorKind::SourceChanged);
    }
}

#[test]
fn a_file_open_elsewhere_is_named_and_nothing_changes() {
    let case = simple();
    // Unreadable to others, and readable but not replaceable.
    for share in [0, 1] {
        let dir = case.folder();
        let held = OpenOptions::new().read(true).share_mode(share).open(dir.path().join("b.txt")).unwrap();
        let check = preflight(dir.path(), Some(&case.base), &case.base, &case.target, &case.plan).unwrap();
        assert_eq!(check.blocked_by.len(), 1, "this process holds the file");
        let error = apply_in(case.request(dir.path(), None), &Env::real(), &OpContext::detached()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::FileInUse, "{error}");
        assert!(error.to_string().contains("b.txt"), "{error}");
        drop(held);
        case.assert_old(dir.path(), "after the refusal");
        assert!(interrupted(dir.path()).unwrap().is_none());
        case.apply(dir.path()).unwrap();
        case.assert_new(dir.path(), "once closed");
    }
}

#[test]
fn links_inside_the_folder_are_never_followed() {
    let outside = Tree::new().file("x.txt", "outside").materialize();
    let case = Case::new(
        Version::of(Tree::new().file("keep", "k")),
        Version::of(Tree::new().file("keep", "k").file("link/x.txt", "new")),
        Tree::new(),
    );
    let dir = case.folder();
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(dir.path().join("link"))
        .arg(outside.path())
        .output()
        .unwrap();
    assert!(made.status.success());
    let error = case.apply(dir.path()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnsafePath, "{error}");
    assert_eq!(fs::read_to_string(outside.path().join("x.txt")).unwrap(), "outside");
    fs::remove_dir(dir.path().join("link")).unwrap();
}

#[test]
fn a_junction_as_work_folder_is_refused() {
    let outside = tempfile::tempdir().unwrap();
    let case = simple();
    let dir = case.folder();
    std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(dir.path().join(".udm"))
        .arg(outside.path())
        .output()
        .unwrap();
    assert_eq!(case.apply(dir.path()).unwrap_err().kind(), ErrorKind::UnsafePath);
    assert!(outside.path().read_dir().unwrap().next().is_none());
    fs::remove_dir(dir.path().join(".udm")).unwrap();
}

/// Tries to start a second update while the first one is staging.
struct Reentrant<'a> {
    case: &'a Case,
    root: &'a Path,
    seen: AtomicBool,
}

impl BlobSource for Reentrant<'_> {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.case.blobs.contains(blob)
    }
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        if !self.seen.swap(true, Ordering::SeqCst) {
            assert_eq!(self.case.apply(self.root).unwrap_err().kind(), ErrorKind::Busy);
            assert_eq!(interrupted(self.root).unwrap_err().kind(), ErrorKind::Busy);
            assert_eq!(restore(self.root, &OpContext::detached()).unwrap_err().kind(), ErrorKind::Busy);
        }
        self.case.blobs.read(blob)
    }
}

#[test]
fn only_one_operation_works_on_a_folder() {
    let case = simple();
    let dir = case.folder();
    let source = Reentrant { case: &case, root: dir.path(), seen: AtomicBool::new(false) };
    let request = Apply { blobs: &source, ..case.request(dir.path(), None) };
    crate::apply(request, &OpContext::detached()).unwrap();
    assert!(source.seen.load(Ordering::SeqCst));
    case.assert_new(dir.path(), "undisturbed");
}

#[test]
fn an_interrupted_update_must_be_resolved_first() {
    let case = rich_case();
    let dir = case.folder();
    let (env, _) = faulty(None, Some(8));
    apply_in(case.request(dir.path(), None), &env, &OpContext::detached()).unwrap_err();
    let pending = interrupted(dir.path()).unwrap().unwrap();
    assert_eq!(pending.stage, InterruptedStage::Preparing);
    assert_eq!(pending.target, case.target.build_id());
    assert!(!pending.needs_history);
    assert_eq!(case.apply(dir.path()).unwrap_err().kind(), ErrorKind::RecoveryRequired);
    restore(dir.path(), &OpContext::detached()).unwrap();
    case.assert_old(dir.path(), "discarded");
    case.apply(dir.path()).unwrap();
    unlock(dir.path());
}

#[test]
fn a_hostile_journal_is_rejected_and_nothing_is_touched() {
    let case = simple();
    let dir = case.folder();
    let id = udm_core::TransactionId::new();
    let tx = dir.path().join(".udm/tx").join(id.to_string());
    fs::create_dir_all(&tx).unwrap();
    for bytes in [b"rubbish".to_vec(), random_bytes(9, 4096), b"UDMTXREC\x01\x00".repeat(8)] {
        fs::write(tx.join("record"), bytes).unwrap();
        let kinds = [ErrorKind::Malformed, ErrorKind::Corrupted, ErrorKind::Unsupported];
        let error = interrupted(dir.path()).unwrap_err();
        assert!(kinds.contains(&error.kind()), "{error}");
        assert_eq!(case.apply(dir.path()).unwrap_err().kind(), ErrorKind::RecoveryRequired);
        case.assert_old(dir.path(), "journal rejected");
    }
}

#[test]
fn cancelling_while_preparing_or_installing_leaves_the_folder_as_it_was() {
    let case = rich_case();
    for phase in [Phase::Rebuilding, Phase::Installing, Phase::Verifying] {
        let dir = case.folder();
        let token = CancelToken::new();
        let cancel = token.clone();
        let hits = Arc::new(AtomicBool::new(false));
        let hit = hits.clone();
        let sink = move |progress: Progress| {
            if progress.phase == phase {
                hit.store(true, Ordering::SeqCst);
                cancel.cancel();
            }
        };
        let ctx = OpContext::new(Arc::new(sink), token);
        let env = Env { workers: Some(1), ..Env::real() };
        let error = apply_in(case.request(dir.path(), None), &env, &ctx).unwrap_err();
        assert!(hits.load(Ordering::SeqCst), "{phase:?} was never reported");
        assert!(error.is_cancelled(), "{phase:?}: {error}");
        case.assert_old(dir.path(), &format!("cancelled while {phase:?}"));
        assert!(interrupted(dir.path()).unwrap().is_none());
        unlock(dir.path());
    }
}

/// The user changed a file the update replaces and one it removes, and made a
/// file where the update adds one.
fn conflicted() -> (Case, tempfile::TempDir, udm_core::Manifest, udm_core::UpdatePlan) {
    let case = simple();
    let dir = case.folder();
    fs::write(dir.path().join("b.txt"), "my b").unwrap();
    fs::write(dir.path().join("c.txt"), "my c").unwrap();
    fs::write(dir.path().join("d.txt"), "my d").unwrap();
    let scan = Version::read(dir.path()).manifest();
    let base = managed_base(&scan, Some(&case.base), &case.target).unwrap();
    assert!(base.file(&path("user.sav")).is_none());
    assert_eq!(base.files.len(), 4);
    let update = plan(&base, &case.target);
    (case, dir, base, update)
}

#[test]
fn conflicts_are_reported_with_their_reason() {
    let (case, dir, base, update) = conflicted();
    let check = preflight(dir.path(), Some(&case.base), &base, &case.target, &update).unwrap();
    let found: Vec<_> = check.conflicts.iter().map(|c| (c.path.as_str(), c.reason)).collect();
    assert_eq!(
        found,
        [
            ("b.txt", ConflictReason::ModifiedLocally),
            ("c.txt", ConflictReason::ModifiedLocally),
            ("d.txt", ConflictReason::UntrackedInTheWay),
        ]
    );
    assert!(check.available > check.staging_bytes);
    let request = Apply { base: &base, plan: &update, ..case.request(dir.path(), None) };
    let error = refused(&case, dir.path(), request, &Env::real(), ErrorKind::Conflict);
    assert!(error.to_string().contains("b.txt"), "{error}");
}

#[test]
fn keeping_copies_never_overwrites_an_earlier_copy() {
    let (case, dir, base, update) = conflicted();
    fs::write(dir.path().join("b (your copy).txt"), "from last time").unwrap();
    let request =
        Apply { base: &base, plan: &update, conflicts: ConflictPolicy::KeepCopies, ..case.request(dir.path(), None) };
    let report = crate::apply(request, &OpContext::detached()).unwrap();
    let read = |name: &str| fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(read("b.txt"), "new b");
    assert_eq!(read("b (your copy).txt"), "from last time");
    assert_eq!(read("b (your copy 2).txt"), "my b");
    assert_eq!(read("c (your copy).txt"), "my c");
    assert_eq!(read("d (your copy).txt"), "my d");
    assert_eq!(read("d.txt"), "d");
    assert!(!dir.path().join("c.txt").exists());
    assert_eq!(report.kept_copies.len(), 3);
}

#[test]
fn overwriting_replaces_the_users_changes() {
    let (case, dir, base, update) = conflicted();
    let request =
        Apply { base: &base, plan: &update, conflicts: ConflictPolicy::Overwrite, ..case.request(dir.path(), None) };
    crate::apply(request, &OpContext::detached()).unwrap();
    case.assert_new(dir.path(), "overwritten");
}

#[test]
fn a_file_that_already_matches_the_target_is_no_conflict() {
    let case = simple();
    let dir = case.folder();
    fs::write(dir.path().join("b.txt"), "new b").unwrap();
    // Present but left out of the scan.
    fs::write(dir.path().join("d.txt"), "d").unwrap();
    let mut scan = Version::read(dir.path()).manifest();
    scan.files.retain(|f| f.path.as_str() != "d.txt");
    let base = managed_base(&scan, Some(&case.base), &case.target).unwrap();
    let update = plan(&base, &case.target);
    let check = preflight(dir.path(), Some(&case.base), &base, &case.target, &update).unwrap();
    assert_eq!(check.conflicts, []);
    let request = Apply { base: &base, plan: &update, ..case.request(dir.path(), None) };
    crate::apply(request, &OpContext::detached()).unwrap();
    case.assert_new(dir.path(), "no conflict");
}

#[test]
fn untracked_things_in_the_way_are_never_deleted() {
    let case = Case::new(
        Version::of(Tree::new().file("thing/tracked.txt", "t").file("other", "o")),
        Version::of(Tree::new().file("thing", "now a file").file("other", "o").file("blocked/new.txt", "n")),
        Tree::new().file("thing/mine.txt", "mine").dir("thing/my-empty").file("blocked", "my file"),
    );
    for policy in [ConflictPolicy::KeepCopies, ConflictPolicy::Overwrite] {
        let dir = case.folder();
        let check = preflight(dir.path(), Some(&case.base), &case.base, &case.target, &case.plan).unwrap();
        let found: Vec<_> = check.conflicts.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(found, ["blocked", "thing"]);
        refused(&case, dir.path(), case.request(dir.path(), None), &Env::real(), ErrorKind::Conflict);
        let request = Apply { conflicts: policy, ..case.request(dir.path(), None) };
        crate::apply(request, &OpContext::detached()).unwrap();
        let now = Version::read(dir.path()).tree;
        let mut expected =
            case.new.tree.clone().file("thing (your copy)/mine.txt", "mine").dir("thing (your copy)/my-empty");
        if policy == ConflictPolicy::KeepCopies {
            expected = expected.file("blocked (your copy)", "my file");
        }
        assert_eq!(now, expected, "{policy:?}");
    }
}

#[test]
fn files_of_neither_version_are_outside_the_managed_base() {
    let installed = Tree::new().file("Old.txt", "o").dir("empty").manifest(TEST_CHUNKING);
    let target = Tree::new().file("new.txt", "n").manifest(TEST_CHUNKING);
    let scan = Tree::new()
        .file("old.TXT", "changed")
        .file("new.txt", "n")
        .file("mod.pak", "m")
        .dir("empty")
        .dir("mine")
        .manifest(TEST_CHUNKING);
    let base = managed_base(&scan, Some(&installed), &target).unwrap();
    let names: Vec<_> = base.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(names, ["new.txt", "old.TXT"]);
    assert_eq!(base.empty_dirs, [path("empty")]);
    let base = managed_base(&scan, None, &target).unwrap();
    assert_eq!(base.files.len(), 1);
}
