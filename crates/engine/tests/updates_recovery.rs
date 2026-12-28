//! Updates that are stopped in the middle: by a crash at any phase, by
//! cancelling, and by a crash between the last file and the database.

mod updates_support;

use std::fs;

use udm_api::{
    Backend, ConflictChoice, InterruptedUpdate, ItemStatus, JobState, PackageSource, RecoveryAction, UpdateSource,
};
use udm_core::testkit::Tree;
use udm_core::{CollectionId, ErrorKind, Phase};
use udm_engine::testing::{TestEngine, assert_folder, wait_for};
use updates_support::*;

/// Starts to install something previewed and crashes in this phase. The engine
/// goes on, as after a crash of the job alone.
fn crash(t: &TestEngine, source: UpdateSource, phase: Phase) {
    let shown = preview(t, source);
    t.crash_in(phase);
    let job = t.engine.install(request(&shown, true, ConflictChoice::Stop)).unwrap();
    assert!(matches!(t.finish(job), JobState::Failed(_)), "the crash did not happen in {phase:?}");
}

/// What a crash of the app while version 1 was updated to version 2 leaves.
fn crashed(phase: Phase) -> (TestEngine, CollectionId) {
    let mut t = TestEngine::new();
    let id = item(&t, &version(1));
    crash(&t, from_patch(&t, "up", &version(1), &version(2)), phase);
    t.reopen();
    (t, id)
}

fn only_interrupted(t: &TestEngine) -> InterruptedUpdate {
    let mut waiting = t.engine.interrupted_updates().unwrap();
    assert_eq!(waiting.len(), 1);
    waiting.remove(0)
}

/// Until nothing is being done with the item any more.
#[track_caller]
fn wait_idle(t: &TestEngine, id: CollectionId) {
    wait_for("the item to be idle", || t.item(id).active_job.is_none().then_some(()));
}

#[track_caller]
fn go_to(t: &TestEngine, id: CollectionId, number: u64) {
    install(t, &preview(t, kept_version(id, &version(number))));
    assert_folder(&t.path("App"), &version(number));
    assert_eq!(current(t, id), build(&version(number)));
}

/// Wherever it stops, the folder and what the app says about it agree in the
/// end, and nothing that was kept is lost.
#[test]
fn an_interrupted_update_is_finished_or_undone_as_the_user_says() {
    let phases = [Phase::Rebuilding, Phase::KeepingHistory, Phase::Installing, Phase::Verifying, Phase::CleaningUp];
    let mut asked = 0;
    for phase in phases {
        for action in [RecoveryAction::Continue, RecoveryAction::Restore] {
            let mut t = TestEngine::new();
            let id = item(&t, &version(0));
            install(&t, &preview(&t, from_patch(&t, "first", &version(0), &version(1))));
            crash(&t, from_patch(&t, "up", &version(1), &version(2)), phase);
            t.reopen();
            wait_idle(&t, id);
            if t.item(id).status == ItemStatus::NeedsRecovery {
                asked += 1;
                let waiting = only_interrupted(&t);
                assert_eq!(waiting.item, Some(id));
                assert!(waiting.can_continue && waiting.can_restore);
                let refused = t.engine.preview_update(kept_version(id, &version(0))).unwrap();
                assert_eq!(failure(t.finish(refused)), ErrorKind::RecoveryRequired);
                t.done(t.engine.resolve_interrupted(waiting.id, action).unwrap());
                let expected = if action == RecoveryAction::Continue { 2 } else { 1 };
                assert_folder(&t.path("App"), &version(expected));
            }
            assert!(t.engine.interrupted_updates().unwrap().is_empty());
            t.wait_status(id, &ItemStatus::Ready);
            let now = current(&t, id);
            let number = if now == build(&version(2)) { 2 } else { 1 };
            assert_eq!(now, build(&version(number)), "{phase:?} {action:?}");
            assert_folder(&t.path("App"), &version(number));
            go_to(&t, id, 0);
            go_to(&t, id, 1);
            if number == 2 {
                go_to(&t, id, 2);
            }
        }
    }
    assert!(asked >= 6, "only {asked} crashes left a question");
}

#[test]
fn an_update_that_finished_is_written_down_at_start_even_if_a_file_was_changed_since() {
    let mut t = TestEngine::new();
    let id = item(&t, &version(1));
    crash(&t, from_patch(&t, "up", &version(1), &version(2)), Phase::CleaningUp);
    assert_eq!(current(&t, id), build(&version(1)), "the crash came before it was recorded");
    fs::write(t.path("App").join("app.exe"), "mine").unwrap();
    t.reopen();
    wait_for("the update to be recorded", || (current(&t, id) == build(&version(2))).then_some(()));
    t.wait_status(id, &ItemStatus::ChangedLocally);
    let back = preview(&t, kept_version(id, &version(1)));
    assert_eq!((back.unavailable_bytes, back.conflicts.len()), (0, 1), "version 1 was kept");
    install_with(&t, &back, true, ConflictChoice::Overwrite);
    assert_folder(&t.path("App"), &version(1));
}

/// The app itself goes on: nothing may be built on a state that is not true.
/// The scan that looks whether the update finished must see files that only the
/// new version has and the rules leave out.
#[test]
fn an_update_that_brings_left_out_files_is_written_down_after_a_crash() {
    let mut t = TestEngine::new();
    let (one, two) = (version(1), version(1).file("only.log", "the only file that differs"));
    let id = item(&t, &one);
    install(&t, &preview(&t, from_patch(&t, "up", &one, &two)));
    install(&t, &preview(&t, kept_version(id, &one)));
    t.done(t.engine.set_exclusions(id, vec!["*.log".into()]).unwrap());

    crash(&t, kept_version(id, &two), Phase::CleaningUp);
    t.reopen();
    wait_idle(&t, id);
    preview(&t, UpdateSource::Restore { item: id });
    assert_folder(&t.path("App"), &two);
    assert_eq!(current(&t, id), build(&two));
    t.wait_status(id, &ItemStatus::Ready);
}

#[test]
fn an_update_that_was_not_written_down_is_settled_before_the_next_one() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    crash(&t, from_patch(&t, "up", &version(1), &version(2)), Phase::CleaningUp);
    let next = preview(&t, from_patch(&t, "on", &version(2), &version(3)));
    assert_eq!(next.from.as_ref().unwrap().build, build(&version(2)));
    assert!(next.conflicts.is_empty());
    install(&t, &next);
    assert_folder(&t.path("App"), &version(3));
    for number in [1, 2, 3] {
        go_to(&t, id, number);
    }
}

#[test]
fn an_update_with_add_ons_survives_a_crash_and_keeps_the_originals() {
    let extra = |tree: Tree| tree.file("app.exe", "modded").file("mods/a.dat", "a");
    // Both versions have the same program, so the add-on fits both.
    let program = version(1).0["app.exe"].clone();
    let two = version(2).file("app.exe", program);
    for action in [RecoveryAction::Continue, RecoveryAction::Restore] {
        let mut t = TestEngine::new();
        let id = item(&t, &version(1));
        let folder = t.folder("overlay", &extra(Tree::new()));
        let package = import(&t, id, "Extra", PackageSource::Folder(folder));
        let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
        switch(&t, id, Some(with));
        crash(&t, from_patch(&t, "up", &version(1), &two), Phase::Installing);
        for refused in [t.engine.delete_profile(with), t.engine.delete_package(package)] {
            assert!(matches!(refused.unwrap_err().kind(), ErrorKind::Busy | ErrorKind::RecoveryRequired));
        }
        t.reopen();
        t.done(t.engine.resolve_interrupted(only_interrupted(&t).id, action).unwrap());
        let now = if action == RecoveryAction::Continue { two.clone() } else { version(1) };
        assert_folder(&t.path("App"), &extra(now.clone()));
        t.wait_status(id, &ItemStatus::Ready);
        assert_eq!(current(&t, id), build(&now));
        assert!(t.engine.profiles(id).unwrap().iter().any(|p| p.id == with && p.is_active && !p.needs_apply));
        switch(&t, id, None);
        assert_folder(&t.path("App"), &now);
    }
}

/// Undoing needs nothing but what the update itself set aside.
#[test]
fn without_the_patch_file_an_update_can_only_be_undone_while_files_are_missing() {
    let (t, id) = crashed(Phase::Rebuilding);
    fs::remove_file(t.path("up.udmpatch")).unwrap();
    t.wait_status(id, &ItemStatus::NeedsRecovery);
    let waiting = only_interrupted(&t);
    assert!(!waiting.can_continue && waiting.can_restore);
    let tried = t.engine.resolve_interrupted(waiting.id, RecoveryAction::Continue).unwrap();
    assert_eq!(failure(t.finish(tried)), ErrorKind::MissingData);
    t.wait_status(id, &ItemStatus::NeedsRecovery);
    t.done(t.engine.resolve_interrupted(only_interrupted(&t).id, RecoveryAction::Restore).unwrap());
    assert_folder(&t.path("App"), &version(1));

    // Once files are being replaced, all of them are there.
    let (t, id) = crashed(Phase::Installing);
    fs::remove_file(t.path("up.udmpatch")).unwrap();
    t.wait_status(id, &ItemStatus::NeedsRecovery);
    let waiting = only_interrupted(&t);
    assert!(waiting.can_continue);
    t.done(t.engine.resolve_interrupted(waiting.id, RecoveryAction::Continue).unwrap());
    assert_folder(&t.path("App"), &version(2));
    assert_eq!(current(&t, id), build(&version(2)));
}

#[test]
fn an_interrupted_update_outside_the_library_can_be_finished_and_undone() {
    for action in [RecoveryAction::Continue, RecoveryAction::Restore] {
        let mut t = TestEngine::new();
        let (one, two) = (version(1), version(2));
        let file = patch(&t, "up", &one, &two);
        let folder = t.folder("Elsewhere", &one);
        crash(&t, UpdateSource::Patch { file, folder: folder.clone() }, Phase::Installing);
        t.reopen();
        let waiting = only_interrupted(&t);
        assert_eq!((waiting.item, waiting.path.clone()), (None, folder.clone()));
        t.done(t.engine.resolve_interrupted(waiting.id, action).unwrap());
        assert_folder(&folder, if action == RecoveryAction::Continue { &two } else { &one });
        assert!(t.engine.interrupted_updates().unwrap().is_empty());
    }
}

/// Cancelling at every moment, until each end was seen: nothing has happened, or
/// all of it.
#[test]
fn a_cancelled_installation_changes_nothing() {
    let t = TestEngine::new();
    // Large enough to be caught in the middle.
    let big = |seed| {
        (0..12).fold(version(seed), |tree, part| {
            tree.file(&format!("big/{part}.bin"), udm_core::testkit::random_bytes(seed * 100 + part, 700_000))
        })
    };
    let trees = [big(1), big(2)];
    let id = item(&t, &trees[0]);
    let file = patch(&t, "up", &trees[0], &trees[1]);
    let mut cancelled = 0;
    for wait in 0..40 {
        let shown = preview(&t, UpdateSource::Patch { file: file.clone(), folder: t.path("App") });
        let job = t.engine.install(request(&shown, true, ConflictChoice::Stop)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(wait * 4));
        // Refused when it has already ended.
        let _ = t.engine.cancel_job(job);
        let state = t.finish(job);
        assert!(t.engine.interrupted_updates().unwrap().is_empty());
        match state {
            JobState::Cancelled => {
                cancelled += 1;
                assert_folder(&t.path("App"), &trees[0]);
                assert_eq!(current(&t, id), build(&trees[0]));
            }
            JobState::Completed(_) => {
                assert_folder(&t.path("App"), &trees[1]);
                install(&t, &preview(&t, kept_version(id, &trees[0])));
                break;
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(cancelled > 0, "every installation was faster than cancelling it");
    assert_folder(&t.path("App"), &trees[0]);
    t.wait_status(id, &ItemStatus::Ready);
}
