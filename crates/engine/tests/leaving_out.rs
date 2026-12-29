//! Leaving out what a program writes for itself, and taking that back, in
//! folders of which more is kept than their present files.

mod updates_support;

use std::fs;
use std::path::PathBuf;

use udm_api::{
    Availability, Backend, CopyState, ItemStatus, JobOutcome, JobState, PackageSource, UpdateSource, VersionEdit,
    VersionInfo,
};
use udm_core::testkit::Tree;
use udm_core::{BuildId, CollectionId, ErrorKind, Phase};
use udm_engine::testing::{TestEngine, assert_folder, wait_for};
use updates_support::*;

const SAVES: &str = "saves/**";

fn game(number: u64) -> Tree {
    version(number).file("saves/slot1", format!("of version {number}")).file("saves/readme", "how to save")
}

fn leave_out(t: &TestEngine, id: CollectionId, patterns: &[&str]) {
    let patterns = patterns.iter().map(|pattern| (*pattern).to_owned()).collect();
    assert!(matches!(t.done(t.engine.leave_out(id, patterns).unwrap()), JobOutcome::Done));
}

/// The game saves, which is noticed.
fn play(t: &TestEngine, id: CollectionId) {
    fs::write(t.path("App").join("saves/slot1"), "played").unwrap();
    t.done(t.engine.check_files(id).unwrap());
}

fn now(t: &TestEngine, id: CollectionId) -> VersionInfo {
    t.engine.versions(id).unwrap().into_iter().find(|version| version.is_current).unwrap()
}

fn builds(t: &TestEngine, id: CollectionId) -> Vec<BuildId> {
    let mut builds: Vec<BuildId> = t.engine.versions(id).unwrap().iter().map(|version| version.build).collect();
    builds.sort();
    builds
}

fn sorted<const N: usize>(mut builds: [BuildId; N]) -> [BuildId; N] {
    builds.sort();
    builds
}

/// Also while the folder itself differs from it.
#[track_caller]
fn wait_copied(t: &TestEngine, id: CollectionId, wanted: BuildId) {
    wait_for("the copy to be complete", || match t.engine.item(id).unwrap().copy {
        CopyState::Complete(version) | CopyState::Behind { complete: Some(version), .. } if version.build == wanted => {
            Some(())
        }
        _ => None,
    });
}

/// An update from a patch, which installs a second version of the game.
fn updated(t: &TestEngine) -> (CollectionId, PathBuf) {
    let id = item(t, &game(0));
    install(t, &preview(t, from_patch(t, "up", &game(0), &game(1))));
    (id, t.path("App"))
}

#[test]
fn the_version_keeps_its_name_dates_and_pin() {
    let t = TestEngine::new();
    let (id, folder) = updated(&t);
    t.engine.edit_version(id, build(&game(1)), VersionEdit { name: Some("Two".into()), ..Default::default() }).unwrap();
    t.engine.set_version_pinned(id, build(&game(1)), true).unwrap();
    // Dates are whole seconds.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    play(&t, id);
    let before = now(&t, id);
    assert!(before.dates.installed.is_some());

    leave_out(&t, id, &[SAVES]);
    let after = now(&t, id);
    assert_ne!(after.build, before.build);
    assert_eq!((after.title.as_deref(), after.pinned), (Some("Two"), true));
    assert_eq!((after.dates.installed, after.dates.first_seen), (before.dates.installed, before.dates.first_seen));
    assert_eq!(t.item(id).status, ItemStatus::Ready);
    assert_eq!(builds(&t, id), sorted([build(&game(0)), after.build]), "no version was added");

    // A second time by mistake does not stand in the way of taking it back.
    leave_out(&t, id, &[SAVES]);
    leave_out(&t, id, &[]);
    let back = now(&t, id);
    assert_eq!((back.build, back.title), (before.build, before.title));
    // As long as the file differs, the pin promises nothing.
    assert_eq!((before.pinned, back.pinned), (false, false));
    game(1).write_to(&folder);
    t.done(t.engine.check_files(id).unwrap());
    assert!(now(&t, id).pinned);
    assert_eq!(builds(&t, id), sorted([build(&game(0)), build(&game(1))]));
}

/// The rules were as they are to become once, and what was recorded then is
/// still one of the versions.
#[test]
fn a_version_that_was_there_before_is_one_again_after_taking_it_back() {
    let t = TestEngine::new();
    let id = item(&t, &game(0));
    // Dates are whole seconds.
    let wait = || std::thread::sleep(std::time::Duration::from_millis(1100));
    let named = |name: &str| VersionEdit { name: Some(name.into()), ..Default::default() };
    wait();
    t.done(t.engine.set_exclusions(id, vec![SAVES.into()]).unwrap());
    let shorter = now(&t, id).build;
    t.engine.edit_version(id, shorter, named("Short")).unwrap();
    t.done(t.engine.set_exclusions(id, Vec::new()).unwrap());
    let long = now(&t, id).build;
    t.engine.edit_version(id, long, named("Long")).unwrap();
    t.engine.set_version_pinned(id, long, true).unwrap();
    let listed = || {
        let mut versions = t.engine.versions(id).unwrap();
        versions.sort_by_key(|version| version.build);
        versions
            .into_iter()
            .map(|version| (version.build, version.title, version.pinned, version.dates.first_seen))
            .collect::<Vec<_>>()
    };
    let before = listed();
    assert_eq!(before.len(), 2);
    assert_ne!(before[0].3, before[1].3);

    leave_out(&t, id, &[SAVES]);
    let after = now(&t, id);
    assert_eq!((after.build, after.title.as_deref(), after.pinned), (shorter, Some("Short"), true));
    assert_eq!(builds(&t, id), [shorter]);

    leave_out(&t, id, &[]);
    assert_eq!(now(&t, id).build, long);
    assert_eq!(listed(), before);
}

/// The version from before relies on files of the folder that nobody looks at
/// any more.
#[test]
fn older_versions_keep_the_files_that_are_left_out() {
    let t = TestEngine::new();
    let (id, folder) = updated(&t);
    fs::write(folder.join("saves/slot2"), "new").unwrap();
    leave_out(&t, id, &[SAVES]);
    fs::remove_dir_all(folder.join("saves")).unwrap();
    install(&t, &preview(&t, kept_version(id, &game(0))));
    assert_folder(&folder, &game(0));
}

#[test]
fn a_safety_copy_goes_along_and_costs_no_other_version() {
    let t = TestEngine::new();
    let (id, folder) = updated(&t);
    // Only the copy keeps the version from before.
    t.engine.set_retention(id, udm_api::RetentionPolicy::LatestOnly).unwrap();
    t.engine.set_keep_copy(id, true).unwrap();
    wait_copied(&t, id, build(&game(1)));
    let offline = |wanted: BuildId| {
        let versions = t.engine.versions(id).unwrap();
        versions.iter().any(|version| version.build == wanted && version.availability == Availability::Offline)
    };
    assert!(offline(build(&game(0))));
    play(&t, id);

    leave_out(&t, id, &[SAVES]);
    let shorter = now(&t, id).build;
    wait_copied(&t, id, shorter);
    assert!(offline(build(&game(0))), "the version from before is no older than it was");
    assert_eq!(builds(&t, id), sorted([build(&game(0)), shorter]));
    assert_eq!(t.engine.storage_overview().unwrap().items[0].kept_versions, 1);
    let shown = t.engine.preview_cleanup(Some(id)).unwrap();
    assert!(shown.removed_versions.is_empty(), "{:?}", shown.removed_versions);

    // The file that the game wrote over is in the copy, and comes back with it.
    leave_out(&t, id, &[]);
    wait_copied(&t, id, build(&game(1)));
    install_with(&t, &preview(&t, UpdateSource::Restore { item: id }), false, udm_api::ConflictChoice::Overwrite);
    assert_folder(&folder, &game(1));
    assert_eq!(builds(&t, id), sorted([build(&game(0)), build(&game(1))]));
}

/// What was only stored for taking it back goes when that is over.
#[test]
fn after_the_next_version_nothing_stays_of_the_earlier_list() {
    let t = TestEngine::new();
    let (id, folder) = updated(&t);
    t.engine.set_keep_copy(id, true).unwrap();
    wait_copied(&t, id, build(&game(1)));
    play(&t, id);
    leave_out(&t, id, &[SAVES]);
    let shorter = now(&t, id).build;
    wait_copied(&t, id, shorter);
    fs::write(folder.join("app.exe"), "another").unwrap();
    t.done(t.engine.scan(id).unwrap());
    let next = now(&t, id).build;
    wait_copied(&t, id, next);
    t.engine.preview_cleanup(Some(id)).unwrap();
    t.done(t.engine.clean_up(Some(id)).unwrap());
    let refused = t.engine.preview_update(UpdateSource::Version { item: id, build: build(&game(1)) }).unwrap();
    match t.finish(refused) {
        JobState::Completed(JobOutcome::Preview(shown)) => assert!(shown.unavailable_bytes > 0),
        JobState::Failed(_) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(builds(&t, id), sorted([build(&game(0)), shorter, next]));
}

#[test]
fn a_failure_while_reading_changes_nothing() {
    let mut t = TestEngine::new();
    let (id, folder) = updated(&t);
    t.crash_in(Phase::Scanning);
    let job = t.engine.leave_out(id, vec![SAVES.into()]).unwrap();
    assert!(matches!(t.finish(job), JobState::Failed(_)));
    t.reopen();
    assert!(t.engine.file_scope(id).unwrap().patterns.is_empty());
    assert_eq!(now(&t, id).build, build(&game(1)));

    fs::rename(&folder, t.path("Elsewhere")).unwrap();
    let job = t.engine.leave_out(id, vec![SAVES.into()]).unwrap();
    assert_eq!(failure(t.finish(job)), ErrorKind::NotFound);
    assert!(t.engine.file_scope(id).unwrap().patterns.is_empty());
}

#[test]
fn add_ons_that_are_on_can_still_be_switched_off() {
    let t = TestEngine::new();
    let id = item(&t, &game(0));
    let files = Tree::new().file("app.exe", "patched").file("saves/slot9", "from the add-on");
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("extra", &files)));
    let with = t.engine.create_profile(id, "With", &[package]).unwrap();
    switch(&t, id, Some(with));
    play(&t, id);
    let played = Tree::read_from(&t.path("App"));

    leave_out(&t, id, &[SAVES]);
    assert_eq!(t.item(id).status, ItemStatus::Ready);
    switch(&t, id, None);
    switch(&t, id, Some(with));
    assert_folder(&t.path("App"), &played);

    leave_out(&t, id, &[]);
    switch(&t, id, None);
    assert_folder(&t.path("App"), &game(0).file("saves/slot1", "played"));
}

/// What add-ons made of the earlier version is not kept over a restart.
#[test]
fn with_add_ons_on_it_can_be_taken_back_after_a_restart() {
    let mut t = TestEngine::new();
    let id = item(&t, &game(0));
    let files = Tree::new().file("app.exe", "patched").file("saves/slot9", "from the add-on");
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("extra", &files)));
    let with = t.engine.create_profile(id, "With", &[package]).unwrap();
    switch(&t, id, Some(with));
    play(&t, id);
    let played = Tree::read_from(&t.path("App"));
    let before = now(&t, id).build;
    leave_out(&t, id, &[SAVES]);
    t.reopen();

    leave_out(&t, id, &[]);
    assert!(t.engine.file_scope(id).unwrap().patterns.is_empty());
    assert_eq!(builds(&t, id), [before]);
    assert_folder(&t.path("App"), &played);
    switch(&t, id, None);
    assert_folder(&t.path("App"), &game(0).file("saves/slot1", "played"));
    switch(&t, id, Some(with));
    assert_folder(&t.path("App"), &played);
}
