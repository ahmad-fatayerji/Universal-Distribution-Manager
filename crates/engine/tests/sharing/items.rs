use udm_api::{
    Availability, Backend, Channel, ConflictChoice, ConnectionState, Event, FollowMode, Following, ImportPackage,
    InstallRequest, ItemStatus, JobKind, JobOutcome, JobState, LinkTarget, PackageSource, Presence, RetentionPolicy,
    ShareRequest, UpdateSource, VersionEdit,
};
use udm_core::testkit::{Tree, random_bytes};
use udm_core::{BuildId, ErrorKind, Relationship};
use udm_engine::testing::{assert_folder, wait_for};

use super::support::*;

#[test]
fn friends_pair_once_and_see_each_other() {
    let (alex, sam, eve) = (person("Alex"), person("Sam"), person("Eve"));
    assert_eq!(alex.engine.my_device().unwrap().connection, ConnectionState::Off);
    let invitation = alex.engine.create_invitation(None, udm_api::Role::Member).unwrap();
    assert!(alex.engine.settings().unwrap().sharing_enabled);
    assert_eq!(alex.engine.my_device().unwrap().connection, ConnectionState::LocalOnly);
    let info = sam.engine.inspect_invitation(&invitation.text).unwrap();
    assert_eq!((info.from.as_str(), info.from_device, info.is_expired), ("Alex", id_of(&alex), false));
    assert_eq!(sam.engine.my_device().unwrap().connection, ConnectionState::Off, "looking contacts nobody");

    sam.done(sam.engine.accept_invitation(&invitation.text).unwrap());
    for (test, name) in [(&alex, "Sam"), (&sam, "Alex")] {
        wait_for("a friend who is there", || {
            let friends = test.engine.friends().unwrap();
            (friends.len() == 1 && friends[0].name == name && friends[0].presence == Presence::Direct).then_some(())
        });
    }
    // An invitation makes one person a friend.
    let second = eve.engine.accept_invitation(&invitation.text).unwrap();
    let JobState::Failed(failure) = eve.finish(second) else { panic!("used twice") };
    assert_eq!(failure.kind, ErrorKind::Unauthorized);
    assert_eq!(alex.engine.friends().unwrap().len(), 1);
    assert!(eve.engine.friends().unwrap().is_empty());
    let own = alex.engine.accept_invitation(&invitation.text).unwrap_err();
    assert_eq!(own.kind(), ErrorKind::NotPossible);
}

#[test]
fn a_shared_version_is_received_updated_and_answered() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let first = game(10);
    let folder = alex.folder("Game", &first.clone().file("notes/secret.log", "private"));
    let item = alex.add(&folder);
    alex.done(alex.engine.set_exclusions(item, vec!["notes".into()]).unwrap());
    let private = alex.add(&alex.folder("Diary", &game(90)));
    befriend(&alex, &sam);

    let dialog = alex.engine.preview_share(item, None).unwrap();
    assert_eq!((dialog.changed_files, dialog.audiences.len()), (None, 1));
    assert!(dialog.shared_with.is_empty() && !dialog.uploads_allowed);
    share(&alex, item, vec![friend(&sam)], "1.0", &[]);
    let dialog = alex.engine.preview_share(item, None).unwrap();
    assert_eq!(dialog.shared_with.len(), 1, "who has it already");
    assert!(dialog.uploads_allowed);
    let shared = offered(&sam, "Game");
    assert_eq!(sam.engine.shared_items().unwrap().len(), 1, "what is not shared cannot be seen");
    assert_eq!(shared.collection, item);
    assert_eq!(shared.versions[0].title.as_deref(), Some("V1.0"));
    assert_eq!(shared.suggested_match, None);

    let target = sam.path("Game");
    sam.engine.link_shared_item(item, LinkTarget::NewFolder(target.clone())).unwrap();
    assert!(!target.exists(), "nothing is created before the first install");
    // Linking it is what makes Alex's releases of it count.
    assert_eq!(sam.engine.item(item).unwrap().versions[0].channel, Some(Channel::Stable));
    let version_1 = shared.versions[0].build;
    let summary = install(&sam, item, version_1);
    assert_eq!(summary.downloaded_bytes, summary.full_size);
    assert_folder(&target, &first);
    sam.wait_status(item, &ItemStatus::Ready);
    let again = preview(&sam, item, version_1);
    assert_eq!((again.download_bytes, again.relationship), (0, Relationship::Same));

    // A newer version: only what changed travels.
    let second = patched(&first, 910);
    second.write_to(&folder);
    share(&alex, item, vec![friend(&sam)], "1.1", &[version_1]);
    let update = version(&sam, item, "1.1");
    assert!(matches!(update.relationship, Relationship::Newer(_)));
    wait_for("the offer on the item", || {
        matches!(sam.item(item).status, ItemStatus::OtherVersionAvailable { .. }).then_some(())
    });
    let summary = install(&sam, item, update.build);
    assert!(summary.downloaded_bytes < summary.full_size / 2, "{summary:?}");
    assert_folder(&target, &second);

    // The other way round: Sam may not publish Alex's item, but can offer a
    // version of it, which Alex takes.
    let changed = second.clone().file("mods/extra.pak", random_bytes(33, 30_000));
    changed.write_to(&target);
    share(&sam, item, vec![friend(&alex)], "1.1 plus", &[update.build]);
    let theirs = version(&alex, item, "1.1 plus");
    assert_eq!(theirs.channel, None, "not a release");
    assert_eq!(theirs.peers[0].name, "Sam");
    install(&alex, item, theirs.build);
    assert_eq!(Tree::read_from(&folder).without("notes/secret.log"), changed);
    assert!(alex.engine.shared_items().unwrap().is_empty());
    assert_ne!(private, item);
}

#[test]
fn identical_folders_learn_each_others_names_and_dates_when_linked() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let content = game(30);
    let item = alex.add(&alex.folder("Game", &content));
    let mine = sam.add(&sam.folder("Game copy", &content));
    let build = current(&sam, mine).build;
    let said = VersionEdit { number: Some("V1.4.1".into()), ..VersionEdit::default() };
    sam.engine.edit_version(mine, build, said).unwrap();
    // Statements are ordered by the second they were made in; a later one by
    // Alex must not count as answered by Sam.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let known =
        VersionEdit { number: Some("V1.4.2".into()), release_date: Some(date(2024, 3, 5)), ..VersionEdit::default() };
    alex.engine.edit_version(item, current(&alex, item).build, known).unwrap();
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "V1.4.2", &[]);

    let shared = offered(&sam, "Game");
    assert_eq!(shared.suggested_match.as_deref(), Some(sam.path("Game copy").as_path()));
    sam.engine.link_shared_item(item, LinkTarget::ExistingFolder(sam.path("Game copy"))).unwrap();
    let joined = wait_for("the metadata", || {
        let detail = sam.engine.item(item).ok()?;
        let version = detail.versions.into_iter().find(|v| v.build == build)?;
        (version.dates.released.is_some() && !version.conflicts.is_empty() && !version.peers.is_empty())
            .then_some(version)
    });
    assert_eq!(joined.dates.released.unwrap().value, date(2024, 3, 5));
    assert!(joined.is_current);
    // Both names are kept, with who said them.
    let names: Vec<_> = joined.conflicts[0].options.iter().map(|option| option.contributor.as_str()).collect();
    assert!(names.contains(&"You") && names.contains(&"Alex"), "{names:?}");
    assert_eq!(sam.engine.library().unwrap().len(), 1);
    let same = preview(&sam, item, build);
    assert_eq!((same.download_bytes, same.relationship), (0, Relationship::Same));
    assert_folder(&sam.path("Game copy"), &content);
}

#[test]
fn removed_and_blocked_people_get_nothing() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let content = game(40);
    let folder = alex.folder("Game", &content);
    let item = alex.add(&folder);
    let other = sam.add(&sam.folder("Tools", &game(50)));
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1.0", &[]);
    share(&sam, other, vec![friend(&alex)], "2.0", &[]);
    let build = offered(&sam, "Game").versions[0].build;
    offered(&alex, "Tools");

    alex.engine.set_blocked(id_of(&sam), true).unwrap();
    assert!(alex.engine.shared_items().unwrap().is_empty());
    assert!(alex.engine.friends().unwrap()[0].blocked);
    wait_for("the offers to go", || sam.engine.shared_items().unwrap().is_empty().then_some(()));
    let gone = LinkTarget::NewFolder(sam.path("Game"));
    assert_eq!(sam.engine.link_shared_item(item, gone).unwrap_err().kind(), udm_api::ErrorKind::NotFound);
    assert!(sam.engine.preview_update(udm_api::UpdateSource::Version { item, build }).is_err());

    alex.engine.set_blocked(id_of(&sam), false).unwrap();
    wait_for("the offer again", || (!alex.engine.shared_items().unwrap().is_empty()).then_some(()));
    alex.engine.remove_friend(id_of(&sam)).unwrap();
    assert!(alex.engine.shared_items().unwrap().is_empty());
    assert!(alex.engine.friends().unwrap().is_empty());
    assert!(alex.engine.item(item).unwrap().shared_with.is_empty());
}

#[test]
fn local_changes_are_never_offered() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let folder = alex.folder("Game", &game(60));
    let item = alex.add(&folder);
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1.0", &[]);
    let shared = offered(&sam, "Game");

    std::fs::write(folder.join("data/sound.pak"), random_bytes(61, 60_000)).unwrap();
    alex.done(alex.engine.check_files(item).unwrap());
    // The version is not complete here any more, so it is withdrawn, and the
    // edited state never appears.
    wait_for("the offer to go", || {
        let listed = sam.engine.shared_items().unwrap();
        assert!(listed.iter().flat_map(|i| &i.versions).all(|v| v.build == shared.versions[0].build));
        listed.is_empty().then_some(())
    });
}

#[test]
fn a_follower_is_told_or_updated_and_notices_when_the_publisher_leaves() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let first = game(70);
    let folder = alex.folder("Game", &first);
    let item = alex.add(&folder);
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1", &[]);
    let target = sam.path("Game");
    receive(&sam, "Game", &target);
    let version_1 = current(&sam, item).build;

    let publisher = id_of(&alex);
    sam.engine.follow(item, Following { publisher, mode: FollowMode::Notify }).unwrap();
    let mut events = sam.engine.subscribe();
    let second = patched(&first, 700);
    second.write_to(&folder);
    share(&alex, item, vec![friend(&sam)], "2", &[version_1]);
    wait_for("to be told", || {
        std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| matches!(&event, Event::VersionOffered { from, .. } if from == "Alex"))
            .then_some(())
    });
    assert_folder(&target, &first);

    sam.engine.follow(item, Following { publisher, mode: FollowMode::Install }).unwrap();
    let version_2 = version(&sam, item, "2").build;
    let third = patched(&second, 701);
    third.write_to(&folder);
    share(&alex, item, vec![friend(&sam)], "3", &[version_2]);
    installed(&sam, item, "3");
    assert_folder(&target, &third);

    alex.engine.close();
    wait_for("the publisher to be gone", || {
        (sam.engine.friends().unwrap()[0].presence == Presence::Offline).then_some(())
    });
    let gone = wait_for("the version that is not kept", || {
        let detail = sam.engine.item(item).unwrap();
        detail.versions.into_iter().find(|v| v.build == version_1 && v.availability == Availability::Unavailable)
    });
    assert!(!gone.is_current);
}

#[test]
fn a_download_goes_on_where_it_stopped_and_shows_as_upload() {
    let (alex, mut sam) = (person("Alex"), person("Sam"));
    let content = Tree::new().file("big.pak", random_bytes(80, 900_000));
    let item = alex.add(&alex.folder("Big", &content));
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1", &[]);
    let shared = offered(&sam, "Big");
    let target = sam.path("Big");
    sam.engine.link_shared_item(item, LinkTarget::NewFolder(target.clone())).unwrap();
    let mut settings = sam.engine.settings().unwrap();
    // Fourteen seconds for all of it, so that there is time to stop it.
    settings.download_limit = Some(64 * 1024);
    sam.engine.save_settings(settings.clone()).unwrap();

    let build = shared.versions[0].build;
    let made = preview(&sam, item, build);
    assert_eq!(made.download_bytes, 900_000);
    let request =
        udm_api::InstallRequest { preview: made.id, keep_previous: false, conflicts: udm_api::ConflictChoice::Stop };
    // It is read ahead of what the other side has and shows only as long as that
    // takes, which can be over once somebody looks at the jobs.
    let mut events = alex.engine.subscribe();
    let job = sam.engine.install(request).unwrap();
    wait_for("part of the download", || {
        let jobs = sam.engine.jobs().unwrap();
        let state = jobs.into_iter().find(|j| j.id == job)?.state;
        matches!(state, JobState::Running(live) if live.progress.done_bytes > 200_000).then_some(())
    });
    wait_for("the upload to show", || {
        std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| matches!(&event, Event::JobChanged(j) if j.kind == JobKind::Upload && j.state.is_active()))
            .then_some(())
    });
    sam.engine.cancel_job(job).unwrap();
    assert!(matches!(sam.finish(job), JobState::Cancelled));
    wait_for("the upload to disappear", || {
        alex.engine.jobs().unwrap().iter().all(|j| j.kind != JobKind::Upload).then_some(())
    });

    sam.reopen();
    settings.download_limit = None;
    sam.engine.save_settings(settings).unwrap();
    let summary = install(&sam, item, build);
    assert!(summary.downloaded_bytes < 800_000, "{summary:?}");
    assert_folder(&target, &content);
}

#[test]
fn a_first_install_that_is_undone_leaves_no_folder_behind() {
    let (alex, mut sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(85)));
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1", &[]);
    let build = offered(&sam, "Game").versions[0].build;
    let target = sam.path("deep").join("er").join("Game");
    sam.engine.link_shared_item(item, LinkTarget::NewFolder(target.clone())).unwrap();
    let made = preview(&sam, item, build);
    assert!(made.from.is_none(), "a folder that is not there holds no version");

    sam.crash_in(udm_core::Phase::Rebuilding);
    let request =
        udm_api::InstallRequest { preview: made.id, keep_previous: false, conflicts: udm_api::ConflictChoice::Stop };
    let job = sam.engine.install(request).unwrap();
    assert!(matches!(sam.finish(job), JobState::Failed(_)));
    assert!(target.is_dir(), "the crash left it");
    sam.reopen();
    let waiting = wait_for("the update to be listed", || sam.engine.interrupted_updates().unwrap().pop());
    let restore = sam.engine.resolve_interrupted(waiting.id, udm_api::RecoveryAction::Restore).unwrap();
    sam.done(restore);
    assert!(!sam.path("deep").exists(), "nothing of the folders it made is left");
}

#[test]
fn sharing_needs_somebody_and_consent() {
    let alex = person("Alex");
    let item = alex.add(&alex.folder("Game", &game(95)));
    let request = ShareRequest {
        item,
        audience: Vec::new(),
        version: VersionEdit::default(),
        follows: Vec::new(),
        channel: Channel::Stable,
        allow_uploads: true,
    };
    assert_eq!(alex.engine.share(request).unwrap_err().kind(), ErrorKind::NotPossible);
    assert!(!alex.engine.settings().unwrap().sharing_enabled);
}

#[test]
fn an_add_on_stays_with_whoever_added_it() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let content = game(130);
    let folder = alex.folder("Game", &content);
    let item = alex.add(&folder);
    let overlay = Tree::new().file("mods/extra.dat", random_bytes(131, 20_000));
    let request = ImportPackage {
        item,
        name: "Extra".into(),
        from: PackageSource::Folder(alex.folder("overlay", &overlay)),
        leave_out: Vec::new(),
    };
    let JobOutcome::PackageImported(package) = alex.done(alex.engine.import_package(request).unwrap()) else {
        panic!("no add-on")
    };
    let profile = alex.engine.create_profile(item, "Modded", &[package]).unwrap();
    let source = UpdateSource::Profile { item, profile: Some(profile) };
    let JobOutcome::Preview(made) = alex.done(alex.engine.preview_update(source).unwrap()) else {
        panic!("no preview")
    };
    let apply = InstallRequest { preview: made.id, keep_previous: false, conflicts: ConflictChoice::Stop };
    alex.done(alex.engine.install(apply).unwrap());
    assert!(folder.join("mods/extra.dat").exists());

    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1", &[]);
    let target = sam.path("Game");
    receive(&sam, "Game", &target);
    assert_folder(&target, &content);
}

/// What is offered is what can be sent: not a version of which the game has
/// written over a file, and not a file of an add-on, however often add-ons are
/// switched meanwhile.
#[test]
fn a_folder_that_was_played_in_is_offered_again_only_when_it_is_whole() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    // A version without saves is kept beside the one with them.
    let before = game(140);
    let content = before.clone().file("users/save.dat", "level 1");
    let folder = alex.folder("Game", &before);
    let item = alex.add(&folder);
    alex.engine.set_retention(item, RetentionPolicy::KeepAll).unwrap();
    let kept = current(&alex, item).build;
    content.write_to(&folder);
    alex.done(alex.engine.scan(item).unwrap());
    let whole = current(&alex, item).build;
    install(&alex, item, kept);
    install(&alex, item, whole);
    let overlay = Tree::new().file("game.exe", random_bytes(145, 30_000)).file("mods/extra.dat", "extra");
    let request = ImportPackage {
        item,
        name: "Extra".into(),
        from: PackageSource::Folder(alex.folder("overlay", &overlay)),
        leave_out: Vec::new(),
    };
    let JobOutcome::PackageImported(package) = alex.done(alex.engine.import_package(request).unwrap()) else {
        panic!("no add-on")
    };
    let profile = alex.engine.create_profile(item, "Modded", &[package]).unwrap();
    switch(&alex, UpdateSource::Profile { item, profile: Some(profile) });
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1", &[]);
    let offers = |wanted: &[BuildId]| {
        wait_for("the right offers", || {
            let items = sam.engine.shared_items().unwrap();
            let versions = items.iter().flat_map(|item| &item.versions).filter(|version| !version.peers.is_empty());
            let builds: Vec<BuildId> = versions.map(|version| version.build).collect();
            (builds.len() == wanted.len() && wanted.iter().all(|build| builds.contains(build))).then_some(())
        });
    };
    offers(&[kept, whole]);

    // Its save is not kept anywhere.
    std::fs::write(folder.join("users/save.dat"), "level 7").unwrap();
    for profile in [None, Some(profile), None, Some(profile)] {
        switch(&alex, UpdateSource::Profile { item, profile });
        offers(&[kept]);
    }
    // As it was. The original of the program is stored.
    std::fs::write(folder.join("users/save.dat"), "level 1").unwrap();
    alex.done(alex.engine.check_files(item).unwrap());
    offers(&[kept, whole]);
    let target = sam.path("Game");
    sam.engine.link_shared_item(item, LinkTarget::NewFolder(target.clone())).unwrap();
    install(&sam, item, whole);
    assert_folder(&target, &content);
}

#[test]
fn everyone_who_has_blocks_of_a_version_is_a_source_for_it() {
    let (alex, sam, eve) = (person("Alex"), person("Sam"), person("Eve"));
    let first = game(140);
    let folder = alex.folder("Game", &first);
    let item = alex.add(&folder);
    befriend(&alex, &sam);
    befriend(&alex, &eve);
    befriend(&sam, &eve);
    share(&alex, item, vec![friend(&sam), friend(&eve)], "1", &[]);
    receive(&sam, "Game", &sam.path("Game"));
    share(&sam, item, vec![friend(&eve)], "1", &[]);
    let second = patched(&first, 950);
    second.write_to(&folder);
    let version_1 = current(&sam, item).build;
    share(&alex, item, vec![friend(&sam), friend(&eve)], "2", &[version_1]);

    // Eve takes the newer version; Sam only has the older one, whose blocks
    // count all the same.
    offered(&eve, "Game");
    let target = eve.path("Game");
    eve.engine.link_shared_item(item, LinkTarget::NewFolder(target.clone())).unwrap();
    let newer = version(&eve, item, "2");
    let made = wait_for("both sources", || {
        let made = preview(&eve, item, newer.build);
        (made.sources.len() == 2 && made.sources.iter().all(|peer| peer.presence != Presence::Offline)).then_some(made)
    });
    let names: Vec<_> = made.sources.iter().map(|peer| peer.name.as_str()).collect();
    assert_eq!(names, ["Alex", "Sam"]);
    install(&eve, item, newer.build);
    assert_folder(&target, &second);
}

#[test]
#[ignore = "a measurement; run with --release -- --ignored --nocapture"]
fn how_fast_one_device_serves_another() {
    const SIZE: usize = 512 << 20;
    let (alex, sam) = (person("Alex"), person("Sam"));
    // The block size people have, not the small one of the tests.
    let block_kib = udm_api::Settings::default().block_kib;
    let settings = udm_api::Settings { block_kib, ..alex.engine.settings().unwrap() };
    alex.engine.save_settings(settings).unwrap();
    let content = Tree::new().file("big.pak", random_bytes(200, SIZE));
    let item = alex.add(&alex.folder("Big", &content));
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1", &[]);
    let shared = offered(&sam, "Big");
    sam.engine.link_shared_item(item, LinkTarget::NewFolder(sam.path("Big"))).unwrap();
    let made = preview(&sam, item, shared.versions[0].build);
    let request = InstallRequest { preview: made.id, keep_previous: false, conflicts: ConflictChoice::Stop };
    let started = std::time::Instant::now();
    sam.done(sam.engine.install(request).unwrap());
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "{} MiB downloaded and installed in {seconds:.2} s: {:.0} MiB/s",
        SIZE >> 20,
        (SIZE >> 20) as f64 / seconds
    );
}
