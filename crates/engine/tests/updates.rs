//! Previewing and installing through the public interface, with real folders
//! and real patch files.

mod updates_support;

use std::fs;

use udm_api::{
    Availability, Backend, ConflictChoice, ConflictReason, ItemStatus, JobOutcome, Relationship, RetentionPolicy,
    UpdateSource,
};
use udm_core::ErrorKind;
use udm_core::testkit::{Tree, random_bytes};
use udm_engine::testing::{TestEngine, assert_folder};
use updates_support::*;

#[test]
fn versions_directly_and_back_again_from_what_was_kept() {
    let t = TestEngine::new();
    let (one, three, five) = (version(1), version(3), version(5));
    let id = item(&t, &one);

    let shown = preview(&t, from_patch(&t, "direct", &one, &five));
    assert_eq!((shown.from.as_ref().unwrap().build, shown.to.build), (build(&one), build(&five)));
    assert_eq!(shown.relationship, Relationship::Unknown, "nobody said which is newer");
    assert_eq!((shown.download_bytes, shown.unavailable_bytes), (0, 0), "a patch brings everything");
    assert_eq!(shown.full_size, five.0.values().map(|bytes| bytes.len() as u64).sum::<u64>());
    assert!(shown.can_install(true) && shown.disk.kept_history > 0 && shown.keep_previous_default);
    let done = install(&t, &shown);
    assert!(done.kept_previous && done.downloaded_bytes == 0 && done.reused_bytes > 0);
    assert_folder(&t.path("App"), &five);
    assert_eq!(current(&t, id), build(&five));
    t.wait_status(id, &ItemStatus::Ready);

    // Back to V1 with nothing but what was kept, then on to V3 from V1.
    let back = preview(&t, kept_version(id, &one));
    assert_eq!((back.download_bytes, back.unavailable_bytes), (0, 0));
    assert!(back.sources.is_empty());
    install(&t, &back);
    assert_folder(&t.path("App"), &one);
    install(&t, &preview(&t, from_patch(&t, "three", &one, &three)));
    assert_folder(&t.path("App"), &three);
    for tree in [&five, &one, &three] {
        install(&t, &preview(&t, kept_version(id, tree)));
        assert_folder(&t.path("App"), tree);
    }
}

#[test]
fn identical_content_is_nothing_to_install() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    item(&t, &one);
    let file = patch(&t, "up", &one, &two);
    let source = UpdateSource::Patch { file, folder: t.path("App") };
    install(&t, &preview(&t, source.clone()));
    let again = preview(&t, source);
    assert!(again.is_same_version());
    assert_eq!(
        (again.download_bytes, again.modified.count, again.added.count, again.disk.peak_temporary),
        (0, 0, 0, 0)
    );
    assert!(t.engine.install(request(&again, true, ConflictChoice::Stop)).is_err(), "there is no plan");
}

/// A launcher may have brought the folder to the very version that the user
/// installs. There is nothing to copy, but it is another version than the
/// recorded one, and the way back must be offered as after any update.
#[test]
fn a_version_that_the_folder_already_holds_is_recorded_by_installing_it() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    let id = item(&t, &one);
    let source = from_patch(&t, "up", &one, &two);
    fs::remove_dir_all(t.path("App")).unwrap();
    t.folder("App", &two);
    let shown = preview(&t, source);
    assert!(!shown.is_same_version() && shown.conflicts.is_empty());
    assert_eq!((shown.modified.count, shown.added.count, shown.removed.count, shown.download_bytes), (0, 0, 0, 0));
    install(&t, &shown);
    assert_folder(&t.path("App"), &two);
    assert_eq!(current(&t, id), build(&two));
    t.wait_status(id, &ItemStatus::Ready);
}

/// Rules say what to leave out of a folder, not that a version lacks what it
/// has: it would look damaged as soon as it is installed.
#[test]
fn a_version_with_files_that_are_left_out_by_now_comes_back_whole() {
    let t = TestEngine::new();
    let one = version(1).file("logs/old.log", "part of version 1").file("logs/deep/more.log", "this too");
    let id = item(&t, &one);
    install(&t, &preview(&t, from_patch(&t, "up", &one, &version(2))));
    t.done(t.engine.set_exclusions(id, vec!["logs".into()]).unwrap());
    fs::create_dir_all(t.path("App").join("logs")).unwrap();
    fs::write(t.path("App").join("logs/run.log"), "written by the program").unwrap();
    t.wait_status(id, &ItemStatus::Ready);

    install(&t, &preview(&t, kept_version(id, &one)));
    let whole = one.clone().file("logs/run.log", "written by the program");
    assert_folder(&t.path("App"), &whole);
    let JobOutcome::Checked(report) = t.done(t.engine.check_files(id).unwrap()) else { panic!() };
    assert!(report.is_healthy() && report.extra.is_empty(), "{report:?}");
    t.done(t.engine.scan(id).unwrap());
    assert_eq!(current(&t, id), build(&one));
    fs::write(t.path("App").join("logs/old.log"), "changed").unwrap();
    let shown = preview(&t, UpdateSource::Restore { item: id });
    assert_eq!(shown.conflicts.len(), 1, "its files are watched over, whatever the rules say");
    fs::write(t.path("App").join("logs/old.log"), "part of version 1").unwrap();

    // And they go with the version.
    install(&t, &preview(&t, kept_version(id, &version(2))));
    assert_folder(&t.path("App"), &version(2).file("logs/run.log", "written by the program"));
    // A patch comes from outside. What it brings is held against the rules.
    let source = from_patch(&t, "again", &version(2), &one);
    assert_eq!(failure(t.finish(t.engine.preview_update(source).unwrap())), ErrorKind::NotPossible);
}

/// An update never touches the user's own files, so it takes nothing from them,
/// and what only they have is not "available offline".
#[test]
fn a_file_of_the_users_own_does_not_make_a_version_available() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    let id = item(&t, &one);
    let shown = preview(&t, from_patch(&t, "up", &one, &two));
    install_with(&t, &shown, false, ConflictChoice::Stop);
    let availability = || {
        preview(&t, UpdateSource::Restore { item: id });
        let versions = t.engine.versions(id).unwrap();
        versions.into_iter().find(|version| version.build == build(&one)).unwrap().availability
    };
    assert_eq!(availability(), Availability::Unavailable);
    for (path, bytes) in &one.0 {
        let name = format!("my copy of {}", path.replace('/', " "));
        fs::write(t.path("App").join(name), bytes).unwrap();
    }
    assert_eq!(availability(), Availability::Unavailable);
    assert!(preview(&t, kept_version(id, &one)).unavailable_bytes > 0);
}

#[test]
fn local_changes_are_shown_and_treated_as_chosen_and_own_files_stay() {
    for choice in [ConflictChoice::KeepCopies, ConflictChoice::Overwrite] {
        let t = TestEngine::new();
        let (one, two) = (version(1), version(2));
        let id = item(&t, &one);
        let folder = t.path("App");
        fs::write(folder.join("app.exe"), "mine").unwrap();
        fs::write(folder.join("save.dat"), "my save").unwrap();
        let shown = preview(&t, from_patch(&t, "up", &one, &two));
        let conflicts: Vec<_> = shown.conflicts.iter().map(|c| (c.path.as_str(), c.reason)).collect();
        assert_eq!(conflicts, [("app.exe", ConflictReason::ModifiedLocally)]);
        assert_eq!(shown.disk.kept_history, 0, "a version with changed files cannot be kept");
        let refused = t.engine.install(request(&shown, true, ConflictChoice::Stop)).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::Conflict);
        let done = install_with(&t, &shown, true, choice);
        assert!(!done.kept_previous);
        assert_eq!(fs::read(folder.join("save.dat")).unwrap(), b"my save");
        assert_eq!(fs::read(folder.join("app.exe")).unwrap(), two.0["app.exe"]);
        let copies = Tree::read_from(&folder).0.values().filter(|bytes| *bytes == b"mine").count();
        assert_eq!(copies, usize::from(choice == ConflictChoice::KeepCopies));
        t.wait_status(id, &ItemStatus::Ready);
    }
}

#[test]
fn restoring_undoes_changes_to_tracked_files_only() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    let folder = t.path("App");
    // Two files mixed up: everything is still there, only in the wrong place.
    fs::write(folder.join("app.exe"), &one.0["common.dat"]).unwrap();
    fs::write(folder.join("common.dat"), &one.0["app.exe"]).unwrap();
    fs::write(folder.join("notes.txt"), "mine").unwrap();
    let shown = preview(&t, UpdateSource::Restore { item: id });
    assert_eq!((shown.modified.count + shown.moved.count, shown.download_bytes), (2, 0));
    assert_eq!(shown.conflicts.len(), 2);
    install_with(&t, &shown, true, ConflictChoice::Overwrite);
    assert_folder(&folder, &one.clone().file("notes.txt", "mine"));

    // Content of which there is no copy left cannot come back by itself.
    fs::remove_file(folder.join("common.dat")).unwrap();
    let shown = preview(&t, UpdateSource::Restore { item: id });
    assert_eq!((shown.added.count, shown.unavailable_bytes), (1, 20_000));
    assert!(!shown.can_install(true));
}

#[test]
fn a_folder_that_changed_after_the_preview_is_not_touched() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    item(&t, &one);
    let shown = preview(&t, from_patch(&t, "up", &one, &two));
    fs::write(t.path("App").join("app.exe"), "changed meanwhile").unwrap();
    let job = t.engine.install(request(&shown, true, ConflictChoice::Overwrite));
    let kind = match job {
        Ok(job) => failure(t.finish(job)),
        Err(error) => error.kind(),
    };
    assert_eq!(kind, ErrorKind::SourceChanged);
    assert_folder(&t.path("App"), &one.clone().file("app.exe", "changed meanwhile"));
}

#[test]
fn a_patch_updates_a_folder_outside_the_library_and_registers_nothing() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    let file = patch(&t, "up", &one, &two);
    let folder = t.folder("Elsewhere", &one.clone().file("own.txt", "kept"));
    let shown = preview(&t, UpdateSource::Patch { file, folder: folder.clone() });
    assert!(shown.conflicts.is_empty(), "{:?}", shown.conflicts);
    assert_eq!(shown.from.as_ref().unwrap().build, build(&one));
    install(&t, &shown);
    assert_folder(&folder, &two.clone().file("own.txt", "kept"));
    assert!(t.engine.library().unwrap().is_empty());
    assert!(t.engine.interrupted_updates().unwrap().is_empty());
    assert!(!folder.join(".udm").exists(), "nothing of the app stays behind");
}

#[test]
fn a_patch_for_another_base_is_refused_and_protected_files_are_not_replaced() {
    let t = TestEngine::new();
    let big = |seed| Tree::new().file("data.bin", random_bytes(seed, 40_000));
    item(&t, &big(1));
    let mut altered = random_bytes(2, 40_000);
    altered[100] ^= 1;
    let source = from_patch(&t, "other", &big(2), &Tree::new().file("data.bin", altered));
    let job = t.engine.preview_update(source).unwrap();
    assert_eq!(failure(t.finish(job)), ErrorKind::IncompatibleBase);
    assert_folder(&t.path("App"), &big(1));

    let guarded = big(1).file("steam_api64.dll", "the original");
    let t = TestEngine::new();
    item(&t, &guarded);
    let replaced = big(1).file("steam_api64.dll", "another one");
    let job = t.engine.preview_update(from_patch(&t, "crack", &guarded, &replaced)).unwrap();
    assert_eq!(failure(t.finish(job)), ErrorKind::ProtectedComponent);
}

/// The base version is unknown to the patch, but what it lacks is still here.
#[test]
fn a_patch_for_another_base_is_completed_from_what_was_kept() {
    let t = TestEngine::new();
    let file = |name: &str, seed| (name.to_owned(), random_bytes(seed, 30_000));
    let tree = |files: &[(String, Vec<u8>)]| {
        files.iter().fold(Tree::new(), |tree, (name, bytes)| tree.file(name, bytes.clone()))
    };
    // The patch goes from B to C, which share "s"; the folder has A, which does
    // not have it, but once held B.
    let (a, b, c) = (tree(&[file("a", 1)]), tree(&[file("a", 2), file("s", 3)]), tree(&[file("a", 4), file("s", 3)]));
    let id = item(&t, &b);
    install(&t, &preview(&t, from_patch(&t, "first", &b, &a)));
    let source = from_patch(&t, "second", &b, &c);
    let shown = preview(&t, source);
    assert_eq!((shown.download_bytes, shown.from.as_ref().unwrap().build), (0, build(&a)));
    install(&t, &shown);
    assert_folder(&t.path("App"), &c);
    for tree in [&a, &b, &c] {
        install(&t, &preview(&t, kept_version(id, tree)));
        assert_folder(&t.path("App"), tree);
    }
}

#[cfg(windows)]
#[test]
fn a_file_that_a_program_has_open_blocks_the_update_until_it_is_closed() {
    use std::os::windows::fs::OpenOptionsExt;

    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    item(&t, &one);
    let source = from_patch(&t, "up", &one, &two);
    // Others may read it, as with a program that is running.
    let open = |path: &str| fs::OpenOptions::new().read(true).share_mode(1).open(t.path("App").join(path)).unwrap();
    let held = open("app.exe");
    let shown = preview(&t, source.clone());
    assert!(!shown.blocked_by.is_empty() && !shown.can_install(true));
    let job = t.engine.install(request(&shown, true, ConflictChoice::Stop));
    let kind = match job {
        Ok(job) => failure(t.finish(job)),
        Err(error) => error.kind(),
    };
    assert_eq!(kind, ErrorKind::FileInUse);
    assert_folder(&t.path("App"), &one);
    drop(held);
    let shown = preview(&t, source);
    assert!(shown.can_install(true), "{:?}", shown.blocked_by);
    install(&t, &shown);
    assert_folder(&t.path("App"), &two);
}

/// The folder of somebody who has the version, but not in the library.
#[test]
fn changed_files_outside_the_library_are_told_from_foreign_ones_if_the_base_is_known() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    item(&t, &one);
    let file = patch(&t, "up", &one, &two);
    let folder = t.folder("Elsewhere", &one.clone().file("app.exe", "mine"));
    let shown = preview(&t, UpdateSource::Patch { file, folder: folder.clone() });
    let conflicts: Vec<_> = shown.conflicts.iter().map(|c| (c.path.as_str(), c.reason)).collect();
    assert_eq!(conflicts, [("app.exe", ConflictReason::ModifiedLocally)]);
    install_with(&t, &shown, false, ConflictChoice::Overwrite);
    assert_folder(&folder, &two);
}

/// Every version that was kept on request stays restorable, byte for byte,
/// whatever chain of updates and returns follows.
#[test]
fn kept_versions_survive_chains_of_updates() {
    for seed in 0..3 {
        let t = TestEngine::new();
        let id = item(&t, &version(0));
        let mut at = 0;
        let mut kept = vec![0];
        for (step, dice) in random_bytes(seed, 10).chunks(2).enumerate() {
            let next = u64::from(dice[0] % 6);
            if next == at {
                continue;
            }
            let source = match kept.contains(&next) {
                true => kept_version(id, &version(next)),
                false => from_patch(&t, &format!("p{step}"), &version(at), &version(next)),
            };
            let shown = preview(&t, source);
            assert_eq!(shown.unavailable_bytes, 0, "seed {seed}, step {step}");
            let done = install(&t, &shown);
            assert!(done.kept_previous, "seed {seed}, step {step}: everything is kept");
            assert_folder(&t.path("App"), &version(next));
            if !kept.contains(&at) {
                kept.push(at);
            }
            // Retention only thins out what is no longer asked for.
            if dice[1] % 4 == 0 {
                t.engine.set_retention(id, RetentionPolicy::KeepLast(2)).unwrap();
                kept = vec![at];
            } else {
                t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
            }
            at = next;
        }
        for number in kept.into_iter().filter(|number| *number != at) {
            install(&t, &preview(&t, kept_version(id, &version(number))));
            assert_folder(&t.path("App"), &version(number));
        }
    }
}

#[test]
fn an_update_that_keeps_nothing_leaves_no_way_back() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    let id = item(&t, &one);
    t.engine.set_retention(id, RetentionPolicy::LatestOnly).unwrap();
    let shown = preview(&t, from_patch(&t, "up", &one, &two));
    assert!(!shown.keep_previous_default);
    assert!(!install_with(&t, &shown, false, ConflictChoice::Stop).kept_previous);
    // Version 1 is still known, but its changed blocks are gone.
    let back = preview(&t, kept_version(id, &one));
    assert!(back.unavailable_bytes > 0 && !back.can_install(true));
    let job = t.engine.install(request(&back, true, ConflictChoice::Stop)).unwrap();
    assert_eq!(failure(t.finish(job)), ErrorKind::MissingData);
    assert_folder(&t.path("App"), &two);
}

#[test]
fn what_an_update_writes_itself_does_not_mark_the_item_as_changed() {
    let t = TestEngine::watching();
    let (one, two) = (version(1), version(2));
    let id = item(&t, &one);
    install(&t, &preview(&t, from_patch(&t, "up", &one, &two)));
    // Longer than the watcher gathers events before it reports them.
    std::thread::sleep(std::time::Duration::from_secs(4));
    t.wait_status(id, &ItemStatus::Ready);
    assert_eq!(current(&t, id), build(&two));
}
