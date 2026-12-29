//! The user, or a program, changes the folder while an update runs, and files
//! left behind by an interrupted run are not what they were.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use udm_core::testkit::{Tree, random_bytes};
use udm_core::{BlobRef, BlobSource, CancelToken, ErrorKind, MemoryBlobs, OpContext, Phase, Progress, Result};

use super::{Case, Version, faulty, rich_case, unlock};
use crate::engine::{apply_in, resume_in};
use crate::env::Env;
use crate::journal::WorkDir;
use crate::{Apply, InterruptedStage, interrupted, restore, resume, tidy};

/// Runs `action` once, the first time the operation reports `phase`.
fn at(phase: Phase, action: impl FnOnce() + Send + 'static) -> OpContext {
    let action = Mutex::new(Some(action));
    let sink = move |progress: Progress| {
        if progress.phase == phase
            && let Some(action) = action.lock().unwrap().take()
        {
            action();
        }
    };
    OpContext::new(Arc::new(sink), CancelToken::new())
}

/// Two files are replaced, two are removed and one is added. `c.txt` is the
/// first to move.
fn small_case() -> Case {
    Case::new(
        Version::of(
            Tree::new().file("a.txt", "old a").file("b.txt", "old b").file("c.txt", "old c").file("e.txt", "old e"),
        ),
        Version::of(Tree::new().file("a.txt", "new a").file("b.txt", "new b").file("d.txt", "new d")),
        Tree::new(),
    )
}

#[test]
fn a_file_saved_between_its_check_and_its_move_is_not_lost() {
    let case = small_case();
    // Replaced and removed.
    for victim in ["a.txt", "e.txt"] {
        let dir = case.folder();
        let path = dir.path().join(victim);
        // Same length, so that only the time gives it away.
        let ctx = at(Phase::Installing, move || fs::write(path, "MY OWN").unwrap());
        let request = case.request(dir.path(), None);
        let error = crate::apply(request, &ctx).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::SourceChanged, "{error}");
        assert!(error.to_string().contains(victim), "{error}");
        let mut expected = case.old.clone();
        expected.tree = expected.tree.file(victim, "MY OWN");
        assert_eq!(Version::read(dir.path()), expected);
        assert!(interrupted(dir.path()).unwrap().is_none());
    }
}

#[test]
fn a_file_created_in_the_way_is_never_overwritten() {
    let case = small_case();
    // Where a file was just removed, and where one is added.
    for (name, original) in [("c.txt", Some("old c")), ("d.txt", None)] {
        let dir = case.folder();
        let path = dir.path().join(name);
        let ctx = at(Phase::Installing, move || fs::write(path, "mine").unwrap());
        let error = crate::apply(case.request(dir.path(), None), &ctx).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Conflict, "{error}");
        let mut expected = case.old.tree.clone();
        expected = match original {
            // Its place belongs to the original again.
            Some(content) => expected.file(name, content).file("c (your copy).txt", "mine"),
            None => expected.file(name, "mine"),
        };
        assert_eq!(Version::read(dir.path()).tree, expected);
        assert!(interrupted(dir.path()).unwrap().is_none());
    }
}

#[test]
fn a_rebuilt_file_edited_before_an_undo_is_kept() {
    let case = small_case();
    let dir = case.folder();
    let (a, d) = (dir.path().join("a.txt"), dir.path().join("d.txt"));
    let ctx = at(Phase::Verifying, move || {
        fs::write(a, "edited").unwrap();
        fs::write(d, "changed").unwrap();
    });
    let env = Env { workers: Some(1), ..Env::real() };
    let error = apply_in(case.request(dir.path(), None), &env, &ctx).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Corrupted, "{error}");
    let expected = case.old.tree.clone().file("a (your copy).txt", "edited").file("d (your copy).txt", "changed");
    assert_eq!(Version::read(dir.path()).tree, expected);
}

#[test]
fn a_file_that_cannot_be_moved_is_found_before_anything_changes() {
    use std::os::windows::fs::OpenOptionsExt;
    let case = small_case();
    let dir = case.folder();
    // Others may read it, but not move it.
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(dir.path().join("c.txt")).unwrap();
    let started = Arc::new(AtomicBool::new(false));
    let seen = started.clone();
    let ctx = at(Phase::Installing, move || seen.store(true, Ordering::SeqCst));
    let error = crate::apply(case.request(dir.path(), None), &ctx).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::FileInUse, "{error}");
    assert!(error.to_string().contains("c.txt"), "{error}");
    assert!(!started.load(Ordering::SeqCst), "the update began to move files");
    drop(held);
    case.assert_old(dir.path(), "refused");
}

/// Remembers what it was asked to get ready.
struct Announced<'a> {
    blobs: &'a MemoryBlobs,
    asked: Mutex<Vec<BlobRef>>,
}

impl BlobSource for Announced<'_> {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.blobs.contains(blob)
    }
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        assert!(self.asked.lock().unwrap().contains(blob), "{blob:?} was not announced");
        self.blobs.read(blob)
    }
    fn prepare(&self, blobs: &[BlobRef], _: &OpContext) -> Result<()> {
        self.asked.lock().unwrap().extend_from_slice(blobs);
        Ok(())
    }
}

/// Dies once every file is rebuilt and none is installed.
pub(super) fn staged(case: &Case) -> tempfile::TempDir {
    let (env, fault) = faulty(None, None);
    let count = case.folder();
    let steps = Arc::new(Mutex::new(0));
    let (seen, counter) = (steps.clone(), fault.clone());
    let ctx = at(Phase::Installing, move || *seen.lock().unwrap() = counter.steps());
    apply_in(case.request(count.path(), None), &env, &ctx).unwrap();
    unlock(count.path());
    // Before the first rename come its own step and the two of the mark.
    let last = *steps.lock().unwrap() - 3;
    let dir = case.folder();
    let (env, _) = faulty(None, Some(last));
    apply_in(case.request(dir.path(), None), &env, &OpContext::detached()).unwrap_err();
    assert_eq!(interrupted(dir.path()).unwrap().unwrap().stage, InterruptedStage::Preparing);
    dir
}

fn staged_files(root: &Path) -> Vec<PathBuf> {
    let tx = fs::read_dir(root.join(".udm/tx")).unwrap().next().unwrap().unwrap().path();
    numbered_files(&tx.join("new"))
}

/// What the shards of a work folder hold.
fn numbered_files(folder: &Path) -> Vec<PathBuf> {
    let list = |folder: PathBuf| fs::read_dir(folder).unwrap().map(|item| item.unwrap().path());
    let mut files: Vec<_> = list(folder.to_owned()).flat_map(list).collect();
    files.sort();
    files
}

#[test]
fn resuming_asks_only_for_data_that_is_still_missing() {
    let case = rich_case();
    let dir = staged(&case);
    let files = staged_files(dir.path());
    let rebuilt = case.plan.files.iter().filter(|f| !matches!(f, udm_core::FilePlan::CopyOf { .. })).count();
    assert!(files.len() >= rebuilt - 1, "{files:?}");
    let source = Announced { blobs: &case.blobs, asked: Mutex::default() };
    // Nothing left to rebuild needs next to no space either.
    let env = Env { free_space: |_| Ok(34 << 20), ..Env::real() };
    resume_in(dir.path(), &source, None, &env, &OpContext::detached()).unwrap();
    let asked = source.asked.into_inner().unwrap();
    assert!(asked.len() < case.plan.needed_blobs().len() / 2, "{} blobs were asked for again", asked.len());
    case.assert_new(dir.path(), "resumed");
    unlock(dir.path());
}

/// What a power failure or a failing disk can do to files that were never
/// flushed.
#[test]
fn damaged_staged_files_are_rebuilt() {
    let case = rich_case();
    let damages: [fn(&Path); 4] = [
        |path| {
            let len = fs::metadata(path).unwrap().len() as usize;
            fs::write(path, vec![0; len]).unwrap();
        },
        |path| fs::OpenOptions::new().write(true).open(path).unwrap().set_len(1).unwrap(),
        |path| fs::remove_file(path).unwrap(),
        |path| {
            fs::remove_file(path).unwrap();
            fs::write(path, "something else entirely").unwrap();
        },
    ];
    for damage in damages {
        let dir = staged(&case);
        for path in staged_files(dir.path()) {
            udm_platform::set_read_only(&path, false).unwrap();
            damage(&path);
        }
        resume(dir.path(), &case.blobs, None, &OpContext::detached()).unwrap();
        case.assert_new(dir.path(), "rebuilt");
        unlock(dir.path());
    }
}

#[test]
fn nothing_is_written_through_a_link_planted_in_the_work_folder() {
    let case = small_case();
    let dir = staged(&case);
    let outside = tempfile::tempdir().unwrap();
    let treasure = outside.path().join("treasure.txt");
    fs::write(&treasure, "treasure").unwrap();
    for path in staged_files(dir.path()) {
        fs::remove_file(&path).unwrap();
        // Hard links need no privilege, unlike symbolic ones.
        fs::hard_link(&treasure, &path).unwrap();
    }
    resume(dir.path(), &case.blobs, None, &OpContext::detached()).unwrap();
    case.assert_new(dir.path(), "resumed");
    assert_eq!(fs::read_to_string(&treasure).unwrap(), "treasure");
}

#[test]
fn an_original_edited_after_a_crash_is_not_replaced() {
    let case = rich_case();
    let dir = staged(&case);
    fs::write(dir.path().join("remove.txt"), "I still need this").unwrap();
    let error = resume(dir.path(), &case.blobs, None, &OpContext::detached()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SourceChanged, "{error}");
    // The user can choose to undo; the edit stays.
    assert!(interrupted(dir.path()).unwrap().is_some());
    restore(dir.path(), &OpContext::detached()).unwrap();
    let mut expected = case.old.with(&case.untracked);
    expected.tree = expected.tree.file("remove.txt", "I still need this");
    assert_eq!(Version::read(dir.path()), expected);
    unlock(dir.path());
}

/// Files that a crash left in the stash are read again: this process has not
/// seen them.
#[test]
fn an_edit_that_slipped_into_the_stash_before_a_crash_comes_back() {
    let case = Case::new(
        Version::of(Tree::new().file("a.bin", random_bytes(1, 9_000)).file("b.txt", "old")),
        Version::of(Tree::new().file("a.bin", random_bytes(2, 9_000))),
        Tree::new(),
    );
    let mut reached = false;
    for step in 0.. {
        let dir = case.folder();
        let (env, _) = faulty(None, Some(step));
        if apply_in(case.request(dir.path(), None), &env, &OpContext::detached()).is_ok() {
            break;
        }
        let tx = dir.path().join(".udm/tx");
        let Some(tx) = fs::read_dir(tx).ok().and_then(|mut d| d.next()) else { continue };
        let stash = tx.unwrap().path().join("old");
        let moving = interrupted(dir.path()).unwrap().is_some_and(|i| i.stage == InterruptedStage::Installing);
        if !moving || dir.path().join("a.bin").exists() || numbered_files(&stash).len() != 2 {
            continue;
        }
        if numbered_files(&stash.with_file_name("new")).is_empty() {
            // Everything is installed already.
            continue;
        }
        for path in numbered_files(&stash) {
            if fs::read(&path).unwrap() == b"old" {
                fs::write(&path, "new edit").unwrap();
            }
        }
        let result = resume(dir.path(), &case.blobs, None, &OpContext::detached());
        // The later state says that the stash has been checked.
        if let Err(error) = result {
            assert_eq!(error.kind(), ErrorKind::SourceChanged, "{error}");
            reached = true;
            let expected = case.old.tree.clone().file("b.txt", "new edit");
            assert_eq!(Version::read(dir.path()).tree, expected);
            assert!(interrupted(dir.path()).unwrap().is_none());
        }
    }
    assert!(reached, "no crash fell between moving the originals and checking them");
}

#[test]
fn data_from_a_patch_is_announced_before_it_is_read() {
    let case = rich_case();
    let dir = case.folder();
    let source = Announced { blobs: &case.blobs, asked: Mutex::default() };
    crate::apply(Apply { blobs: &source, ..case.request(dir.path(), None) }, &OpContext::detached()).unwrap();
    case.assert_new(dir.path(), "applied");
    unlock(dir.path());
}

#[test]
fn tidying_up_takes_nothing_from_somebody_who_holds_the_folder() {
    let temp = tempfile::tempdir().unwrap();
    let held = WorkDir::lock(temp.path()).unwrap();
    assert_eq!(tidy(temp.path()).unwrap_err().kind(), ErrorKind::Busy);
    assert!(temp.path().join(".udm/tx").is_dir() && temp.path().join(".udm/lock").is_file());
    drop(held);
    tidy(temp.path()).unwrap();
    assert!(!temp.path().join(".udm").exists());
}

#[test]
fn whoever_starts_while_another_tidies_up_gets_a_work_folder_or_is_told_it_is_busy() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                // Refused while the other one holds it.
                let _ = tidy(root);
            }
        });
        // Ends the other thread also when an assertion fails.
        let _stopping = Stopping(&stop);
        for _ in 0..300 {
            match WorkDir::lock(root) {
                Ok(_held) => assert!(root.join(".udm/tx").is_dir(), "it is there for as long as it is held"),
                // What Windows says of a file or folder that is just going.
                Err(error) => assert!(matches!(error.kind(), ErrorKind::Busy | ErrorKind::PermissionDenied), "{error}"),
            }
        }
    });
}

struct Stopping<'a>(&'a AtomicBool);

impl Drop for Stopping<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}
