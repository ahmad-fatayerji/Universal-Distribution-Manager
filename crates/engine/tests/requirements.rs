//! What this program promises, one test for each promise, through the public
//! interface only and with real folders, files and connections.
//!
//! Promises that other tests in this folder prove from the outside as well, and
//! in more variations:
//!
//! * after any interruption one version is whole, and every kept one can be
//!   restored: `model`, `killed`, `updates_recovery`
//! * kept versions over long chains of updates: `updates_chains`
//! * names and dates of equal folders on two computers: `sharing::items`
//! * who gets what, and who no longer does: `sharing`

#[path = "sharing/support.rs"]
#[allow(dead_code)]
mod people;
mod updates_support;

use std::fs;
use std::time::Duration;

use people::{befriend, friend, offered, person, share};
use udm_api::{
    Availability, Backend, DateKind, Event, ItemStatus, JobKind, JobState, LinkTarget, PackageFit, PackageSource,
    RecoveryAction, RelationChoice, Relationship, RetentionPolicy, UNKNOWN_VERSION, UpdateSource, VersionEdit,
    VersionInfo, VersionStatus,
};
use udm_core::testkit::{Tree, random_bytes};
use udm_core::version::{RelationBasis, VersionFact};
use udm_core::{BuildId, CollectionId, Confidence, ErrorKind, Phase};
use udm_engine::Engine;
use udm_engine::testing::{TestEngine, assert_folder, wait_for};
use updates_support::*;

fn info(t: &TestEngine, id: CollectionId, build: BuildId) -> VersionInfo {
    t.engine.versions(id).unwrap().into_iter().find(|version| version.build == build).expect("a known version")
}

/// Two people who are friends, and an item of the first one that both have.
fn two_with(tree: &Tree) -> (TestEngine, TestEngine, CollectionId) {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", tree));
    sam.add(&sam.folder("Game", tree));
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1.0", &[]);
    offered(&sam, "Game");
    sam.engine.link_shared_item(item, LinkTarget::ExistingFolder(sam.path("Game"))).unwrap();
    wait_for("the shared version", || {
        let versions = sam.engine.versions(item).ok()?;
        versions.iter().any(|v| v.is_current && !v.peers.is_empty()).then_some(())
    });
    (alex, sam, item)
}

#[test]
fn fingerprints_are_deterministic() {
    let tree = version(1);
    let t = TestEngine::new();
    let id = t.add(&t.folder("App", &tree));
    let first = current(&t, id);
    t.done(t.engine.scan(id).unwrap());
    assert_eq!(current(&t, id), first);
    // Without what was remembered about the files.
    let TestEngine { engine, config, temp } = t;
    drop(engine);
    fs::remove_dir_all(&config.cache_dir).unwrap();
    let t = TestEngine { engine: Engine::open(config.clone()).unwrap(), config, temp };
    t.done(t.engine.scan(id).unwrap());
    assert_eq!(current(&t, id), first);

    // Another computer, which cuts files into other blocks.
    let other = TestEngine::new();
    let settings = udm_api::Settings { block_kib: 64, ..other.engine.settings().unwrap() };
    other.engine.save_settings(settings).unwrap();
    let id = other.add(&other.folder("App", &tree));
    assert_eq!(current(&other, id), first);
    // One byte makes another version.
    let mut bytes = tree.0["app.exe"].clone();
    bytes[5_000] ^= 1;
    let id = other.add(&other.folder("App 2", &tree.clone().file("app.exe", bytes)));
    assert_ne!(current(&other, id), first);
}

#[test]
fn identical_installations_at_different_paths_are_the_same_version() {
    let t = TestEngine::new();
    let tree = version(1);
    let id = t.add(&t.folder("App", &tree));
    let elsewhere = t.folder("some other place/with another name", &tree);
    let file = elsewhere.join("app.exe");
    let long_ago = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    fs::File::options().write(true).open(&file).unwrap().set_modified(long_ago).unwrap();
    let mut permissions = fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions.clone()).unwrap();
    fs::create_dir(elsewhere.join("an empty folder")).unwrap();
    let other = t.add(&elsewhere);
    assert_eq!(current(&t, other), current(&t, id));
    // So that the temporary folder can be deleted.
    #[expect(clippy::permissions_set_readonly_false, reason = "Windows has no other permissions here")]
    permissions.set_readonly(false);
    fs::set_permissions(&file, permissions).unwrap();
}

#[test]
fn excluded_files_are_visible_but_no_part_of_the_version_and_never_touched() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let plain = current(&t, id);
    let folder = t.path("App");
    let own = Tree::new().file("saves/first.sav", "my progress").file("run.log", "one line");
    own.write_to(&folder);
    t.done(t.engine.set_exclusions(id, vec!["saves".into(), "*.log".into()]).unwrap());
    assert_eq!(current(&t, id), plain);
    let shown = t.engine.file_scope(id).unwrap();
    let names: Vec<_> = shown.excluded_examples.iter().map(ToString::to_string).collect();
    assert_eq!((shown.excluded_files, names), (2, vec!["run.log".to_owned(), "saves/first.sav".to_owned()]));

    let with_own = |mut tree: Tree| {
        tree.0.extend(own.0.clone());
        tree
    };
    install(&t, &preview(&t, from_patch(&t, "up", &version(1), &version(2))));
    assert_folder(&folder, &with_own(version(2)));
    install(&t, &preview(&t, kept_version(id, &version(1))));
    assert_folder(&folder, &with_own(version(1)));
    t.wait_status(id, &ItemStatus::Ready);
}

#[test]
fn what_is_said_about_a_version_never_changes_its_identity() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let first = current(&t, id);
    install(&t, &preview(&t, from_patch(&t, "up", &version(1), &version(2))));
    let edit = VersionEdit {
        number: Some("7.0".into()),
        name: Some("Winter".into()),
        release_date: Some(people::date(2001, 2, 3)),
        notes: Some("Everything is different".into()),
    };
    t.engine.edit_version(id, first, edit).unwrap();
    t.engine.relate_versions(id, first, RelationChoice::Newer, current(&t, id)).unwrap();
    t.engine.rename_item(id, "Another name").unwrap();
    let said = info(&t, id, first);
    assert_eq!((said.title(), said.build), ("Winter", first));
    assert!(matches!(said.relationship, Relationship::Newer(_)), "as stated, although it was here first");
    install(&t, &preview(&t, kept_version(id, &version(1))));
    t.done(t.engine.scan(id).unwrap());
    assert_eq!(current(&t, id), first);
    assert_eq!(t.engine.versions(id).unwrap().len(), 2, "no version came into being by being described");
}

/// Later, larger and with more files is not newer. Nobody has said so.
#[test]
fn unknown_chronology_is_shown_as_unknown() {
    let t = TestEngine::new();
    let one = version(1);
    let two = version(2).file("more/a.bin", random_bytes(70, 30_000)).file("more/b.bin", "new");
    let id = item(&t, &one);
    let shown = preview(&t, from_patch(&t, "up", &one, &two));
    assert_eq!(shown.relationship, Relationship::Unknown);
    assert_eq!((shown.from.as_ref().unwrap().title(), shown.to.title()), (UNKNOWN_VERSION, UNKNOWN_VERSION));
    install(&t, &shown);
    let before = info(&t, id, build(&one));
    assert_eq!((before.relationship, before.status()), (Relationship::Unknown, VersionStatus::Unknown));
    assert_eq!(before.title(), UNKNOWN_VERSION);
    assert_eq!(before.label().date.kind, DateKind::FirstSeen, "a date says what it is");
    let guess = before.dates.released.map(|date| date.confidence);
    assert_eq!(guess, Some(Confidence::Estimate), "the times of the files are no more than a suggestion");
}

#[test]
fn conflicting_names_and_dates_are_all_shown_until_the_user_settles_them() {
    let (mut alex, sam) = (person("Alex"), person("Sam"));
    let tree = people::game(500);
    let item = alex.add(&alex.folder("Game", &tree));
    let mine = sam.add(&sam.folder("Game", &tree));
    let build = current(&alex, item);
    let said = |number: &str, year| VersionEdit {
        number: Some(number.into()),
        release_date: Some(people::date(year, 5, 6)),
        ..VersionEdit::default()
    };
    sam.engine.edit_version(mine, build, said("1.4", 2020)).unwrap();
    // Otherwise what is said later could count as an answer to this.
    std::thread::sleep(Duration::from_millis(1100));
    alex.engine.edit_version(item, build, said("1.5", 2021)).unwrap();
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1.5", &[]);
    offered(&sam, "Game");
    sam.engine.link_shared_item(item, LinkTarget::ExistingFolder(sam.path("Game"))).unwrap();

    let conflicted = wait_for("both statements", || {
        let version = sam.engine.versions(item).ok()?.into_iter().find(|version| version.build == build)?;
        (version.conflicts.len() == 2).then_some(version)
    });
    let options = |wanted: fn(&VersionFact) -> bool| {
        let conflict = conflicted.conflicts.iter().find(|conflict| wanted(&conflict.options[0].value)).unwrap();
        let mut options: Vec<_> =
            conflict.options.iter().map(|option| (option.contributor.clone(), option.value.clone())).collect();
        options.sort_by(|a, b| b.0.cmp(&a.0));
        options
    };
    let number = |text: &str| VersionFact::Number(text.into());
    assert_eq!(
        options(|fact| matches!(fact, VersionFact::Number(_))),
        [("You".to_owned(), number("1.4")), ("Alex".to_owned(), number("1.5"))]
    );
    let day = |year| VersionFact::ReleaseDate(people::date(year, 5, 6));
    assert_eq!(
        options(|fact| matches!(fact, VersionFact::ReleaseDate(_))),
        [("You".to_owned(), day(2020)), ("Alex".to_owned(), day(2021))]
    );
    assert_eq!(conflicted.title(), "V1.5", "the publisher's signed word counts more than that of anybody else");
    let refused = sam.engine.edit_version(item, build, said("1.4", 2021)).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::NotPossible);
    assert!(refused.to_string().contains("publisher's signed version number stays in use"), "{refused}");
    assert_eq!(info(&sam, item, build).title(), "V1.5");
    sam.engine.edit_version(item, build, said("1.5", 2021)).unwrap();
    let settled = info(&sam, item, build);
    assert!(settled.conflicts.is_empty());
    assert_eq!(settled.title(), "V1.5");
    assert_eq!(settled.dates.released.unwrap().value, people::date(2021, 5, 6));

    // Whoever published a value corrects it at once; the others hear of it with
    // the next share.
    alex.engine.edit_version(item, build, said("1.6", 2021)).unwrap();
    assert_eq!(info(&alex, item, build).title(), "V1.6");
    alex.reopen();
    assert_eq!(info(&alex, item, build).title(), "V1.6");
    assert_eq!(info(&sam, item, build).title(), "V1.5");
    share(&alex, item, vec![friend(&sam)], "1.6", &[]);
    wait_for("the correction", || (info(&sam, item, build).title() == "V1.6").then_some(()));
}

#[test]
fn a_name_reaches_everybody_with_the_same_files() {
    let tree = people::game(510);
    let (alex, sam, item) = two_with(&tree);
    let build = current(&alex, item);
    assert_eq!(current(&sam, item), build);
    let edit = VersionEdit {
        name: Some("Anniversary".into()),
        release_date: Some(people::date(2019, 8, 7)),
        notes: Some("With the new levels".into()),
        ..VersionEdit::default()
    };
    alex.engine.edit_version(item, build, edit).unwrap();
    let heard = wait_for("what Alex said", || {
        let version = info(&sam, item, build);
        (version.title() == "Anniversary" && version.dates.released.is_some()).then_some(version)
    });
    assert_eq!(heard.dates.released.unwrap().value, people::date(2019, 8, 7));
    assert_eq!(heard.notes.unwrap().value, "With the new levels");
    assert_folder(&sam.path("Game"), &tree);
}

/// Two releases that both follow the same one are neither newer nor older than
/// each other, and going from one to the other is an update like any other.
#[test]
fn divergent_histories_are_neither_newer_nor_older() {
    let base = people::game(515);
    let (alex, sam, item) = two_with(&base);
    let (mine, other) = (people::patched(&base, 516), base.clone().file("other.pak", random_bytes(517, 20_000)));
    let first = current(&sam, item);
    for (tree, name, expected) in [
        (&mine, "2.0 a", Relationship::Newer(RelationBasis::ReleaseHistory)),
        (&other, "2.0 b", Relationship::Divergent),
    ] {
        fs::remove_dir_all(alex.path("Game")).unwrap();
        alex.folder("Game", tree);
        share(&alex, item, vec![friend(&sam)], name, &[first]);
        // Sam may ask while Alex is still writing it all down, and then hears of
        // the name before the release.
        let offer = wait_for("the order of the versions", || {
            Some(people::version(&sam, item, name)).filter(|offer| offer.relationship == expected)
        });
        people::install(&sam, item, offer.build);
        assert_folder(&sam.path("Game"), tree);
    }
    let versions = [info(&sam, item, first), info(&sam, item, build(&mine))];
    let expected = [Relationship::Older(RelationBasis::ReleaseHistory), Relationship::Divergent];
    assert_eq!(versions.map(|version| version.relationship), expected);
}

/// From any version to any other in one step; none in between is installed or
/// needed.
#[test]
fn a_direct_upgrade_across_several_versions_and_a_direct_downgrade() {
    let t = TestEngine::new();
    let id = t.add(&t.folder("App", &version(1)));
    let up = from_patch(&t, "up", &version(1), &version(5));
    let down = from_patch(&t, "down", &version(5), &version(1));
    let summary = install(&t, &preview(&t, up));
    assert!(summary.reused_bytes > summary.full_size / 2, "only what differs is written: {summary:?}");
    assert_folder(&t.path("App"), &version(5));
    install(&t, &preview(&t, down));
    assert_folder(&t.path("App"), &version(1));
    assert_eq!(t.engine.versions(id).unwrap().len(), 2);
}

/// Whoever has the files already, from wherever, gets the version without a
/// byte of them being sent.
#[test]
fn identical_content_is_synchronised_without_transferring_any() {
    let first = people::game(520);
    let (alex, sam, item) = two_with(&first);
    let second = people::patched(&first, 521);
    second.write_to(&alex.path("Game"));
    share(&alex, item, vec![friend(&sam)], "2.0", &[current(&sam, item)]);
    let newer = people::version(&sam, item, "2.0");
    // Sam's launcher has fetched the same files meanwhile.
    second.write_to(&sam.path("Game"));
    let mut events = alex.engine.subscribe();
    let shown = people::preview(&sam, item, newer.build);
    assert_eq!((shown.download_bytes, shown.reused_bytes), (0, shown.full_size));
    let summary = install(&sam, &shown);
    assert_eq!(summary.downloaded_bytes, 0);
    assert_eq!(current(&sam, item), newer.build);
    assert_folder(&sam.path("Game"), &second);
    sam.wait_status(item, &ItemStatus::Ready);
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(&event, Event::JobChanged(job) if job.kind == JobKind::Upload), "{event:?}");
    }
}

#[test]
fn chunks_come_from_several_devices_at_once() {
    let (alex, sam, eve) = (person("Alex"), person("Sam"), person("Eve"));
    let tree = Tree::new().file("big.pak", random_bytes(530, 6_000_000));
    let item = alex.add(&alex.folder("Game", &tree));
    befriend(&alex, &sam);
    befriend(&alex, &eve);
    befriend(&sam, &eve);
    share(&alex, item, vec![friend(&sam), friend(&eve)], "1.0", &[]);
    people::receive(&sam, "Game", &sam.path("Game"));
    share(&sam, item, vec![friend(&eve)], "1.0", &[]);
    // Slow enough for one alone to need several seconds.
    for test in [&alex, &sam] {
        let settings = udm_api::Settings { upload_limit: Some(2_000_000), ..test.engine.settings().unwrap() };
        test.engine.save_settings(settings).unwrap();
    }
    let build = offered(&eve, "Game").versions[0].build;
    eve.engine.link_shared_item(item, LinkTarget::NewFolder(eve.path("Game"))).unwrap();
    let shown = wait_for("both sources", || {
        let shown = people::preview(&eve, item, build);
        (shown.sources.len() == 2).then_some(shown)
    });
    let mut sent = [alex.engine.subscribe(), sam.engine.subscribe()];
    install(&eve, &shown);
    assert_folder(&eve.path("Game"), &tree);
    for (events, name) in sent.iter_mut().zip(["Alex", "Sam"]) {
        let mut most = 0;
        while let Ok(event) = events.try_recv() {
            if let Event::JobChanged(job) = event
                && let (JobKind::Upload, JobState::Running(live)) = (job.kind, &job.state)
            {
                most = most.max(live.progress.done_bytes);
            }
        }
        assert!(most > 500_000, "{name} sent only {most} bytes");
    }
}

#[test]
fn keeping_old_versions_is_a_choice_and_returning_to_one_needs_nobody() {
    let t = TestEngine::new();
    let id = t.add(&t.folder("App", &version(1)));
    t.engine.set_retention(id, RetentionPolicy::ListOnly).unwrap();
    let shown = preview(&t, from_patch(&t, "up", &version(1), &version(2)));
    assert!(!shown.keep_previous_default && shown.disk.kept_history > 0, "for whoever decides otherwise");
    install_with(&t, &shown, shown.keep_previous_default, udm_api::ConflictChoice::Stop);
    let gone = wait_for("its size", || {
        let version = info(&t, id, build(&version(1)));
        version.download_bytes.is_some().then_some(version)
    });
    assert_eq!((gone.availability, gone.kept_bytes), (Availability::Unavailable, 0));
    assert!(preview(&t, kept_version(id, &version(1))).unavailable_bytes > 0);

    t.engine.set_retention(id, RetentionPolicy::KeepPrevious).unwrap();
    let shown = preview(&t, from_patch(&t, "on", &version(2), &version(3)));
    assert!(shown.keep_previous_default && shown.disk.kept_history > 0, "what it costs is said before");
    assert!(install(&t, &shown).kept_previous);
    let stored = t.engine.storage_overview().unwrap().items[0].history_bytes;
    let told = shown.disk.kept_history;
    // Told before anything is compressed, and without the bookkeeping of the store.
    assert!(stored <= told + 16_384 && stored >= told / 2, "told {told}, took {stored}");
    assert!(!t.engine.settings().unwrap().sharing_enabled, "there is no network at all");
    let back = preview(&t, kept_version(id, &version(2)));
    assert_eq!((back.download_bytes, back.sources.len()), (0, 0));
    install(&t, &back);
    assert_folder(&t.path("App"), &version(2));
}

/// The add-on replaces a file that stays the same and adds one.
fn small_add_on() -> Tree {
    Tree::new().file("common.dat", random_bytes(540, 21_000)).file("mods/extra.dat", random_bytes(541, 9_000))
}

fn with_add_on(mut tree: Tree) -> Tree {
    tree.0.extend(small_add_on().0);
    tree
}

#[test]
fn a_profile_survives_an_update_of_the_version_under_it() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("add-on", &small_add_on())));
    let profile = t.engine.create_profile(id, "Mine", &[package]).unwrap();
    switch(&t, id, Some(profile));
    let shown = preview(&t, from_patch(&t, "up", &version(1), &version(2)));
    assert!(shown.dropped_packages.is_empty() && shown.conflicts.is_empty());
    install(&t, &shown);
    assert_folder(&t.path("App"), &with_add_on(version(2)));
    assert_eq!(current(&t, id), build(&version(2)), "the version is what the publisher made");
    let now = t.engine.profiles(id).unwrap().remove(0);
    assert!(now.is_active && now.packages[0].enabled && !now.needs_apply);
    t.wait_status(id, &ItemStatus::Ready);
    // The files behind it are those of the new version.
    switch(&t, id, None);
    assert_folder(&t.path("App"), &version(2));
}

#[test]
fn switching_an_add_on_on_and_off_leaves_no_trace() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    // Replaces, adds and removes.
    let copy = t.folder("copy", &with_add_on(one.clone()).without("levels/1.map"));
    let package = import(&t, id, "Copy", PackageSource::ModifiedCopy(copy.clone()));
    let profile = t.engine.create_profile(id, "Mine", &[package]).unwrap();
    fs::remove_dir_all(copy).unwrap();
    for _ in 0..2 {
        switch(&t, id, Some(profile));
        assert_folder(&t.path("App"), &with_add_on(one.clone()).without("levels/1.map"));
        switch(&t, id, None);
        assert_folder(&t.path("App"), &one);
    }
    t.done(t.engine.scan(id).unwrap());
    assert_eq!(current(&t, id), build(&one));
}

#[test]
fn an_incompatible_add_on_is_switched_off_and_reported() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let patched = Tree::new().file("app.exe", "patched for version 1");
    let package = import(&t, id, "Program", PackageSource::Folder(t.folder("add-on", &patched)));
    let profile = t.engine.create_profile(id, "Mine", &[package]).unwrap();
    switch(&t, id, Some(profile));
    let shown = preview(&t, from_patch(&t, "up", &version(1), &version(2)));
    assert_eq!(shown.dropped_packages, ["Program"], "before anything happens");
    install(&t, &shown);
    assert_folder(&t.path("App"), &version(2));
    let now = t.engine.profiles(id).unwrap().remove(0);
    assert!(!now.packages[0].enabled && now.packages[0].switched_off_by_update, "and afterwards");
    let info = t.engine.packages(id).unwrap().remove(0);
    let PackageFit::DoesNotFit { examples, .. } = info.fit else { panic!("{info:?}") };
    assert_eq!(examples[0].as_str(), "app.exe");
    // It is still there for the version it was made for.
    install(&t, &preview(&t, kept_version(id, &version(1))));
    t.engine.set_profile_packages(profile, vec![(package, true)]).unwrap();
    switch(&t, id, Some(profile));
    assert_folder(&t.path("App"), &version(1).file("app.exe", "patched for version 1"));
}

#[test]
fn an_add_on_with_protected_files_can_never_be_switched_on() {
    let t = TestEngine::new();
    let one = version(1).file("steam_api64.dll", "the original");
    let id = item(&t, &one);
    let changed = Tree::new().file("steam_api64.dll", "another one").file("harmless.txt", "text");
    let folder = t.folder("add-on", &changed);
    let package = import(&t, id, "Protected", PackageSource::Folder(folder.clone()));
    let exported = t.path("protected.udmaddon");
    t.done(t.engine.export_package(package, &exported).unwrap());
    changed.write_to(&t.path("App"));
    let from_changes = import(&t, id, "From changes", PackageSource::CurrentChanges);
    let from_file = import(&t, id, "From a file", PackageSource::File(exported));
    let empty = t.engine.create_profile(id, "Empty", &[]).unwrap();
    for package in [package, from_changes, from_file] {
        let info = t.engine.packages(id).unwrap().into_iter().find(|info| info.id == package).unwrap();
        assert!(matches!(info.fit, PackageFit::Protected { .. }), "{info:?}");
        let refused = t.engine.create_profile(id, "Mine", &[package]).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::ProtectedComponent);
        let refused = t.engine.set_profile_packages(empty, vec![(package, true)]).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::ProtectedComponent);
        // It may lie there, switched off.
        t.engine.set_profile_packages(empty, vec![(package, false)]).unwrap();
    }
    assert_eq!(t.engine.profiles(id).unwrap().len(), 1);
}

#[test]
fn a_crash_while_switching_costs_none_of_the_original_files() {
    for (action, is_on) in [(RecoveryAction::Restore, false), (RecoveryAction::Continue, true)] {
        let mut t = TestEngine::new();
        let one = version(1);
        let id = item(&t, &one);
        let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("add-on", &small_add_on())));
        let profile = t.engine.create_profile(id, "Mine", &[package]).unwrap();
        let shown = preview(&t, UpdateSource::Profile { item: id, profile: Some(profile) });
        t.crash_in(Phase::Installing);
        let job = t.engine.install(request(&shown, true, udm_api::ConflictChoice::Stop)).unwrap();
        assert!(matches!(t.finish(job), JobState::Failed(_)));
        t.reopen();
        t.wait_status(id, &ItemStatus::NeedsRecovery);
        let waiting = t.engine.interrupted_updates().unwrap().remove(0);
        t.done(t.engine.resolve_interrupted(waiting.id, action).unwrap());
        let expected = if is_on { with_add_on(one.clone()) } else { one.clone() };
        assert_folder(&t.path("App"), &expected);
        assert_eq!(t.item(id).active_profile.is_some(), is_on);
        if is_on {
            switch(&t, id, None);
        }
        assert_folder(&t.path("App"), &one);
        t.wait_status(id, &ItemStatus::Ready);
    }
}

/// Two people have different versions. Either can take the other's, and until
/// somebody decides nothing moves.
#[test]
fn the_user_chooses_the_direction_in_both_ways() {
    for sam_takes in [true, false] {
        let first = people::game(550);
        let (alex, sam, item) = two_with(&first);
        let (of_alex, of_sam) = (people::patched(&first, 551), first.clone().file("mods/a.pak", "Sam's"));
        of_alex.write_to(&alex.path("Game"));
        of_sam.write_to(&sam.path("Game"));
        share(&alex, item, vec![friend(&sam)], "Alex's", &[]);
        share(&sam, item, vec![friend(&alex)], "Sam's", &[]);
        let (for_sam, for_alex) = (people::version(&sam, item, "Alex's"), people::version(&alex, item, "Sam's"));
        assert_eq!(for_sam.relationship, Relationship::Unknown);
        assert_eq!(for_alex.relationship, Relationship::Unknown);
        assert_folder(&alex.path("Game"), &of_alex);
        assert_folder(&sam.path("Game"), &of_sam);
        let result = if sam_takes {
            people::install(&sam, item, for_sam.build);
            &of_alex
        } else {
            people::install(&alex, item, for_alex.build);
            &of_sam
        };
        assert_folder(&alex.path("Game"), if sam_takes { &of_alex } else { result });
        assert_folder(&sam.path("Game"), if sam_takes { result } else { &of_sam });
        assert_eq!(current(&alex, item), current(&sam, item));
    }
}
