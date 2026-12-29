//! The safety copy: going back after another program changed the folder, which
//! this app did not see coming.

mod updates_support;

use std::fs;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use udm_api::{
    Availability, Backend, CleanupPreview, ConflictChoice, CopyBehind, CopyState, ImportPackage, JobKind,
    PackageSource, RetentionPolicy, UpdateSource, VersionInfo,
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
    let versions = t.compared(id);
    versions.iter().any(|version| version.build == build(tree) && version.availability == Availability::Offline)
}

/// What a launcher or an installer does: the folder holds `new` afterwards.
fn replace(folder: &Path, new: &Tree) {
    // A file that is being copied can be deleted, but its folder is not empty
    // until the reader has closed it.
    wait_for("the folder to be empty", || fs::remove_dir_all(folder).ok());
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

fn size(tree: &Tree) -> u64 {
    tree.0.values().map(|bytes| bytes.len() as u64).sum()
}

/// A file that no other program can open, such as one of a running game.
fn locked(folder: &Path, file: &str) -> fs::File {
    fs::OpenOptions::new().read(true).share_mode(0).open(folder.join(file)).unwrap()
}

fn copy_bytes(t: &TestEngine) -> u64 {
    t.engine.storage_overview().unwrap().items[0].copy_bytes
}

fn no_copy_job(t: &TestEngine) -> bool {
    t.engine.jobs().unwrap().iter().all(|job| job.kind != JobKind::KeepCopy || !job.state.is_active())
}

/// Frees up space of an item after looking at what that removes.
fn free_up(t: &TestEngine, id: CollectionId) -> CleanupPreview {
    let shown = t.engine.preview_cleanup(Some(id)).unwrap();
    t.done(t.engine.clean_up(Some(id)).unwrap());
    let left = t.engine.preview_cleanup(Some(id)).unwrap();
    assert_eq!((left.freed_bytes, left.removed_copies.len()), (0, 0), "nothing is left to clean up");
    shown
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
    // Other add-ons are not another version, so there is nothing to copy.
    switch(&t, id, None);
    switch(&t, id, Some(profile));
    assert!(matches!(settled(&t, id), CopyState::Complete(_)));
    assert_eq!(t.engine.jobs().unwrap().iter().filter(|job| job.kind == JobKind::KeepCopy).count(), 1);
    // Also where the other program wrote over a file that the add-on replaced:
    // the new version keeps the original of that one.
    replace(&folder, &version(1));
    record(&t, id);
    let recorded = version(1).file("app.exe", version(0).0["app.exe"].clone());
    wait_complete(&t, id, &recorded);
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
    assert_eq!(needs.bytes, size(&version(0)));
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
    let held = copy_bytes(&t);
    assert!(held > 0);
    assert!(t.engine.preview_cleanup(None).unwrap().removed_copies.is_empty());

    t.engine.set_keep_copy(id, false).unwrap();
    assert_eq!(copy_state(&t, id), CopyState::Off);
    assert_eq!(copy_bytes(&t), held);
    let shown = free_up(&t, id);
    assert_eq!(shown.removed_copies, ["App"]);
    assert!(shown.removed_versions.is_empty() && shown.freed_bytes > 0);
    assert_eq!(copy_bytes(&t), 0);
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

#[test]
fn a_file_that_a_running_game_holds_is_waited_for_and_the_others_are_copied_meanwhile() {
    let mut t = TestEngine::new();
    let folder = t.folder("App", &version(0));
    let id = t.add(&folder);
    let game = locked(&folder, "app.exe");
    t.engine.set_keep_copy(id, true).unwrap();
    assert_eq!(wait_behind(&t, id, |why| *why == CopyBehind::FileInUse), None);
    let exe = version(0).0["app.exe"].len() as u64;
    assert_eq!(t.engine.keep_copy_needs(id).unwrap().bytes, exe, "the others are stored");
    // What is stored by then is seen, and survives a restart.
    let partial = copy_bytes(&t);
    assert!(partial > 0);
    t.reopen();
    assert_eq!((t.engine.keep_copy_needs(id).unwrap().bytes, copy_bytes(&t)), (exe, partial));
    drop(game);
    wait_complete(&t, id, &version(0));
    replace(&folder, &version(1));
    record(&t, id);
    go_back(&t, kept_version(id, &version(0)), &folder, &version(0));
}

#[test]
fn half_a_copy_that_is_turned_off_is_named_and_freed() {
    let t = TestEngine::new();
    let folder = t.folder("App", &version(0));
    let id = t.add(&folder);
    let game = locked(&folder, "app.exe");
    t.engine.set_keep_copy(id, true).unwrap();
    wait_behind(&t, id, |why| *why == CopyBehind::FileInUse);
    t.engine.set_keep_copy(id, false).unwrap();
    wait_for("the job to end", || no_copy_job(&t).then_some(()));
    assert!(copy_bytes(&t) > 0);
    let shown = free_up(&t, id);
    assert_eq!(shown.removed_copies, ["App"]);
    assert!(shown.freed_bytes > 0 && copy_bytes(&t) == 0);
    drop(game);
    assert_folder(&folder, &version(0));
}

/// What was read for a version that is gone by the time the copy is finished
/// is used for the next one.
#[test]
fn an_update_in_the_middle_of_a_copy_does_not_start_it_over() {
    let t = TestEngine::new();
    let folder = t.folder("App", &version(0));
    let id = t.add(&folder);
    let game = locked(&folder, "app.exe");
    t.engine.set_keep_copy(id, true).unwrap();
    wait_behind(&t, id, |why| *why == CopyBehind::FileInUse);
    drop(game);
    // Only this file is another one.
    let next = version(0).file("app.exe", random_bytes(777, 12_000));
    fs::write(folder.join("app.exe"), &next.0["app.exe"]).unwrap();
    record(&t, id);
    // Everything would not fit any more.
    wait_complete(&t, id, &next);
    replace(&folder, &version(3));
    record(&t, id);
    go_back(&t, kept_version(id, &next), &folder, &next);
}

#[test]
fn turned_on_and_off_quickly_the_last_word_counts() {
    let t = TestEngine::new();
    let folder = t.folder("App", &version(0));
    let id = t.add(&folder);
    for round in 0..40 {
        t.engine.set_keep_copy(id, round % 2 == 0).unwrap();
        if round % 7 == 0 {
            std::thread::sleep(std::time::Duration::from_millis(round));
        }
    }
    assert_eq!(copy_state(&t, id), CopyState::Off);
    wait_for("the jobs to end", || no_copy_job(&t).then_some(()));
    assert_eq!(copy_state(&t, id), CopyState::Off);
    t.engine.set_keep_copy(id, true).unwrap();
    t.engine.set_keep_copy(id, false).unwrap();
    t.engine.set_keep_copy(id, true).unwrap();
    wait_complete(&t, id, &version(0));
    t.engine.set_keep_copy(id, false).unwrap();
    free_up(&t, id);
    assert_eq!(copy_bytes(&t), 0);
}

#[test]
fn a_copy_of_which_files_were_deleted_is_made_again() {
    let mut t = TestEngine::new();
    let (id, folder) = copied(&t);
    let store = t.engine.keep_copy_needs(id).unwrap().folder;
    t.engine.close();
    let packs: Vec<PathBuf> = walk_files(&store).collect();
    let packs: Vec<&PathBuf> = packs.iter().filter(|path| fs::metadata(path).unwrap().len() > 50_000).collect();
    assert!(!packs.is_empty());
    packs.iter().for_each(|path| fs::remove_file(path).unwrap());
    t.reopen();
    wait_for("the copy to be made again", || {
        let complete = matches!(copy_state(&t, id), CopyState::Complete(_));
        (complete && t.engine.keep_copy_needs(id).unwrap().bytes == 0).then_some(())
    });
    replace(&folder, &version(1));
    record(&t, id);
    go_back(&t, kept_version(id, &version(0)), &folder, &version(0));
}

fn walk_files(folder: &Path) -> Box<dyn Iterator<Item = PathBuf>> {
    let entries = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect::<Vec<_>>();
    Box::new(entries.into_iter().flat_map(|path| match path.is_dir() {
        true => walk_files(&path),
        false => Box::new(std::iter::once(path)) as Box<dyn Iterator<Item = PathBuf>>,
    }))
}

/// The drive with the kept versions is unplugged and comes back.
#[test]
fn without_the_drive_of_the_store_nothing_fails_and_the_copy_goes_on_when_it_is_back() {
    let mut t = TestEngine::new();
    let (id, folder) = copied(&t);
    let (store, away) = (t.engine.keep_copy_needs(id).unwrap().folder, t.path("away"));
    t.engine.close();
    fs::create_dir_all(away.parent().unwrap()).unwrap();
    fs::rename(&store, &away).unwrap();
    t.reopen();
    assert_eq!(wait_behind(&t, id, |why| *why == CopyBehind::NotConnected), None);
    replace(&folder, &version(1));
    record(&t, id);
    assert_eq!(wait_behind(&t, id, |why| *why == CopyBehind::NotConnected), None);
    assert!(!is_offline(&t, id, &version(0)), "nobody can read it now");
    assert!(t.engine.jobs().unwrap().iter().all(|job| job.kind != JobKind::KeepCopy), "nothing to fail");
    let refused = t.engine.keep_copy_needs(id).unwrap_err();
    assert_ne!(refused.kind(), ErrorKind::Internal);

    t.engine.close();
    _ = fs::remove_dir_all(&store);
    fs::rename(&away, &store).unwrap();
    t.reopen();
    wait_complete(&t, id, &version(1));
    go_back(&t, kept_version(id, &version(0)), &folder, &version(0));
}

/// Two versions in a store that is not there while another program brings the
/// next one, which has much of them.
fn updated_without_the_store(t: &mut TestEngine) -> (CollectionId, PathBuf) {
    let (id, folder) = copied(t);
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    replace(&folder, &version(1));
    record(t, id);
    wait_complete(t, id, &version(1));
    let (store, away) = (t.engine.keep_copy_needs(id).unwrap().folder, t.path("away"));
    t.engine.close();
    fs::rename(&store, &away).unwrap();
    t.reopen();
    replace(&folder, &Tree::new().file("app.exe", random_bytes(5, 9_000)));
    record(t, id);
    t.engine.close();
    _ = fs::remove_dir_all(&store);
    fs::rename(&away, &store).unwrap();
    (id, folder)
}

#[test]
fn what_was_recorded_without_the_drive_of_the_store_costs_no_version() {
    // With the next copy, with one that cannot be made, and turned off.
    for case in 0..3 {
        let mut t = TestEngine::new();
        let (id, folder) = updated_without_the_store(&mut t);
        let game = (case > 0).then(|| locked(&folder, "app.exe"));
        t.reopen();
        match case {
            0 => wait_complete(&t, id, &Tree::new().file("app.exe", random_bytes(5, 9_000))),
            _ => _ = wait_behind(&t, id, |why| *why == CopyBehind::FileInUse),
        }
        if case == 2 {
            t.engine.set_keep_copy(id, false).unwrap();
            free_up(&t, id);
        }
        assert!(is_offline(&t, id, &version(0)) && is_offline(&t, id, &version(1)), "case {case}");
        // The one that is left owns all that it needs.
        t.done(t.engine.remove_kept_version(id, build(&version(1))).unwrap());
        assert!(is_offline(&t, id, &version(0)), "case {case}");
        drop(game);
        go_back(&t, kept_version(id, &version(0)), &folder, &version(0));
    }
}

/// The copy is all that is left of what the folder held.
#[test]
fn a_copy_is_given_up_safely_while_the_folder_is_changed() {
    let t = TestEngine::new();
    let (id, folder) = copied(&t);
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    replace(&folder, &version(1));
    record(&t, id);
    wait_complete(&t, id, &version(1));
    let other = Tree::new().file("app.exe", random_bytes(5, 9_000));
    replace(&folder, &other);
    t.done(t.engine.check_files(id).unwrap());
    wait_behind(&t, id, |why| *why == CopyBehind::FolderChanged);
    assert!(is_offline(&t, id, &version(0)));
    t.engine.set_keep_copy(id, false).unwrap();
    free_up(&t, id);
    record(&t, id);
    assert!(is_offline(&t, id, &version(0)));
    go_back(&t, kept_version(id, &version(0)), &folder, &version(0));
}

/// As when a launcher repairs a game: for a moment files are missing, and then
/// all is as it was. No scan ever sees a difference.
#[test]
fn a_copy_that_stopped_goes_on_once_the_files_are_found_as_they_were() {
    let t = TestEngine::new();
    let id = item(&t, &version(0));
    let file = t.path("App").join("app.exe");
    let content = fs::read(&file).unwrap();
    fs::remove_file(&file).unwrap();
    t.engine.set_keep_copy(id, true).unwrap();
    wait_behind(&t, id, |why| *why == CopyBehind::FolderChanged);
    fs::write(&file, content).unwrap();
    record(&t, id);
    wait_complete(&t, id, &version(0));
}

#[test]
fn half_a_copy_saves_what_older_versions_relied_on() {
    let t = TestEngine::new();
    let id = item(&t, &version(0));
    let folder = t.path("App");
    install(&t, &preview(&t, from_patch(&t, "p", &version(0), &version(1))));
    // What version 0 needs of this file is stored since the update. It can be
    // deleted, but not read before it is gone, however soon that is tried again.
    let share_delete = 4;
    let game = fs::OpenOptions::new().read(true).share_mode(share_delete).open(folder.join("app.exe")).unwrap();
    t.engine.set_keep_copy(id, true).unwrap();
    wait_behind(&t, id, |why| *why == CopyBehind::FileInUse);
    let other = Tree::new().file("app.exe", random_bytes(5, 9_000));
    replace(&folder, &other);
    record(&t, id);
    wait_complete(&t, id, &other);
    drop(game);
    assert!(!is_offline(&t, id, &version(1)), "it was never copied in full");
    go_back(&t, kept_version(id, &version(0)), &folder, &version(0));
}

#[test]
fn the_older_versions_do_not_depend_on_the_copy_that_is_given_up() {
    let t = TestEngine::new();
    let (id, folder) = copied(&t);
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    replace(&folder, &version(1));
    record(&t, id);
    wait_complete(&t, id, &version(1));
    // Version 2 comes, and no copy of it: version 1 is the last held in full.
    t.limit_copy_space(Some(1_000));
    replace(&folder, &version(2));
    record(&t, id);
    wait_behind(&t, id, |why| matches!(why, CopyBehind::NotEnoughSpace { .. }));

    t.engine.set_keep_copy(id, false).unwrap();
    let held = copy_bytes(&t);
    let shown = free_up(&t, id);
    assert_eq!((shown.removed_copies.len(), shown.removed_versions.len()), (1, 0));
    assert!(copy_bytes(&t) < held);
    for number in [0, 1] {
        assert!(is_offline(&t, id, &version(number)), "version {number}");
    }
    t.done(t.engine.remove_kept_version(id, build(&version(1))).unwrap());
    assert!(is_offline(&t, id, &version(0)));
    go_back(&t, kept_version(id, &version(0)), &folder, &version(0));
}

#[test]
fn to_remove_the_version_that_is_held_in_full_leaves_the_older_ones() {
    let t = TestEngine::new();
    let (id, folder) = copied(&t);
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    replace(&folder, &version(1));
    record(&t, id);
    wait_complete(&t, id, &version(1));
    t.limit_copy_space(Some(1_000));
    replace(&folder, &version(2));
    record(&t, id);
    wait_behind(&t, id, |why| matches!(why, CopyBehind::NotEnoughSpace { .. }));
    t.done(t.engine.remove_kept_version(id, build(&version(1))).unwrap());
    assert!(is_offline(&t, id, &version(0)));
    go_back(&t, kept_version(id, &version(0)), &folder, &version(0));
}

/// It was held in full once and has been removed since.
#[test]
fn a_version_that_comes_back_is_not_taken_for_the_copy_that_it_was() {
    let t = TestEngine::new();
    let (id, _) = copied(&t);
    // From here on no copy can be made.
    t.limit_copy_space(Some(1_000));
    install(&t, &preview(&t, from_patch(&t, "a", &version(0), &version(1))));
    settled(&t, id);
    t.done(t.engine.remove_kept_version(id, build(&version(0))).unwrap());
    install(&t, &preview(&t, from_patch(&t, "b", &version(1), &version(0))));
    assert!(matches!(settled(&t, id), CopyState::Behind { complete: None, .. }));
}

#[test]
fn turning_a_copy_on_removes_no_version() {
    let t = TestEngine::new();
    let id = item(&t, &version(0));
    for number in [1, 2] {
        let source = from_patch(&t, &format!("p{number}"), &version(number - 1), &version(number));
        install(&t, &preview(&t, source));
    }
    t.engine.set_retention(id, RetentionPolicy::LatestOnly).unwrap();
    t.engine.set_keep_copy(id, true).unwrap();
    wait_complete(&t, id, &version(2));
    wait_for("the job to end", || no_copy_job(&t).then_some(()));
    assert!(is_offline(&t, id, &version(0)) && is_offline(&t, id, &version(1)));
}

#[test]
fn a_pinned_version_stays_pinned_when_its_copy_is_given_up() {
    let t = TestEngine::new();
    let (id, folder) = copied(&t);
    t.engine.set_version_pinned(id, build(&version(0)), true).unwrap();
    t.engine.set_keep_copy(id, false).unwrap();
    let shown = free_up(&t, id);
    assert!(shown.freed_bytes > 0 && copy_bytes(&t) == 0);
    assert!(info(&t, id, &version(0)).unwrap().pinned);
    // As before: when this app replaces it.
    let source = from_patch(&t, "p", &version(0), &version(1));
    install_with(&t, &preview(&t, source), false, ConflictChoice::Stop);
    assert!(is_offline(&t, id, &version(0)));
    // And not when another does. Then it cannot be asked for either.
    replace(&folder, &version(4));
    record(&t, id);
    assert!(!is_offline(&t, id, &version(0)) && !info(&t, id, &version(0)).unwrap().pinned);
    let refused = t.engine.set_version_pinned(id, build(&version(0)), true).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::NotPossible);
}

#[test]
fn two_items_with_the_same_files_do_not_rely_on_each_other() {
    let t = TestEngine::new();
    let (first, second) = (t.folder("App", &version(0)), t.folder("Other", &version(0)));
    let (a, b) = (t.add(&first), t.add(&second));
    t.engine.set_keep_copy(a, true).unwrap();
    wait_complete(&t, a, &version(0));
    assert_eq!(t.engine.keep_copy_needs(b).unwrap().bytes, 0, "it takes no more space");
    // Without one of its own, it is not kept.
    replace(&second, &version(1));
    record(&t, b);
    assert!(!is_offline(&t, b, &version(0)));
    replace(&second, &version(0));
    record(&t, b);
    t.engine.set_keep_copy(b, true).unwrap();
    wait_complete(&t, b, &version(0));

    t.engine.set_keep_copy(a, false).unwrap();
    assert_eq!(free_up(&t, a).freed_bytes, 0, "the other one has all of it");
    t.engine.remove_item(a).unwrap();
    replace(&second, &version(1));
    record(&t, b);
    go_back(&t, kept_version(b, &version(0)), &second, &version(0));
}

/// Waits until nothing changes by itself any more.
fn settled(t: &TestEngine, id: CollectionId) -> CopyState {
    let state = wait_for("the copy to settle", || match copy_state(t, id) {
        CopyState::Making { .. } => None,
        state => no_copy_job(t).then_some(state),
    });
    if matches!(state, CopyState::Complete(_)) {
        assert_eq!(t.engine.keep_copy_needs(id).unwrap().bytes, 0, "a finished copy has everything");
    }
    state
}

/// Everything that can happen to an item with a safety copy, in any order.
/// After each step whatever is said to be available can be restored, and what a
/// finished copy holds survives everything another program does to the folder.
fn walk(seed: u64) {
    const VERSIONS: u64 = 6;
    let mut t = TestEngine::new();
    let folder = t.folder("App", &version(0));
    let id = t.add(&folder);
    let mut at = 0;
    let (mut history, mut pinned) = (Vec::new(), Vec::<u64>::new());
    for (step, dice) in random_bytes(seed, 16 * 4).chunks(4).enumerate() {
        let next = u64::from(dice[1]) % VERSIONS;
        let what = dice[0] % 15;
        history.push((what, next, dice[2] % 4));
        let here = format!("seed {seed}, step {step}: {history:?}");
        let offline = |t: &TestEngine| {
            let versions = t.compared(id);
            let there = versions.iter().filter(|version| version.availability == Availability::Offline);
            there.map(|there| (0..VERSIONS).find(|n| build(&version(*n)) == there.build).unwrap()).collect::<Vec<_>>()
        };
        match what {
            // Another program, at any moment.
            0..=3 => {
                let mut promised = Vec::new();
                if dice[2] % 4 != 0
                    && let CopyState::Complete(version) = settled(&t, id)
                {
                    assert_eq!(version.build, build(&self::version(at)), "{here}");
                    promised = offline(&t);
                    promised.push(at);
                    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
                }
                replace(&folder, &version(next));
                if dice[3] % 4 == 0 {
                    // Nobody has recorded it, and it goes on.
                    replace(&folder, &version(u64::from(dice[3]) % VERSIONS));
                    replace(&folder, &version(next));
                }
                record(&t, id);
                at = next;
                let kept = offline(&t);
                for number in promised.iter().filter(|number| **number != at) {
                    assert!(kept.contains(number), "{here}: version {number} was promised, there are {kept:?}");
                }
            }
            4 | 5 => {
                if let Err(error) = t.engine.set_keep_copy(id, dice[2] % 4 != 0) {
                    assert_eq!(error.kind(), ErrorKind::InsufficientSpace, "{here}");
                }
            }
            6 | 7 => {
                let kept = offline(&t);
                let source = match kept.contains(&next) {
                    true => kept_version(id, &version(next)),
                    false => from_patch(&t, &format!("p{step}"), &version(at), &version(next)),
                };
                if next != at {
                    let shown = preview(&t, source);
                    install_with(&t, &shown, dice[2] % 2 == 0, ConflictChoice::Stop);
                    assert_folder(&folder, &version(next));
                    at = next;
                }
            }
            8 => {
                settled(&t, id);
                let kept = offline(&t);
                t.engine.preview_cleanup(Some(id)).unwrap();
                t.done(t.engine.clean_up(Some(id)).unwrap());
                let left = offline(&t);
                for number in kept.iter().filter(|number| pinned.contains(number)) {
                    assert!(left.contains(number), "{here}: version {number} is pinned, there are {left:?}");
                }
            }
            12 => {
                settled(&t, id);
                let mut kept = offline(&t);
                if let Some(gone) = kept.get(usize::from(dice[1]) % kept.len().max(1)).copied() {
                    t.done(t.engine.remove_kept_version(id, build(&version(gone))).unwrap());
                    kept.retain(|number| *number != gone);
                    pinned.retain(|number| *number != gone);
                    assert_eq!(offline(&t), kept, "{here}: without version {gone}");
                }
            }
            13 => {
                settled(&t, id);
                if let Some(chosen) = offline(&t).get(usize::from(dice[1] % 3)).copied() {
                    let pin = dice[2] % 4 != 0;
                    t.engine.set_version_pinned(id, build(&version(chosen)), pin).unwrap();
                    pinned.retain(|number| *number != chosen);
                    pinned.extend(pin.then_some(chosen));
                }
            }
            9 => {
                let policies = [
                    RetentionPolicy::LatestOnly,
                    RetentionPolicy::KeepPrevious,
                    RetentionPolicy::KeepAll,
                    RetentionPolicy::Budget { max_bytes: 60_000 },
                ];
                t.engine.set_retention(id, policies[usize::from(dice[2] % 4)]).unwrap();
            }
            10 => t.reopen(),
            14 => t.limit_copy_space((dice[2] % 3 != 0).then_some(1_000)),
            _ => {
                t.crash_in(Phase::KeepingHistory);
                if dice[2] % 2 == 0 {
                    replace(&folder, &version(next));
                    record(&t, id);
                    at = next;
                }
                std::thread::sleep(std::time::Duration::from_millis(u64::from(dice[3] % 40)));
                t.reopen();
            }
        }
        if dice[3] % 2 == 0 {
            settled(&t, id);
            for number in offline(&t) {
                let shown = preview(&t, kept_version(id, &version(number)));
                assert_eq!(shown.unavailable_bytes, 0, "{here}: version {number}");
            }
        }
    }
    settled(&t, id);
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    for number in 0..VERSIONS {
        if is_offline(&t, id, &version(number)) {
            go_back(&t, kept_version(id, &version(number)), &folder, &version(number));
        }
    }
}

#[test]
fn whatever_a_copy_promises_holds_whatever_happens() {
    std::thread::scope(|scope| {
        for seed in 100..112 {
            scope.spawn(move || walk(seed));
        }
    });
}
