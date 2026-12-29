//! Changes while others are connected, corrections, and what the share dialog
//! knows about them.

use udm_api::{
    Backend, Channel, ConflictChoice, CreatePatch, ErrorKind, InstallRequest, JobState, LinkTarget, PatchBase,
    PatchTarget, Preset, RetentionPolicy, ShareRequest, UpdateSource, VersionEdit,
};
use udm_core::testkit::{Tree, random_bytes};
use udm_core::{BuildId, Confidence};
use udm_engine::testing::{assert_folder, wait_for};

use super::support::*;

#[test]
fn a_new_name_reaches_everybody_every_time() {
    let (alex, sam, eve) = (person("Alex"), person("Sam"), person("Eve"));
    let item = alex.add(&alex.folder("Game", &game(300)));
    befriend(&alex, &sam);
    befriend(&alex, &eve);
    share(&alex, item, vec![friend(&sam), friend(&eve)], "1", &[]);
    let build = current(&alex, item).build;
    offered(&sam, "Game");
    offered(&eve, "Game");
    for round in 0..4 {
        let name = format!("Game {round}");
        alex.engine.rename_item(item, &name).unwrap();
        let edit = VersionEdit { number: Some(format!("1.{round}")), ..VersionEdit::default() };
        alex.engine.edit_version(item, build, edit).unwrap();
        for test in [&sam, &eve] {
            wait_for("the new names", || {
                let shared = test.engine.shared_items().unwrap();
                let version = &shared.first()?.versions[0];
                let number = version.number.as_ref()?.value.clone();
                (shared[0].name == name && number == format!("1.{round}")).then_some(())
            });
        }
    }
}

#[test]
fn sharing_the_same_version_again_corrects_what_was_said_about_it() {
    let (alex, sam, eve) = (person("Alex"), person("Sam"), person("Eve"));
    let item = alex.add(&alex.folder("Game", &game(310)));
    befriend(&alex, &sam);
    befriend(&alex, &eve);
    let request = |number: &str, notes: &str, channel| ShareRequest {
        item,
        audience: vec![friend(&sam)],
        version: VersionEdit {
            number: Some(number.into()),
            notes: Some(notes.into()),
            release_date: Some(date(2024, 3, 5)),
            ..VersionEdit::default()
        },
        follows: Vec::new(),
        channel,
        allow_uploads: true,
    };
    alex.done(alex.engine.share(request("1.0", "First", Channel::Stable)).unwrap());
    let target = sam.path("Game");
    receive(&sam, "Game", &target);
    let received = current(&sam, item);
    assert_eq!(received.dates.released.as_ref().map(|d| d.value), Some(date(2024, 3, 5)));
    let shared = received.dates.shared.expect("when it was shared");
    assert_eq!(Some(shared), current(&alex, item).dates.shared);

    // Without notes this time, and for one more person.
    let mut again = request("1.0.1", "", Channel::Development);
    again.audience.push(friend(&eve));
    alex.done(alex.engine.share(again).unwrap());
    let corrected = wait_for("the correction", || {
        let version = current(&sam, item);
        // What Alex said besides the release follows a moment later.
        let done = version.number.as_ref()?.value == "1.0.1" && version.conflicts.is_empty() && version.notes.is_none();
        done.then_some(version)
    });
    assert_eq!(corrected.channel, Some(Channel::Development));
    assert_eq!(corrected.dates.shared, Some(shared), "it was shared then, corrected later");
    assert_eq!(offered(&eve, "Game").versions[0].number.as_ref().unwrap().value, "1.0.1");
}

#[test]
fn the_dialog_knows_what_came_before_and_only_guesses_the_date() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let first = game(320);
    let folder = alex.folder("Game", &first);
    let item = alex.add(&folder);
    befriend(&alex, &sam);
    let version_1 = current(&alex, item).build;
    assert_eq!(alex.engine.preview_share(item, None).unwrap().suggested_predecessor, None);

    // A launcher updates the folder, which this app only sees happen.
    let second = patched(&first, 961);
    second.write_to(&folder);
    alex.done(alex.engine.scan(item).unwrap());
    let dialog = alex.engine.preview_share(item, None).unwrap();
    assert_eq!(dialog.suggested_predecessor.map(|before| before.version.build), Some(version_1));
    let guess = dialog.suggested_date.expect("the files have dates");
    assert_eq!(guess.confidence, Confidence::Estimate);
    share(&alex, item, vec![friend(&sam)], "2", &[version_1]);
    let received = offered(&sam, "Game").versions[0].clone();
    assert!(received.dates.released.is_none(), "a guess is not passed on: {:?}", received.dates);

    let version_2 = current(&alex, item).build;
    let third = second.clone().file("mods/new.pak", random_bytes(322, 5_000)).without("game.exe");
    std::fs::remove_file(folder.join("game.exe")).unwrap();
    third.write_to(&folder);
    alex.done(alex.engine.scan(item).unwrap());
    let dialog = alex.engine.preview_share(item, None).unwrap();
    assert_eq!(dialog.suggested_predecessor.map(|before| before.version.build), Some(version_2));
    assert_eq!((dialog.changed_files, dialog.changed_bytes), (Some(2), Some(5_000)));

    let version = VersionEdit { release_date: Some(date(2999, 1, 1)), ..VersionEdit::default() };
    let request = ShareRequest {
        item,
        audience: vec![friend(&sam)],
        version,
        follows: Vec::new(),
        channel: Channel::Stable,
        allow_uploads: true,
    };
    assert_eq!(alex.engine.share(request).unwrap_err().kind(), ErrorKind::NotPossible);
}

#[test]
fn a_download_uses_whoever_is_there_and_ends_when_the_publisher_returns() {
    let (mut alex, sam, mut eve) = (person("Alex"), person("Sam"), person("Eve"));
    let first = game(330);
    let folder = alex.folder("Game", &first);
    let item = alex.add(&folder);
    befriend(&alex, &sam);
    befriend(&alex, &eve);
    befriend(&sam, &eve);
    share(&alex, item, vec![friend(&sam), friend(&eve)], "1", &[]);
    receive(&sam, "Game", &sam.path("Game"));
    share(&sam, item, vec![friend(&eve)], "1", &[]);
    let version_1 = current(&sam, item).build;
    let second = patched(&first, 962);
    second.write_to(&folder);
    share(&alex, item, vec![friend(&sam), friend(&eve)], "2", &[version_1]);
    let target = eve.path("Game");
    offered(&eve, "Game");
    eve.engine.link_shared_item(item, LinkTarget::NewFolder(target.clone())).unwrap();
    let wanted = version(&eve, item, "2").build;
    preview(&eve, item, wanted);

    // Only Sam is there, who has another version.
    alex.engine.close();
    let made = preview(&eve, item, wanted);
    assert_eq!(made.download_bytes, 220_000);
    let request = |preview| InstallRequest { preview, keep_previous: false, conflicts: ConflictChoice::Stop };
    let job = eve.engine.install(request(made.id)).unwrap();
    wait_for("all that Sam has", || {
        let job = eve.engine.jobs().unwrap().into_iter().find(|found| found.id == job)?;
        assert!(job.state.is_active(), "{job:?}");
        let JobState::Running(live) = job.state else { return None };
        (live.progress.done_bytes == 160_000).then_some(())
    });
    reopen_impatient(&mut eve);
    let made = preview(&eve, item, wanted);
    let JobState::Failed(failure) = eve.finish(eve.engine.install(request(made.id)).unwrap()) else {
        panic!("from nowhere")
    };
    assert_eq!(failure.kind, ErrorKind::MissingData);
    assert!(!target.join("game.exe").exists(), "nothing is installed by halves");

    alex.reopen();
    reopen_patient(&mut eve);
    wait_for("the publisher", || {
        let made = preview(&eve, item, wanted);
        made.sources.iter().any(|p| p.name == "Alex" && p.presence == udm_api::Presence::Direct).then_some(())
    });
    let summary = install(&eve, item, wanted);
    assert!(summary.downloaded_bytes <= 70_000, "the rest came from Sam: {summary:?}");
    assert_folder(&target, &second);
}

#[test]
fn nothing_of_a_removed_friend_can_be_downloaded_any_more() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(340)));
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1", &[]);
    let build = offered(&sam, "Game").versions[0].build;
    let target = sam.path("Game");
    sam.engine.link_shared_item(item, LinkTarget::NewFolder(target.clone())).unwrap();
    alex.engine.remove_friend(id_of(&sam)).unwrap();
    // Sam's app finds out as soon as it asks for anything.
    wait_for("the offers to go", || {
        sam.engine.item(item).unwrap().versions.iter().all(|version| version.peers.is_empty()).then_some(())
    });
    let job = sam.engine.preview_update(UpdateSource::Version { item, build }).unwrap();
    if let JobState::Completed(udm_api::JobOutcome::Preview(made)) = sam.finish(job) {
        assert!(made.sources.is_empty());
        let request = InstallRequest { preview: made.id, keep_previous: false, conflicts: ConflictChoice::Stop };
        let JobState::Failed(failure) = sam.finish(sam.engine.install(request).unwrap()) else { panic!("installed") };
        assert_eq!(failure.kind, ErrorKind::MissingData);
    }
    assert!(!target.exists());
}

#[test]
fn an_item_removed_from_the_library_is_on_offer_again() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(350)));
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1", &[]);
    let target = sam.path("Game");
    receive(&sam, "Game", &target);
    sam.engine.remove_item(item).unwrap();
    assert_eq!(offered(&sam, "Game").collection, item);
    assert_eq!(Tree::read_from(&target), game(350));
}

/// Friends see which versions can be had, also those that are only kept, and no
/// longer when they are gone.
#[test]
fn kept_versions_are_offered_until_they_are_cleaned_up() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let first = game(630);
    let item = alex.add(&alex.folder("Game", &first));
    let first_build = current(&alex, item).build;
    alex.engine.set_retention(item, RetentionPolicy::KeepAll).unwrap();
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1", &[]);
    offered(&sam, "Game");
    let offers = || {
        let versions = sam.engine.shared_items().unwrap().remove(0).versions.into_iter();
        let mut builds: Vec<_> = versions.filter(|v| !v.peers.is_empty()).map(|v| v.build).collect();
        builds.sort_unstable();
        builds
    };
    let sorted = |mut builds: Vec<BuildId>| {
        builds.sort_unstable();
        builds
    };
    // Another file comes in, so that nothing of the first version is lost.
    let second = first.clone().file("new.pak", random_bytes(631, 50_000));
    second.write_to(&alex.path("Game"));
    alex.done(alex.engine.scan(item).unwrap());
    let second_build = current(&alex, item).build;
    install(&alex, item, first_build);
    wait_for("both versions", || (offers() == sorted(vec![first_build, second_build])).then_some(()));

    alex.engine.set_retention(item, RetentionPolicy::ListOnly).unwrap();
    let shown = alex.engine.preview_cleanup(Some(item)).unwrap();
    assert_eq!(shown.removed_versions.len(), 1);
    alex.done(alex.engine.clean_up(Some(item)).unwrap());
    wait_for("the installed version alone", || (offers() == [first_build]).then_some(()));
}

/// Whoever follows a publisher fetches a new version the moment it is offered,
/// which is right after the publisher's own folder changed.
#[test]
fn a_version_can_be_fetched_as_soon_as_it_is_offered() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let first = game(620);
    let item = alex.add(&alex.folder("Game", &first));
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "0", &[]);
    receive(&sam, "Game", &sam.path("Game"));
    let start = current(&alex, item).build;
    alex.engine.set_retention(item, RetentionPolicy::KeepAll).unwrap();
    let mut next = first;
    for round in 1..=12u64 {
        next = next.file(&format!("new{round}.pak"), random_bytes(700 + round, 300_000));
        next.write_to(&alex.path("Game"));
        alex.done(alex.engine.scan(item).unwrap());
        let build = current(&alex, item).build;
        // Away from it and back: its blocks go to the store and out again.
        install(&alex, item, start);
        install(&alex, item, build);
        share(&alex, item, vec![friend(&sam)], &round.to_string(), &[]);
        let offer = version(&sam, item, &round.to_string());
        install(&sam, item, offer.build);
        assert_folder(&sam.path("Game"), &next);
    }
}

/// The signature of a release outranks what anybody writes into a patch, so the
/// two must not contradict each other.
#[test]
fn what_is_typed_for_a_patch_reaches_whoever_gets_it_also_after_a_release() {
    let (alex, sam, stranger) = (person("Alex"), person("Sam"), person("Eve"));
    let (first, second) = (game(330), patched(&game(330), 331));
    let old = stranger.folder("Game", &first);
    let item = alex.add(&alex.folder("Game", &second));
    befriend(&alex, &sam);
    let build = current(&alex, item).build;
    let share = |name: &str| {
        let version =
            VersionEdit { name: Some(name.into()), notes: Some("What Sam reads".into()), ..VersionEdit::default() };
        let audience = vec![friend(&sam)];
        let (follows, channel) = (Vec::new(), Channel::Stable);
        let request = ShareRequest { item, audience, version, follows, channel, allow_uploads: true };
        alex.done(alex.engine.share(request).unwrap());
    };
    share("Beta");
    share("Season 3");
    let base = alex.folder("Old", &first);
    // What a stranger sees, and whether the patch is signed.
    let made = |name: &str, label: Option<&str>, notes: &str| {
        let output = alex.path(name);
        let request = CreatePatch {
            new: PatchTarget::KnownVersion { item, build },
            base: PatchBase::OldFolder(base.clone()),
            output: output.clone(),
            preset: Preset::Fast,
            label: label.map(str::to_owned),
            notes: notes.into(),
        };
        alex.done(alex.engine.create_patch(request).unwrap());
        let signed = alex.engine.inspect_patch(&output).unwrap().publisher.is_some();
        let source = UpdateSource::Patch { file: output, folder: old.clone() };
        match stranger.done(stranger.engine.preview_update(source).unwrap()) {
            udm_api::JobOutcome::Preview(shown) => (shown.to.title.unwrap(), shown.notes.unwrap(), signed),
            other => panic!("{other:?}"),
        }
    };
    let said = |title: &str, notes: &str, signed| (title.to_owned(), notes.to_owned(), signed);
    assert_eq!(made("1.udmpatch", None, ""), said("Season 3", "What Sam reads", true), "the newest release");
    assert_eq!(made("2.udmpatch", Some("Season 3"), ""), said("Season 3", "What Sam reads", true));
    assert_eq!(made("3.udmpatch", Some("For Eve"), "").0, "For Eve");
    assert_eq!(made("4.udmpatch", None, "New maps"), said("Season 3", "New maps", false));
}
