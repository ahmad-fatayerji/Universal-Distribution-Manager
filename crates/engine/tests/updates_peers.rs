//! Updates whose data comes from other devices, between engines on this
//! computer, and versions that install themselves only when nothing about them
//! is for the user to decide.

#[path = "sharing/support.rs"]
#[allow(dead_code)]
mod people;
mod updates_support;

use std::fs;

use people::{befriend, friend, id_of, offered, person, receive, reopen_impatient, share};
use udm_api::{
    Backend, Channel, ConflictChoice, Event, EventReceiver, FollowMode, Following, JobKind, JobState, LinkTarget,
    PackageSource, PatchBase, RecoveryAction, Relationship, RetentionPolicy, UpdateSource,
};
use udm_core::testkit::{Tree, random_bytes};
use udm_core::{BuildId, CollectionId, ErrorKind, Phase};
use udm_engine::testing::{TestEngine, assert_folder, wait_for};
use updates_support::*;

/// Alex shares version 1 of "App", which Sam has installed.
fn shared() -> (TestEngine, TestEngine, CollectionId) {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let id = alex.add(&alex.folder("App", &version(1)));
    befriend(&alex, &sam);
    share(&alex, id, vec![friend(&sam)], "1", &[]);
    receive(&sam, "App", &sam.path("App"));
    sam.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    (alex, sam, id)
}

/// Alex changes the folder and shares that as the next version.
fn publish(alex: &TestEngine, sam: &TestEngine, id: CollectionId, tree: &Tree, name: &str, follows: &[BuildId]) {
    let folder = alex.path("App");
    fs::remove_dir_all(&folder).unwrap();
    fs::create_dir_all(&folder).unwrap();
    tree.write_to(&folder);
    share(alex, id, vec![friend(sam)], name, follows);
}

fn shut(alex: &TestEngine, sam: &TestEngine) {
    alex.engine.close();
    wait_for("Alex to be gone", || {
        (sam.engine.friends().unwrap()[0].presence == udm_api::Presence::Offline).then_some(())
    });
}

#[test]
fn what_was_downloaded_for_an_update_that_was_undone_is_not_downloaded_again() {
    let (alex, mut sam, id) = shared();
    publish(&alex, &sam, id, &version(2), "2", &[build(&version(1))]);
    // Its number may arrive a moment before what it follows.
    wait_for("the order of the versions", || {
        let newer = matches!(people::version(&sam, id, "2").relationship, Relationship::Newer(_));
        newer.then_some(())
    });
    let shown = preview(&sam, kept_version(id, &version(2)));
    assert!(matches!(shown.relationship, Relationship::Newer(_)));
    assert!(shown.download_bytes > 0 && shown.unavailable_bytes == 0);
    assert_eq!(shown.sources[0].name, "Alex");
    sam.crash_in(Phase::Installing);
    let job = sam.engine.install(request(&shown, true, ConflictChoice::Stop)).unwrap();
    assert!(matches!(sam.finish(job), JobState::Failed(_)));
    alex.engine.close();
    reopen_impatient(&mut sam);
    let waiting = sam.engine.interrupted_updates().unwrap().remove(0);
    sam.done(sam.engine.resolve_interrupted(waiting.id, RecoveryAction::Restore).unwrap());
    assert_folder(&sam.path("App"), &version(1));

    let again = preview(&sam, kept_version(id, &version(2)));
    assert_eq!((again.download_bytes, again.unavailable_bytes), (0, 0), "all of it is still here");
    assert_eq!(install(&sam, &again).downloaded_bytes, 0);
    assert_folder(&sam.path("App"), &version(2));
    install(&sam, &preview(&sam, kept_version(id, &version(1))));
    assert_folder(&sam.path("App"), &version(1));
}

/// The user agreed to an update without a download.
#[test]
fn a_retried_update_does_not_download_more_than_was_shown() {
    let (alex, sam, id) = shared();
    publish(&alex, &sam, id, &version(2), "2", &[build(&version(1))]);
    people::version(&sam, id, "2");
    install(&sam, &preview(&sam, kept_version(id, &version(2))));
    install(&sam, &preview(&sam, kept_version(id, &version(1))));
    let shown = preview(&sam, kept_version(id, &version(2)));
    assert_eq!((shown.download_bytes, shown.unavailable_bytes), (0, 0), "it is kept here");
    let held = fs::OpenOptions::new();
    let held = std::os::windows::fs::OpenOptionsExt::share_mode(held.clone().read(true), 0)
        .open(sam.path("App").join("app.exe"))
        .unwrap();
    let first = sam.engine.install(request(&shown, true, ConflictChoice::Stop)).unwrap();
    assert_eq!(failure(sam.finish(first)), ErrorKind::FileInUse);
    drop(held);
    sam.done(sam.engine.remove_kept_version(id, build(&version(2))).unwrap());
    let again = sam.engine.retry_job(first).unwrap();
    assert_eq!(failure(sam.finish(again)), ErrorKind::SourceChanged);
    assert_folder(&sam.path("App"), &version(1));
    let shown = preview(&sam, kept_version(id, &version(2)));
    assert!(shown.download_bytes > 0, "that would have been downloaded");
}

/// The patch file is gone, but somebody has the version. That helps with whole
/// blocks, while differences are only in the patch.
#[test]
fn an_interrupted_update_gets_what_it_lacks_from_another_device_if_that_can_have_it() {
    let (alex, mut sam, id) = shared();
    // One file is new altogether; the other one is changed in one place.
    let whole = version(1).file("app.exe", random_bytes(77, 12_000));
    for (number, next, helps) in [("2", &whole, true), ("3", &version(2), false)] {
        let from = Tree::read_from(&sam.path("App"));
        publish(&alex, &sam, id, next, number, &[build(&from)]);
        people::version(&sam, id, number);
        let shown = preview(&sam, from_patch(&sam, number, &from, next));
        assert_eq!((shown.download_bytes, shown.sources.len()), (0, 0), "the patch brings all of it");
        sam.crash_in(Phase::Rebuilding);
        let job = sam.engine.install(request(&shown, true, ConflictChoice::Stop)).unwrap();
        assert!(matches!(sam.finish(job), JobState::Failed(_)));
        fs::remove_file(sam.path(&format!("{number}.udmpatch"))).unwrap();
        sam.reopen();
        wait_for("Alex to be back", || {
            (sam.engine.friends().unwrap()[0].presence != udm_api::Presence::Offline).then_some(())
        });
        people::version(&sam, id, number);
        let waiting = wait_for("the question", || sam.engine.interrupted_updates().unwrap().pop());
        assert_eq!(waiting.can_continue, helps);
        let tried = sam.engine.resolve_interrupted(waiting.id, RecoveryAction::Continue).unwrap();
        if helps {
            sam.done(tried);
            assert_folder(&sam.path("App"), next);
            assert_eq!(current(&sam, id), build(next));
        } else {
            assert_eq!(failure(sam.finish(tried)), ErrorKind::MissingData);
            sam.done(sam.engine.resolve_interrupted(waiting.id, RecoveryAction::Restore).unwrap());
            assert_folder(&sam.path("App"), &from);
            assert_eq!(current(&sam, id), build(&from));
        }
    }
    install(&sam, &preview(&sam, kept_version(id, &version(1))));
    assert_folder(&sam.path("App"), &version(1));
}

#[test]
fn a_download_pauses_and_goes_on_and_reports_what_travelled() {
    let (alex, sam, id) = shared();
    let two = version(2).file("big.pak", random_bytes(70, 900_000));
    publish(&alex, &sam, id, &two, "2", &[build(&version(1))]);
    people::version(&sam, id, "2");
    let mut settings = sam.engine.settings().unwrap();
    settings.download_limit = Some(256 * 1024);
    sam.engine.save_settings(settings.clone()).unwrap();
    let shown = preview(&sam, kept_version(id, &two));
    let job = sam.engine.install(request(&shown, true, ConflictChoice::Stop)).unwrap();
    let progress = || {
        let state = sam.engine.jobs().unwrap().into_iter().find(|j| j.id == job).unwrap();
        assert_eq!(state.kind, JobKind::Download);
        match state.state {
            JobState::Running(live) if live.progress.phase == Phase::Downloading => (false, live.progress.done_bytes),
            JobState::Paused(live) => (true, live.progress.done_bytes),
            _ => (false, 0),
        }
    };
    wait_for("part of the download", || (progress().1 > 100_000).then_some(()));
    sam.engine.pause_job(job).unwrap();
    wait_for("the pause", || progress().0.then_some(()));
    // What was on its way still arrives, and then nothing more.
    let (paused, done) = wait_for("nothing to travel while it is paused", || {
        let before = progress();
        std::thread::sleep(std::time::Duration::from_millis(700));
        (progress() == before).then_some(before)
    });
    assert!(paused && done < shown.download_bytes, "{done}");
    assert_folder(&sam.path("App"), &version(1));
    settings.download_limit = None;
    sam.engine.save_settings(settings).unwrap();
    sam.engine.resume_job(job).unwrap();
    let udm_api::JobOutcome::Installed(done) = sam.done(job) else { panic!("not installed") };
    assert_eq!((done.downloaded_bytes, done.full_size), (shown.download_bytes, shown.full_size));
    assert!(done.kept_previous && done.downloaded_bytes >= 900_000);
    assert_folder(&sam.path("App"), &two);
}

fn told_about(events: &mut EventReceiver, build: BuildId) {
    wait_for("to be told", || {
        std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| matches!(&event, Event::VersionOffered { version, .. } if version.build == build))
            .then_some(())
    });
}

fn installs_by_itself(alex: &TestEngine, sam: &TestEngine, id: CollectionId) -> EventReceiver {
    let following = Following { publisher: id_of(alex), mode: FollowMode::Install };
    sam.engine.follow(id, following).unwrap();
    sam.engine.subscribe()
}

#[test]
fn a_version_does_not_install_itself_over_changed_files() {
    let (alex, sam, id) = shared();
    let mut events = installs_by_itself(&alex, &sam, id);
    fs::write(sam.path("App").join("app.exe"), "mine").unwrap();
    publish(&alex, &sam, id, &version(2), "2", &[build(&version(1))]);
    told_about(&mut events, build(&version(2)));
    assert_folder(&sam.path("App"), &version(1).file("app.exe", "mine"));
    assert_eq!(current(&sam, id), build(&version(1)));
}

#[test]
fn a_version_that_switches_off_an_add_on_does_not_install_itself() {
    let (alex, sam, id) = shared();
    let overlay = sam.folder("overlay", &Tree::new().file("app.exe", "modded"));
    let package = import(&sam, id, "Program", PackageSource::Folder(overlay));
    let with = sam.engine.create_profile(id, "Modded", &[package]).unwrap();
    switch(&sam, id, Some(with));
    let mut events = installs_by_itself(&alex, &sam, id);
    publish(&alex, &sam, id, &version(2), "2", &[build(&version(1))]);
    told_about(&mut events, build(&version(2)));
    assert_folder(&sam.path("App"), &version(1).file("app.exe", "modded"));
}

/// Nothing says that it is newer, so it could as well be a step back.
#[test]
fn a_version_of_unknown_age_does_not_install_itself() {
    let (alex, sam, id) = shared();
    let mut events = installs_by_itself(&alex, &sam, id);
    publish(&alex, &sam, id, &version(2), "other", &[]);
    told_about(&mut events, build(&version(2)));
    assert_folder(&sam.path("App"), &version(1));
    // The same with an order is installed, going past the one in between.
    publish(&alex, &sam, id, &version(3), "3", &[build(&version(2)), build(&version(1))]);
    people::installed(&sam, id, "3");
    assert_folder(&sam.path("App"), &version(3));
}

/// A signed release says the same in a patch file as it does from a device.
#[test]
fn a_patch_with_a_release_of_the_publisher_tells_its_name_and_order_without_a_network() {
    let (alex, mut sam, id) = shared();
    let two = version(2);
    sam.engine.close();
    publish(&alex, &sam, id, &two, "2.0", &[build(&version(1))]);
    let file = alex.path("signed.udmpatch");
    let base = PatchBase::KnownVersion { item: id, build: build(&version(1)) };
    create(&alex, alex.path("App"), base, &file);
    alex.engine.close();

    reopen_impatient(&mut sam);
    let info = sam.engine.inspect_patch(&file).unwrap();
    assert_eq!(
        (info.publisher.map(|publisher| (publisher.id, publisher.name)), info.label.as_deref()),
        (Some((id_of(&alex), "Alex".to_owned())), Some("V2.0"))
    );
    let shown = preview(&sam, UpdateSource::Patch { file, folder: sam.path("App") });
    assert!(matches!(shown.relationship, Relationship::Newer(_)), "{:?}", shown.relationship);
    assert_eq!(shown.to.title.as_deref(), Some("V2.0"));
    install(&sam, &shown);
    assert_folder(&sam.path("App"), &two);
    let now = people::current(&sam, id);
    assert_eq!((now.title.as_deref(), now.channel), (Some("V2.0"), Some(Channel::Stable)));
}

/// For somebody who does not know Alex, the same file proves nothing but who
/// signed it.
#[test]
fn a_release_of_a_stranger_orders_nothing() {
    let (alex, sam, id) = shared();
    publish(&alex, &sam, id, &version(2), "2.0", &[build(&version(1))]);
    let file = alex.path("signed.udmpatch");
    let base = PatchBase::KnownVersion { item: id, build: build(&version(1)) };
    create(&alex, alex.path("App"), base, &file);
    let eve = TestEngine::new();
    let own = item(&eve, &version(1));
    let shown = preview(&eve, UpdateSource::Patch { file, folder: eve.path("App") });
    assert_eq!(shown.relationship, Relationship::Unknown);
    install(&eve, &shown);
    assert_eq!(current(&eve, own), build(&version(2)));
    let known = eve.engine.versions(own).unwrap();
    assert!(known.iter().all(|version| version.channel.is_none()));
}

#[test]
fn a_shared_version_whose_only_source_is_gone_is_shown_as_not_available() {
    let (alex, mut sam) = (person("Alex"), person("Sam"));
    sam.config.network.as_mut().unwrap().stall_timeout = std::time::Duration::from_secs(2);
    sam.reopen();
    let id = alex.add(&alex.folder("App", &version(1)));
    befriend(&alex, &sam);
    share(&alex, id, vec![friend(&sam)], "1", &[]);
    let offer = offered(&sam, "App");
    sam.engine.link_shared_item(id, LinkTarget::NewFolder(sam.path("App"))).unwrap();
    let first = preview(&sam, UpdateSource::Version { item: id, build: offer.versions[0].build });
    assert_eq!(first.download_bytes, first.full_size);
    shut(&alex, &sam);
    let shown = preview(&sam, UpdateSource::Version { item: id, build: offer.versions[0].build });
    assert_eq!((shown.download_bytes, shown.unavailable_bytes), (shown.full_size, shown.full_size));
    assert!(!shown.can_install(true));
    let job = sam.engine.install(request(&first, false, ConflictChoice::Stop));
    let kind = match job {
        Ok(job) => failure(sam.finish(job)),
        Err(error) => error.kind(),
    };
    assert!(matches!(kind, ErrorKind::MissingData | ErrorKind::Network), "{kind:?}");
    assert!(sam.engine.interrupted_updates().unwrap().is_empty());
}
