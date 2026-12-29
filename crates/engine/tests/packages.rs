//! Add-ons and profiles: importing, switching, and surviving updates of the
//! version they lie on.

mod updates_support;

use std::fs;

use udm_api::{
    Backend, ConflictChoice, ImportPackage, ItemStatus, PackageFit, PackageSource, ProfileInfo, UpdateSource,
};
use udm_core::testkit::{Tree, random_bytes};
use udm_core::{CollectionId, ErrorKind, ProfileId};
use udm_engine::testing::{TestEngine, assert_folder};
use updates_support::*;

/// What an add-on that replaces the program and adds a file gives.
fn overlay() -> Tree {
    Tree::new().file("app.exe", random_bytes(900, 12_000)).file("mods/extra.dat", random_bytes(901, 9_000))
}

fn modded(mut tree: Tree) -> Tree {
    tree.0.extend(overlay().0);
    tree
}

fn profile(t: &TestEngine, id: CollectionId, wanted: ProfileId) -> ProfileInfo {
    t.engine.profiles(id).unwrap().into_iter().find(|p| p.id == wanted).unwrap()
}

#[test]
fn importing_enables_nothing_and_switching_returns_the_originals_offline() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    let folder = t.folder("overlay", &overlay());
    let package = import(&t, id, "Extra", PackageSource::Folder(folder.clone()));
    fs::remove_dir_all(folder).unwrap();
    assert_folder(&t.path("App"), &one);
    let info = t.engine.packages(id).unwrap().remove(0);
    assert_eq!((info.added, info.replaced, info.removed, info.fit), (1, 1, 0, PackageFit::Fits));
    assert!(info.stored_bytes > 0 && info.used_by.is_empty());

    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    assert!(!profile(&t, id, with).is_active);
    let shown = preview(&t, UpdateSource::Profile { item: id, profile: Some(with) });
    assert_eq!((shown.added.count, shown.modified.count, shown.download_bytes), (1, 1, 0));
    assert_eq!(shown.from.as_ref().unwrap().build, shown.to.build, "the version stays the same");
    install(&t, &shown);
    assert_folder(&t.path("App"), &modded(one.clone()));
    let now = profile(&t, id, with);
    assert!(now.is_active && !now.needs_apply);
    assert_eq!(t.item(id).version.unwrap().build, build(&one));
    t.wait_status(id, &ItemStatus::Ready);
    assert_eq!(t.engine.delete_package(package).unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(t.engine.delete_profile(with).unwrap_err().kind(), ErrorKind::Busy);

    switch(&t, id, None);
    assert_folder(&t.path("App"), &one);
    switch(&t, id, Some(with));
    assert_folder(&t.path("App"), &modded(one.clone()));
    switch(&t, id, None);
    let copy = t.engine.duplicate_profile(with, "Copy").unwrap();
    t.engine.rename_profile(copy, "Other").unwrap();
    assert_eq!(profile(&t, id, copy).name, "Other");
    t.engine.delete_profile(with).unwrap();
    t.engine.delete_profile(copy).unwrap();
    t.engine.delete_package(package).unwrap();
    assert!(t.engine.packages(id).unwrap().is_empty());
}

#[test]
fn the_current_changes_become_an_add_on_that_is_applied_without_writing_anything() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    let folder = t.path("App");
    overlay().write_to(&folder);
    let package = import(&t, id, "Mine", PackageSource::CurrentChanges);
    let with = t.engine.create_profile(id, "Mine", &[package]).unwrap();
    let shown = preview(&t, UpdateSource::Profile { item: id, profile: Some(with) });
    assert_eq!((shown.download_bytes, shown.added.count, shown.modified.count, shown.removed.count), (0, 0, 0, 0));
    assert!(shown.conflicts.is_empty() && shown.can_install(true));
    install(&t, &shown);
    assert_folder(&folder, &modded(one.clone()));
    t.wait_status(id, &ItemStatus::Ready);
    assert_eq!(t.item(id).version.unwrap().build, build(&one));
}

#[test]
fn an_add_on_from_a_modified_copy_travels_as_a_file() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    let copy = t.folder("copy", &modded(one.clone()).without("common.dat"));
    let package = import(&t, id, "Copy", PackageSource::ModifiedCopy(copy));
    let info = t.engine.packages(id).unwrap().remove(0);
    assert_eq!((info.added, info.replaced, info.removed), (1, 1, 1));
    let file = t.path("copy.udmaddon");
    t.done(t.engine.export_package(package, &file).unwrap());
    t.engine.delete_package(package).unwrap();
    let again = import(&t, id, "Back", PackageSource::File(file.clone()));
    let twice = import(&t, id, "Twice", PackageSource::File(file));
    assert_ne!(again, twice);
    let with = t.engine.create_profile(id, "P", &[again]).unwrap();
    switch(&t, id, Some(with));
    assert_folder(&t.path("App"), &modded(one.clone()).without("common.dat"));
    switch(&t, id, None);
    assert_folder(&t.path("App"), &one);
}

#[test]
fn an_update_switches_off_what_no_longer_fits_and_keeps_the_originals() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    let id = item(&t, &one);
    // One replaces the program, which version 2 changes; one only adds.
    let program =
        import(&t, id, "Program", PackageSource::Folder(t.folder("o1", &Tree::new().file("app.exe", "patched"))));
    let extra = import(&t, id, "Extra", PackageSource::Folder(t.folder("o2", &Tree::new().file("extra.dat", "more"))));
    let with = t.engine.create_profile(id, "Both", &[program, extra]).unwrap();
    switch(&t, id, Some(with));

    let file = patch(&t, "up", &one, &two);
    let shown = preview(&t, UpdateSource::Patch { file, folder: t.path("App") });
    assert_eq!(shown.dropped_packages, ["Program"]);
    install(&t, &shown);
    assert_folder(&t.path("App"), &two.clone().file("extra.dat", "more"));
    let now = profile(&t, id, with);
    let states: Vec<_> = now.packages.iter().map(|p| (p.enabled, p.switched_off_by_update)).collect();
    assert_eq!(states, [(false, true), (true, false)]);
    let of = |wanted| t.engine.packages(id).unwrap().into_iter().find(|p| p.id == wanted).unwrap().fit;
    assert!(matches!(of(program), PackageFit::DoesNotFit { count: 1, .. }));
    assert_eq!(of(extra), PackageFit::Fits);

    switch(&t, id, None);
    assert_folder(&t.path("App"), &two);
}

#[test]
fn the_later_add_on_wins_and_the_overlap_is_shown() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let add = |name: &str, content: &str| {
        let folder = t.folder(name, &Tree::new().file("app.exe", content));
        import(&t, id, name, PackageSource::Folder(folder))
    };
    let (a, b) = (add("A", "a"), add("B", "b"));
    let with = t.engine.create_profile(id, "P", &[a, b]).unwrap();
    let overlaps = profile(&t, id, with).overlaps;
    assert_eq!((overlaps.len(), overlaps[0].first, overlaps[0].used, overlaps[0].files), (1, a, b, 1));
    switch(&t, id, Some(with));
    assert_folder(&t.path("App"), &version(1).file("app.exe", "b"));
    t.engine.set_profile_packages(with, vec![(b, true), (a, true)]).unwrap();
    assert!(profile(&t, id, with).needs_apply);
    switch(&t, id, Some(with));
    assert_folder(&t.path("App"), &version(1).file("app.exe", "a"));
}

#[test]
fn protected_files_and_folders_inside_the_item_are_refused() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let protected = t.folder("p", &Tree::new().file("steam_api64.dll", "x"));
    let package = import(&t, id, "Protected", PackageSource::Folder(protected));
    assert!(matches!(t.engine.packages(id).unwrap()[0].fit, PackageFit::Protected { .. }));
    let refused = t.engine.create_profile(id, "P", &[package]).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::ProtectedComponent);

    let inside = t.path("App").join("levels");
    let request =
        ImportPackage { item: id, name: "Inside".into(), from: PackageSource::Folder(inside), leave_out: Vec::new() };
    let job = t.engine.import_package(request).unwrap();
    assert_eq!(failure(t.finish(job)), ErrorKind::NotPossible);
    let same = t.folder("same", &version(1));
    let request =
        ImportPackage { item: id, name: "Same".into(), from: PackageSource::ModifiedCopy(same), leave_out: Vec::new() };
    let job = t.engine.import_package(request).unwrap();
    assert_eq!(failure(t.finish(job)), ErrorKind::NotPossible, "nothing differs");
}

/// Importing the changes made on top of add-ons that are on takes only those,
/// and never the files the user keeps beside the version.
#[test]
fn current_changes_leave_out_what_add_ons_and_the_user_put_there() {
    let t = TestEngine::new();
    let one = version(1);
    let folder = t.folder("App", &one);
    let id = t.add(&folder);
    let extra = import(&t, id, "Extra", PackageSource::Folder(t.folder("o", &Tree::new().file("extra.dat", "more"))));
    let first = t.engine.create_profile(id, "First", &[extra]).unwrap();
    fs::write(folder.join("save.dat"), "my save").unwrap();
    switch(&t, id, Some(first));
    fs::write(folder.join("app.exe"), "changed").unwrap();
    let mine = import(&t, id, "Mine", PackageSource::CurrentChanges);
    let info = t.engine.packages(id).unwrap().into_iter().find(|p| p.id == mine).unwrap();
    assert_eq!((info.added, info.replaced, info.removed), (0, 1, 0), "only the program");
    let both = t.engine.create_profile(id, "Both", &[extra, mine]).unwrap();
    let shown = preview(&t, UpdateSource::Profile { item: id, profile: Some(both) });
    assert_eq!((shown.download_bytes, shown.modified.count, shown.added.count), (0, 0, 0));
    assert!(shown.conflicts.is_empty());
    install(&t, &shown);
    let expected = one.clone().file("app.exe", "changed").file("extra.dat", "more").file("save.dat", "my save");
    assert_folder(&folder, &expected);
    t.wait_status(id, &ItemStatus::Ready);
}

/// An add-on made where files are cut into other blocks is cut again.
#[test]
fn an_add_on_with_other_blocks_can_be_used_and_is_listed_without_its_content() {
    let small = TestEngine::new();
    let one = version(1);
    let id = item(&small, &one);
    let big = Tree::new().file("app.exe", random_bytes(900, 200_000));
    let package = import(&small, id, "Extra", PackageSource::Folder(small.folder("overlay", &big)));
    let file = small.path("extra.udmaddon");
    small.done(small.engine.export_package(package, &file).unwrap());

    let large = TestEngine::new();
    let settings = udm_api::Settings { block_kib: 64, ..large.engine.settings().unwrap() };
    large.engine.save_settings(settings).unwrap();
    let id = item(&large, &one);
    let package = import(&large, id, "Extra", PackageSource::File(file));
    let with = large.engine.create_profile(id, "Modded", &[package]).unwrap();
    assert!(!profile(&large, id, with).needs_apply);
    switch(&large, id, Some(with));
    let modded = one.clone().file("app.exe", big.0["app.exe"].clone());
    assert_folder(&large.path("App"), &modded);
    assert!(!profile(&large, id, with).needs_apply, "blocks make no difference to what a profile gives");
    large.wait_status(id, &ItemStatus::Ready);
    switch(&large, id, None);
    assert_folder(&large.path("App"), &one);
}

#[test]
fn a_profile_in_use_by_an_update_cannot_be_deleted() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("overlay", &overlay())));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    let shown = preview(&t, UpdateSource::Profile { item: id, profile: Some(with) });
    let job = t.engine.install(request(&shown, true, ConflictChoice::Stop)).unwrap();
    // At any moment: either it is refused, or the update no longer has it.
    let deleted = (t.engine.delete_profile(with), t.engine.delete_package(package));
    match t.finish(job) {
        udm_api::JobState::Completed(_) => {
            assert!(deleted.0.is_err());
            assert_folder(&t.path("App"), &modded(version(1)));
            assert!(profile(&t, id, with).is_active);
        }
        other => {
            assert_eq!(failure(other), ErrorKind::SourceChanged);
            assert_folder(&t.path("App"), &version(1));
        }
    }
}

#[test]
fn what_an_add_on_brought_never_becomes_part_of_the_game() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("overlay", &overlay())));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    switch(&t, id, Some(with));

    // The add-on's program writes its own settings, and something writes over
    // the file that it replaced. The game updates a file of its own.
    let folder = t.path("App");
    fs::write(folder.join("mods/extra.dat"), "my settings").unwrap();
    fs::write(folder.join("app.exe"), "patched since").unwrap();
    fs::write(folder.join("common.dat"), "new content").unwrap();
    t.done(t.engine.scan(id).unwrap());
    let expected = one.clone().file("common.dat", b"new content".to_vec());
    assert_eq!(t.item(id).version.unwrap().build, build(&expected), "the version has neither of the two");
    t.wait_status(id, &ItemStatus::Ready);
    let now = modded(expected.clone())
        .file("mods/extra.dat", b"my settings".to_vec())
        .file("app.exe", b"patched since".to_vec());
    assert!(!profile(&t, id, with).needs_apply, "there is nothing to apply");

    // Switching the same add-on again leaves them.
    switch(&t, id, Some(with));
    assert_folder(&folder, &now);
    t.wait_status(id, &ItemStatus::Ready);

    // What is changed stays in an add-on that is made of the folder's changes.
    let mine = import(&t, id, "Mine", PackageSource::CurrentChanges);
    let info = t.engine.packages(id).unwrap().into_iter().find(|p| p.id == mine).unwrap();
    assert_eq!((info.added, info.replaced, info.removed), (1, 1, 0));

    // Switching off says what would be lost, and keeps it if asked to.
    let off = preview(&t, UpdateSource::Profile { item: id, profile: None });
    let asked: Vec<_> = off.conflicts.iter().map(|conflict| conflict.path.to_string()).collect();
    assert_eq!(asked, ["app.exe", "mods/extra.dat"]);
    let job = t.engine.install(request(&off, false, ConflictChoice::Overwrite)).unwrap();
    t.done(job);
    assert_folder(&folder, &expected);
    t.wait_status(id, &ItemStatus::Ready);
}

/// A version in which another file has the same content as the program, and an
/// add-on that replaces the program.
fn twins(t: &TestEngine) -> (Tree, CollectionId, ProfileId) {
    let one = version(1).file("twin.dat", random_bytes(201, 12_000));
    let id = item(t, &one);
    let patched = Tree::new().file("app.exe", random_bytes(900, 12_000));
    let package = import(t, id, "Program", PackageSource::Folder(t.folder("overlay", &patched)));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    (one, id, with)
}

#[test]
fn an_original_is_whole_without_anything_else_that_is_in_the_folder() {
    let t = TestEngine::new();
    let (one, id, with) = twins(&t);
    assert_eq!(one.0["app.exe"], one.0["twin.dat"], "test setup");
    switch(&t, id, Some(with));
    fs::write(t.path("App").join("twin.dat"), "written over by the program").unwrap();
    // Nothing about the setting or a clean-up takes it away.
    t.engine.set_retention(id, udm_api::RetentionPolicy::ListOnly).unwrap();
    t.engine.preview_cleanup(None).unwrap();
    t.done(t.engine.clean_up(None).unwrap());

    let off = preview(&t, UpdateSource::Profile { item: id, profile: None });
    assert_eq!((off.download_bytes, off.unavailable_bytes, off.not_restored.count), (0, 0, 0));
    install(&t, &off);
    assert_folder(&t.path("App"), &one.clone().file("twin.dat", b"written over by the program".to_vec()));
}

#[test]
fn switching_off_works_for_all_other_files_when_an_original_is_damaged() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("overlay", &overlay())));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    switch(&t, id, Some(with));
    damage(&t);

    // Reading it shows the damage; from then on it is known to be gone.
    let off = preview(&t, UpdateSource::Profile { item: id, profile: None });
    let job = t.engine.install(request(&off, false, ConflictChoice::Stop)).unwrap();
    failure(t.finish(job));
    assert_folder(&t.path("App"), &modded(version(1)));

    let off = preview(&t, UpdateSource::Profile { item: id, profile: None });
    let left: Vec<_> = off.not_restored.examples.iter().map(ToString::to_string).collect();
    assert_eq!(left, ["app.exe"]);
    assert_eq!((off.not_restored.count, off.unavailable_bytes, off.removed.count), (1, 0, 1));
    assert!(off.can_install(false));
    install(&t, &off);
    let kept = version(1).file("app.exe", overlay().0["app.exe"].clone());
    assert_folder(&t.path("App"), &kept);
    assert_eq!(t.item(id).active_profile, None);
    t.wait_status(id, &ItemStatus::ChangedLocally);

    // Once the launcher has put it back, all is as recorded.
    version(1).write_to(&t.path("App"));
    t.done(t.engine.scan(id).unwrap());
    t.wait_status(id, &ItemStatus::Ready);
    assert_eq!(t.item(id).version.unwrap().build, build(&version(1)));
}

/// An update stops at the first damaged block, but the next preview knows them
/// all: nobody has to try again for each.
#[test]
fn all_damaged_originals_are_known_after_the_first_attempt() {
    const MANY: u64 = 60;
    let t = TestEngine::new();
    let many = |tree: Tree, seed: u64| {
        (0..MANY).fold(tree, |tree, i| tree.file(&format!("data/{i}.pak"), random_bytes(seed + i, 9_000)))
    };
    let id = item(&t, &many(version(1), 1_000));
    let package = import(&t, id, "Many", PackageSource::Folder(t.folder("overlay", &many(Tree::new(), 2_000))));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    switch(&t, id, Some(with));
    damage(&t);
    let source = UpdateSource::Profile { item: id, profile: None };
    let off = preview(&t, source.clone());
    assert_eq!(off.not_restored.count, 0, "nobody has read them yet");
    failure(t.finish(t.engine.install(request(&off, false, ConflictChoice::Stop)).unwrap()));
    let off = preview(&t, source);
    assert_eq!((off.not_restored.count, off.unavailable_bytes), (MANY, 0));
    install(&t, &off);
    assert_folder(&t.path("App"), &many(version(1), 2_000));
}

/// The game with files that it writes itself.
fn played() -> Tree {
    version(1).file("users/save.dat", b"level 1".to_vec()).file("users/settings.lua", b"volume=5".to_vec())
}

#[test]
fn switching_leaves_alone_what_the_game_wrote_in_its_own_folder() {
    let t = TestEngine::new();
    let one = played();
    let id = item(&t, &one);
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("overlay", &overlay())));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    switch(&t, id, Some(with));

    // A session: it saves, removes a file and writes a log. The old save is not
    // kept anywhere.
    let folder = t.path("App");
    fs::write(folder.join("users/save.dat"), "level 7").unwrap();
    fs::remove_file(folder.join("users/settings.lua")).unwrap();
    fs::write(folder.join("users/log.txt"), "played").unwrap();
    let mut now = played();
    now.0.remove("users/settings.lua");
    let now = now.file("users/save.dat", b"level 7".to_vec()).file("users/log.txt", b"played".to_vec());

    for _ in 0..2 {
        let off = preview(&t, UpdateSource::Profile { item: id, profile: None });
        assert_eq!((off.added.count, off.modified.count, off.removed.count), (0, 1, 1));
        assert_eq!((off.download_bytes, off.unavailable_bytes), (0, 0));
        assert_eq!(off.full_size, off.modified.bytes, "it speaks of the add-on's files, not of the whole game");
        assert!(off.conflicts.is_empty() && off.can_install(false));
        install(&t, &off);
        assert_folder(&folder, &now);
        // What the game wrote still differs from the version.
        t.wait_status(id, &ItemStatus::ChangedLocally);
        let differs = t.engine.item(id).unwrap().changes.unwrap().files;
        let names: Vec<_> = differs.examples.iter().map(ToString::to_string).collect();
        // The log appeared beside the version and is the user's own.
        assert_eq!(names, ["users/save.dat", "users/settings.lua"]);

        let on = preview(&t, UpdateSource::Profile { item: id, profile: Some(with) });
        assert_eq!((on.added.count, on.modified.count, on.removed.count), (1, 1, 0));
        assert!(on.conflicts.is_empty() && on.can_install(false));
        install(&t, &on);
        assert_folder(&folder, &modded(now.clone()));
        t.wait_status(id, &ItemStatus::ChangedLocally);
    }

    // With its own files as they were, nothing is different any more.
    switch(&t, id, None);
    fs::write(folder.join("users/save.dat"), "level 1").unwrap();
    fs::write(folder.join("users/settings.lua"), "volume=5").unwrap();
    fs::remove_file(folder.join("users/log.txt")).unwrap();
    t.done(t.engine.check_files(id).unwrap());
    t.wait_status(id, &ItemStatus::Ready);
}

#[test]
fn an_add_ons_file_that_was_changed_since_is_asked_about_and_nothing_else_is() {
    let t = TestEngine::new();
    let id = item(&t, &played());
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("overlay", &overlay())));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    switch(&t, id, Some(with));
    let folder = t.path("App");
    fs::write(folder.join("users/save.dat"), "level 7").unwrap();
    fs::write(folder.join("mods/extra.dat"), "settings of the add-on").unwrap();

    let off = preview(&t, UpdateSource::Profile { item: id, profile: None });
    let asked: Vec<_> = off.conflicts.iter().map(|conflict| conflict.path.to_string()).collect();
    assert_eq!(asked, ["mods/extra.dat"]);
    assert!(off.can_install(false), "the originals are there");
}

/// Its program has changed a file of an add-on, and that was kept. Which file
/// the add-on had brought must be known for as long as it is on.
#[test]
fn a_changed_file_of_an_add_on_is_asked_about_also_after_a_restart() {
    let mut t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("overlay", &overlay())));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    switch(&t, id, Some(with));
    let folder = t.path("App");
    for settings in ["my settings", "other settings"] {
        fs::write(folder.join("mods/extra.dat"), settings).unwrap();
        t.done(t.engine.scan(id).unwrap());
        t.wait_status(id, &ItemStatus::Ready);
        assert_eq!(current(&t, id), build(&one));
        t.reopen();
        assert!(!profile(&t, id, with).needs_apply);
        let off = preview(&t, UpdateSource::Profile { item: id, profile: None });
        let asked: Vec<_> = off.conflicts.iter().map(|conflict| conflict.path.to_string()).collect();
        assert_eq!(asked, ["mods/extra.dat"]);
        assert_eq!(off.not_restored.count, 0);
    }
    let off = preview(&t, UpdateSource::Profile { item: id, profile: None });
    install_with(&t, &off, false, ConflictChoice::KeepCopies);
    assert_folder(&folder, &one.file("mods/extra (your copy).dat", b"other settings".to_vec()));
}

/// Windows does not care how a name is written, and programs write their files
/// in other case at times.
#[test]
fn files_of_add_ons_are_known_under_names_in_other_case() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("overlay", &overlay())));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    switch(&t, id, Some(with));
    let folder = t.path("App");
    for (old, new) in [("mods/extra.dat", "mods/Extra.DAT"), ("app.exe", "App.EXE")] {
        fs::remove_file(folder.join(old)).unwrap();
        fs::write(folder.join(new), "written since").unwrap();
    }
    fs::write(folder.join("common.dat"), "new content").unwrap();
    t.done(t.engine.scan(id).unwrap());
    let expected = one.file("common.dat", b"new content".to_vec());
    assert_eq!(current(&t, id), build(&expected), "neither of the two is the version's");
    t.wait_status(id, &ItemStatus::Ready);

    let off = preview(&t, UpdateSource::Profile { item: id, profile: None });
    assert_eq!((off.conflicts.len(), off.not_restored.count), (2, 0));
    install_with(&t, &off, false, ConflictChoice::Overwrite);
    assert_folder(&folder, &expected);
    t.wait_status(id, &ItemStatus::Ready);
}

/// The originals can be done without. The files of an add-on cannot: a folder
/// without them does not have it.
#[test]
fn an_add_on_whose_files_are_damaged_is_not_switched_on() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("overlay", &overlay())));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    damage(&t);
    let source = UpdateSource::Profile { item: id, profile: Some(with) };
    let on = preview(&t, source.clone());
    failure(t.finish(t.engine.install(request(&on, false, ConflictChoice::Stop)).unwrap()));
    let on = preview(&t, source);
    assert_eq!(on.not_restored.count, 0);
    assert!(on.unavailable_bytes > 0 && !on.can_install(false));
    assert_folder(&t.path("App"), &version(1));
    assert_eq!(t.item(id).active_profile, None);
}

/// A version from somebody who cuts files into larger blocks, in a folder in
/// which other files have changed.
#[test]
fn a_version_with_larger_blocks_can_be_switched_and_recorded_in_a_changed_folder() {
    let publisher = TestEngine::new();
    let settings = udm_api::Settings { block_kib: 1024, ..publisher.engine.settings().unwrap() };
    publisher.engine.save_settings(settings).unwrap();
    let large = |number| version(number).file("large.pak", random_bytes(70 + number, 3_000_000));
    let file = patch(&publisher, "up", &large(1), &large(2));

    let t = TestEngine::new();
    let id = item(&t, &large(1));
    install(&t, &preview(&t, UpdateSource::Patch { file, folder: t.path("App") }));
    let folder = t.path("App");
    let mods = Tree::new().file("large.pak", random_bytes(80, 700_000)).file("mods/extra.dat", "settings");
    let package = import(&t, id, "Large", PackageSource::Folder(t.folder("overlay", &mods)));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    let changed = |tree: Tree| tree.file("common.dat", b"changed since".to_vec());
    let modded = |mut tree: Tree| {
        tree.0.extend(mods.0.clone());
        tree
    };
    fs::write(folder.join("common.dat"), "changed since").unwrap();
    for _ in 0..2 {
        switch(&t, id, Some(with));
        assert_folder(&folder, &modded(changed(large(2))));
        switch(&t, id, None);
        assert_folder(&folder, &changed(large(2)));
    }
    switch(&t, id, Some(with));
    fs::write(folder.join("mods/extra.dat"), "other settings").unwrap();
    t.done(t.engine.scan(id).unwrap());
    assert_eq!(current(&t, id), build(&changed(large(2))));
    let off = preview(&t, UpdateSource::Profile { item: id, profile: None });
    assert_eq!((off.conflicts.len(), off.not_restored.count), (1, 0));
    install_with(&t, &off, false, ConflictChoice::Overwrite);
    assert_folder(&folder, &changed(large(2)));
}

/// An original that cannot be put back leaves the file as it is, whatever its
/// program calls it now.
#[test]
fn a_file_that_cannot_be_put_back_stays_under_its_name_in_other_case() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("overlay", &overlay())));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    switch(&t, id, Some(with));
    let folder = t.path("App");
    fs::remove_file(folder.join("app.exe")).unwrap();
    fs::write(folder.join("App.EXE"), "written since").unwrap();
    damage(&t);
    let source = UpdateSource::Profile { item: id, profile: None };
    let off = preview(&t, source.clone());
    failure(t.finish(t.engine.install(request(&off, false, ConflictChoice::Overwrite)).unwrap()));
    let off = preview(&t, source);
    assert_eq!(off.not_restored.count, 1);
    install_with(&t, &off, false, ConflictChoice::Overwrite);
    assert_folder(&folder, &one.without("app.exe").file("App.EXE", b"written since".to_vec()));
}

/// Kept versions rely on what the folder holds, not on what is recorded: here a
/// file of an add-on was the last one with a block that a kept version needs.
#[test]
fn a_kept_version_stays_whole_after_a_switch_in_a_changed_folder() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    t.engine.set_retention(id, udm_api::RetentionPolicy::KeepAll).unwrap();
    let two = one.clone().file("new.pak", random_bytes(60, 9_000));
    let folder = t.path("App");
    two.write_to(&folder);
    t.done(t.engine.scan(id).unwrap());
    for tree in [&one, &two] {
        install(&t, &preview(&t, UpdateSource::Version { item: id, build: build(tree) }));
    }

    let same = Tree::new().file("mods/same.dat", one.0["common.dat"].clone());
    let package = import(&t, id, "Same", PackageSource::Folder(t.folder("overlay", &same)));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    switch(&t, id, Some(with));
    fs::write(folder.join("common.dat"), "written over").unwrap();
    switch(&t, id, None);
    t.engine.delete_profile(with).unwrap();
    t.engine.delete_package(package).unwrap();
    t.engine.preview_cleanup(None).unwrap();
    t.done(t.engine.clean_up(None).unwrap());

    let back = preview(&t, UpdateSource::Version { item: id, build: build(&one) });
    assert_eq!(back.unavailable_bytes, 0);
    install_with(&t, &back, false, ConflictChoice::Overwrite);
    assert_folder(&folder, &one);
}
