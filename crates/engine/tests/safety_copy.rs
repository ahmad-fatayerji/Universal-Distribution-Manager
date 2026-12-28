//! The safety copy: going back after another program changed the folder, which
//! this app did not see coming.

mod updates_support;

use std::fs;
use std::path::{Path, PathBuf};

use udm_api::{
    Availability, Backend, ConflictChoice, CopyBehind, CopyState, ImportPackage, JobKind, PackageSource,
    RetentionPolicy, UpdateSource, VersionInfo,
};
use udm_core::testkit::{Tree, random_bytes};
use udm_core::{BuildId, CollectionId, ErrorKind, Phase};
use udm_engine::testing::{TestEngine, assert_folder, wait_for};
use updates_support::*;

fn copy_state(t: &TestEngine, id: CollectionId) -> CopyState {
    t.engine.item(id).unwrap().copy
}

#[track_caller]
fn wait_complete(t: &TestEngine, id: CollectionId, tree: &Tree) {
    wait_for("the copy to be complete", || match copy_state(t, id) {
        CopyState::Complete(version) if version.build == build(tree) => Some(()),
        _ => None,
    });
}

#[track_caller]
fn wait_behind(t: &TestEngine, id: CollectionId, wanted: impl Fn(&CopyBehind) -> bool) -> Option<BuildId> {
    wait_for("the copy to fall behind", || match copy_state(t, id) {
        CopyState::Behind { complete, why } if wanted(&why) => Some(complete.map(|version| version.build)),
        _ => None,
    })
}

fn info(t: &TestEngine, id: CollectionId, tree: &Tree) -> Option<VersionInfo> {
    t.engine.versions(id).unwrap().into_iter().find(|version| version.build == build(tree))
}

#[track_caller]
fn is_offline(t: &TestEngine, id: CollectionId, tree: &Tree) -> bool {
    info(t, id, tree).is_some_and(|version| version.availability == Availability::Offline)
}

/// What a launcher or an installer does: the folder holds `new` afterwards.
fn replace(folder: &Path, new: &Tree) {
    fs::remove_dir_all(folder).unwrap();
    fs::create_dir_all(folder).unwrap();
    new.write_to(folder);
}

fn record(t: &TestEngine, id: CollectionId) {
    t.done(t.engine.scan(id).unwrap());
}

#[track_caller]
fn go_back(t: &TestEngine, source: UpdateSource, folder: &Path, to: &Tree) {
    let shown = preview(t, source);
    assert_eq!((shown.unavailable_bytes, shown.download_bytes), (0, 0));
    install_with(t, &shown, true, ConflictChoice::Overwrite);
    assert_folder(folder, to);
}

/// An item whose copy is complete.
fn copied(t: &TestEngine) -> (CollectionId, PathBuf) {
    let folder = t.folder("App", &version(0));
    let id = t.add(&folder);
    t.engine.set_keep_copy(id, true).unwrap();
    wait_complete(t, id, &version(0));
    (id, folder)
}

#[test]
fn nothing_is_copied_unless_asked_for() {
    let t = TestEngine::new();
    let folder = t.folder("App", &version(0));
    let id = t.add(&folder);
    replace(&folder, &version(1));
    record(&t, id);
    assert_eq!(copy_state(&t, id), CopyState::Off);
    assert!(!is_offline(&t, id, &version(0)));
    assert_eq!(t.engine.storage_overview().unwrap().items[0].history_bytes, 0);
    assert!(t.engine.jobs().unwrap().iter().all(|job| job.kind != JobKind::KeepCopy));
}

#[test]
fn what_another_program_replaced_twice_can_be_gone_back_to() {
    let t = TestEngine::new();
    let (id, folder) = copied(&t);
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    for number in [1, 2] {
        replace(&folder, &version(number));
        record(&t, id);
        wait_complete(&t, id, &version(number));
    }
    for number in [0, 1, 2] {
        assert!(number == 2 || is_offline(&t, id, &version(number)), "version {number}");
    }
    for number in [0, 2, 1] {
        go_back(&t, kept_version(id, &version(number)), &folder, &version(number));
        wait_complete(&t, id, &version(number));
    }
}

#[test]
fn the_version_before_stays_whatever_the_setting_says_and_the_setting_limits_the_rest() {
    let t = TestEngine::new();
    let (id, folder) = copied(&t);
    for number in [1, 2] {
        replace(&folder, &version(number));
        record(&t, id);
        wait_complete(&t, id, &version(number));
        // Dates are whole seconds.
        std::thread::sleep(std::time::Duration::from_millis(1100));
    }
    assert!(is_offline(&t, id, &version(1)));
    assert!(!is_offline(&t, id, &version(0)));
    go_back(&t, kept_version(id, &version(1)), &folder, &version(1));
}

#[test]
fn a_change_that_nobody_recorded_is_undone_from_the_copy() {
    let t = TestEngine::new();
    let (id, folder) = copied(&t);
    replace(&folder, &version(1));
    t.done(t.engine.check_files(id).unwrap());
    let complete = wait_behind(&t, id, |why| *why == CopyBehind::FolderChanged);
    assert_eq!(complete, Some(build(&version(0))));
    let shown = preview(&t, UpdateSource::Restore { item: id });
    assert_eq!((shown.unavailable_bytes, shown.download_bytes), (0, 0));
    install_with(&t, &shown, true, ConflictChoice::Overwrite);
    // What the other program added is left alone.
    for (path, bytes) in &version(0).0 {
        assert!(fs::read(folder.join(path)).unwrap() == *bytes, "{path}");
    }
    wait_complete(&t, id, &version(0));
}

/// A folder of a Steam library, and what Steam says it is doing with it.
fn steam_game(t: &TestEngine, tree: &Tree) -> PathBuf {
    let folder = t.folder("library/steamapps/common/Game", tree);
    steam_says(t, false);
    folder
}

fn steam_says(t: &TestEngine, updating: bool) {
    let flags = if updating { 1028 } else { 4 };
    let text = format!(
        "\"AppState\"\n{{\n\"appid\" \"7\"\n\"name\" \"Game\"\n\"installdir\" \"Game\"\n\"StateFlags\" \"{flags}\"\n}}\n"
    );
    fs::write(t.path("library/steamapps/appmanifest_7.acf"), text).unwrap();
}

#[test]
fn files_replaced_while_the_copy_is_made_are_not_promised_and_what_was_complete_stays() {
    let t = TestEngine::new();
    let folder = steam_game(&t, &version(0));
    let id = t.add(&folder);
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    t.engine.set_keep_copy(id, true).unwrap();
    wait_complete(&t, id, &version(0));

    steam_says(&t, true);
    replace(&folder, &version(1));
    record(&t, id);
    assert_eq!(wait_behind(&t, id, |why| *why == CopyBehind::LauncherUpdating), Some(build(&version(0))));
    assert!(is_offline(&t, id, &version(0)));
    replace(&folder, &version(2));
    steam_says(&t, false);
    assert_eq!(wait_behind(&t, id, |why| *why == CopyBehind::FolderChanged), Some(build(&version(0))));
    assert!(!is_offline(&t, id, &version(1)));

    record(&t, id);
    wait_complete(&t, id, &version(2));
    assert!(is_offline(&t, id, &version(0)));
    assert!(!is_offline(&t, id, &version(1)));
    go_back(&t, kept_version(id, &version(0)), &folder, &version(0));
}

#[test]
fn with_add_ons_the_original_files_are_copied() {
    let t = TestEngine::new();
    let folder = t.folder("App", &version(0));
    let id = t.add(&folder);
    let changed = version(0).file("app.exe", random_bytes(900, 12_000)).file("mod.bin", random_bytes(901, 9_000));
    let from = PackageSource::ModifiedCopy(t.folder("modded", &changed));
    let job = t.engine.import_package(ImportPackage { item: id, name: "Mod".into(), from, leave_out: Vec::new() });
    let udm_api::JobOutcome::PackageImported(package) = t.done(job.unwrap()) else { panic!() };
    let profile = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    switch(&t, id, Some(profile));
    assert_folder(&folder, &changed);

    t.engine.set_keep_copy(id, true).unwrap();
    wait_complete(&t, id, &version(0));
    replace(&folder, &version(1));
    record(&t, id);
    wait_complete(&t, id, &version(1));
    go_back(&t, kept_version(id, &version(0)), &folder, &changed);
    switch(&t, id, None);
    assert_folder(&folder, &version(0));
}

#[test]
fn a_copy_that_does_not_fit_is_refused_and_later_ones_leave_the_older_state() {
    let t = TestEngine::new();
    let folder = t.folder("App", &version(0));
    let id = t.add(&folder);
    let needs = t.engine.keep_copy_needs(id).unwrap();
    assert_eq!(needs.bytes, version(0).0.values().map(|bytes| bytes.len() as u64).sum::<u64>());
    t.limit_copy_space(Some(needs.bytes));
    let refused = t.engine.set_keep_copy(id, true).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::InsufficientSpace, "no room to spare is left");
    assert_eq!(copy_state(&t, id), CopyState::Off);

    t.limit_copy_space(None);
    t.engine.set_keep_copy(id, true).unwrap();
    wait_complete(&t, id, &version(0));
    t.limit_copy_space(Some(1_000));
    replace(&folder, &version(1));
    record(&t, id);
    let complete = wait_behind(&t, id, |why| matches!(why, CopyBehind::NotEnoughSpace { free: 1_000, .. }));
    assert_eq!(complete, Some(build(&version(0))));
    assert!(is_offline(&t, id, &version(0)));
    go_back(&t, kept_version(id, &version(0)), &folder, &version(0));
}

#[test]
fn a_copy_cut_short_is_finished_after_a_restart() {
    let mut t = TestEngine::new();
    let folder = t.folder("App", &version(0));
    let id = t.add(&folder);
    t.crash_in(Phase::KeepingHistory);
    t.engine.set_keep_copy(id, true).unwrap();
    wait_for("the job to die", || {
        let jobs = t.engine.jobs().unwrap();
        jobs.iter().any(|job| job.kind == JobKind::KeepCopy && !job.state.is_active()).then_some(())
    });
    t.reopen();
    wait_complete(&t, id, &version(0));
    replace(&folder, &version(1));
    record(&t, id);
    wait_complete(&t, id, &version(1));
    go_back(&t, kept_version(id, &version(0)), &folder, &version(0));
}

#[test]
fn turned_off_it_removes_nothing_until_space_is_freed() {
    let t = TestEngine::new();
    let (id, folder) = copied(&t);
    let copy_bytes = || t.engine.storage_overview().unwrap().items[0].copy_bytes;
    let held = copy_bytes();
    assert!(held > 0);
    assert!(t.engine.preview_cleanup(None).unwrap().removed_copies.is_empty());

    t.engine.set_keep_copy(id, false).unwrap();
    assert_eq!(copy_state(&t, id), CopyState::Off);
    assert_eq!(copy_bytes(), held);
    let shown = t.engine.preview_cleanup(Some(id)).unwrap();
    assert_eq!(shown.removed_copies, ["App"]);
    assert!(shown.removed_versions.is_empty() && shown.freed_bytes > 0);
    t.done(t.engine.clean_up(Some(id)).unwrap());
    assert_eq!(copy_bytes(), 0);
    replace(&folder, &version(1));
    record(&t, id);
    assert!(!is_offline(&t, id, &version(0)));
}

#[test]
fn a_pinned_version_that_another_program_replaced_does_not_look_kept() {
    let t = TestEngine::new();
    let folder = t.folder("App", &version(0));
    let id = t.add(&folder);
    t.engine.set_version_pinned(id, build(&version(0)), true).unwrap();
    assert!(info(&t, id, &version(0)).unwrap().pinned);
    replace(&folder, &version(1));
    record(&t, id);
    let lost = info(&t, id, &version(0)).unwrap();
    assert!(!lost.pinned && lost.availability != Availability::Offline);
}

#[test]
fn a_pin_on_the_installed_version_does_not_end_its_copy() {
    let t = TestEngine::new();
    let (id, folder) = copied(&t);
    t.engine.set_version_pinned(id, build(&version(0)), true).unwrap();
    t.engine.set_version_pinned(id, build(&version(0)), false).unwrap();
    replace(&folder, &version(1));
    record(&t, id);
    wait_complete(&t, id, &version(1));
    go_back(&t, kept_version(id, &version(0)), &folder, &version(0));
}

#[test]
fn a_copy_can_be_cancelled_and_goes_on_after_the_next_start() {
    let mut t = TestEngine::new();
    let folder = steam_game(&t, &version(0));
    let id = t.add(&folder);
    steam_says(&t, true);
    t.engine.set_keep_copy(id, true).unwrap();
    assert_eq!(wait_behind(&t, id, |why| *why == CopyBehind::LauncherUpdating), None);
    let job = t.engine.jobs().unwrap().into_iter().find(|job| job.kind == JobKind::KeepCopy).unwrap();
    assert!(t.item(id).active_job.is_none(), "the item stays usable");
    t.engine.cancel_job(job.id).unwrap();
    assert_eq!(wait_behind(&t, id, |why| *why == CopyBehind::NotMade), None);
    steam_says(&t, false);
    t.reopen();
    wait_complete(&t, id, &version(0));
}

#[test]
fn removing_an_item_while_its_copy_waits_leaves_nothing_of_it() {
    let t = TestEngine::new();
    let folder = steam_game(&t, &version(0));
    let id = t.add(&folder);
    steam_says(&t, true);
    t.engine.set_keep_copy(id, true).unwrap();
    t.engine.remove_item(id).unwrap();
    wait_for("the job to end", || t.engine.jobs().unwrap().iter().all(|job| !job.state.is_active()).then_some(()));
    assert!(t.engine.library().unwrap().is_empty());
}
