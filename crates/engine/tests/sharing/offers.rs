//! Offers and their answers, what friends have installed, and who is being sent
//! what.

use std::fs;
use std::path::Path;
use std::time::Duration;

use udm_api::{
    Audience, Backend, ConflictChoice, Event, IncomingOffer, IncomingState, InstallRequest, JobKind, JobState,
    LinkTarget, OfferAnswer, OfferRequest, OfferState, OfferedFolder, PatchBase, PatchTarget, RelationChoice,
    RetentionPolicy, Role, Settings, VersionEdit, VersionInfo,
};
use udm_core::testkit::{Tree, random_bytes};
use udm_core::version::{RelationBasis, Relationship};
use udm_core::{BuildId, CollectionId, ErrorKind, JobId, OfferId};
use udm_engine::testing::{TestEngine, assert_folder, wait_for};

use super::support::*;

fn request(item: CollectionId, build: BuildId, audience: Vec<Audience>) -> OfferRequest {
    OfferRequest { item, build, audience, invitation: None, follows: Vec::new(), text: None, allow_uploads: true }
}

/// Offers what the item holds now.
#[track_caller]
fn offer(test: &TestEngine, item: CollectionId, audience: Vec<Audience>) -> OfferId {
    let build = current(test, item).build;
    test.engine.offer(request(item, build, audience)).unwrap()
}

#[track_caller]
fn incoming(test: &TestEngine) -> IncomingOffer {
    wait_for("an incoming offer", || test.engine.incoming_offers().unwrap().into_iter().next())
}

#[track_caller]
fn no_incoming(test: &TestEngine) {
    wait_for("the offer to be gone", || test.engine.incoming_offers().unwrap().is_empty().then_some(()));
}

fn state_of(test: &TestEngine, offer: OfferId, person: &TestEngine) -> Option<OfferState> {
    let person = id_of(person);
    let offer = test.engine.offers().unwrap().into_iter().find(|found| found.id == offer)?;
    offer.people.into_iter().find(|to| to.who.id == person).map(|to| to.state)
}

#[track_caller]
fn wait_state(test: &TestEngine, offer: OfferId, person: &TestEngine, wanted: OfferState) {
    wait_for(&format!("the state {wanted:?}"), || (state_of(test, offer, person) == Some(wanted)).then_some(()));
}

fn limit_download(test: &TestEngine, limit: Option<u64>) {
    let settings = test.engine.settings().unwrap();
    test.engine.save_settings(Settings { download_limit: limit, ..settings }).unwrap();
}

/// Starts installing without waiting.
#[track_caller]
fn start_install(test: &TestEngine, item: CollectionId, build: BuildId) -> JobId {
    let made = preview(test, item, build);
    let request = InstallRequest { preview: made.id, keep_previous: false, conflicts: ConflictChoice::Stop };
    test.engine.install(request).unwrap()
}

/// Takes the offered item into a new folder.
#[track_caller]
fn link(test: &TestEngine, offer: &IncomingOffer, folder: &Path) {
    assert_eq!(offer.folder, OfferedFolder::NotHere);
    test.engine.link_shared_item(offer.item, LinkTarget::NewFolder(folder.to_owned())).unwrap();
}

/// Alex with a folder "Game", and Sam, who is a friend.
fn two(seed: u64) -> (TestEngine, TestEngine, CollectionId) {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(seed)));
    befriend(&alex, &sam);
    (alex, sam, item)
}

fn record_change(test: &TestEngine, item: CollectionId, folder: &str, tree: &Tree) -> BuildId {
    tree.write_to(&test.path(folder));
    test.done(test.engine.scan(item).unwrap());
    current(test, item).build
}

#[test]
fn an_offer_reaches_a_friend_and_its_sender_sees_what_becomes_of_it() {
    let (alex, sam, item) = two(400);
    let events = sam.engine.subscribe();
    let build = current(&alex, item).build;
    let mut wanted = request(item, build, vec![friend(&sam)]);
    wanted.text = Some("  Try\u{202e} this\none  ".into());
    let id = alex.engine.offer(wanted).unwrap();
    assert!(alex.engine.settings().unwrap().sharing_enabled);

    let got = incoming(&sam);
    assert_eq!((got.from.name.as_str(), got.name.as_str(), got.item), ("Alex", "Game", item));
    assert_eq!((got.text.as_deref(), got.state), (Some("Try this one"), IncomingState::Open));
    assert_eq!(got.version.build, build);
    assert_eq!(got.version.full_size, 220_000);
    wait_state(&alex, id, &sam, OfferState::Offered);
    let sent = alex.engine.offers().unwrap();
    assert_eq!((sent.len(), sent[0].name.as_str(), sent[0].is_answered()), (1, "Game", false));
    assert!(sent[0].people[0].heard.is_some());

    let target = sam.path("Game");
    link(&sam, &got, &target);
    assert_eq!(incoming(&sam).folder, OfferedFolder::Here);
    install(&sam, item, build);
    assert_folder(&target, &game(400));
    wait_state(&alex, id, &sam, OfferState::HasIt);
    assert!(alex.engine.offers().unwrap()[0].is_answered());
    assert_eq!(incoming(&sam).state, IncomingState::HasIt);

    let mut arrivals = 0;
    let mut events = events;
    while let Ok(event) = events.try_recv() {
        arrivals += usize::from(matches!(event, Event::OfferReceived { from, .. } if from == "Alex"));
    }
    assert_eq!(arrivals, 1);
}

fn version_of(test: &TestEngine, item: CollectionId, build: BuildId) -> Option<VersionInfo> {
    test.engine.versions(item).ok()?.into_iter().find(|version| version.build == build)
}

/// How a version compares with the installed one, once somebody has said so.
#[track_caller]
fn wait_order(test: &TestEngine, item: CollectionId, build: BuildId, wanted: Relationship, from: Option<&str>) {
    wait_for(&format!("{wanted:?} from {from:?}"), || {
        let version = version_of(test, item, build)?;
        (version.relationship == wanted && version.order_from.as_deref() == from).then_some(())
    });
}

/// Alex and Sam, who has got a first version from an offer.
fn with_a_first_version(seed: u64) -> (TestEngine, TestEngine, CollectionId, BuildId) {
    let (alex, sam, item) = two(seed);
    let first = current(&alex, item).build;
    let name = VersionEdit { name: Some("Season 1".into()), ..VersionEdit::default() };
    alex.engine.edit_version(item, first, name).unwrap();
    offer(&alex, item, vec![friend(&sam)]);
    link(&sam, &incoming(&sam), &sam.path("Game"));
    install(&sam, item, first);
    (alex, sam, item, first)
}

#[test]
fn the_next_version_is_newer_for_a_friend_once_its_sender_has_said_so() {
    let (alex, sam, item, first) = with_a_first_version(440);
    assert_eq!(alex.engine.preview_share(item, None).unwrap().suggested_predecessor, None);
    let second = record_change(&alex, item, "Game", &patched(&game(440), 1441));
    let suggested = |build| alex.engine.preview_share(item, Some(build)).unwrap().suggested_predecessor;
    let before = suggested(second).expect("what was offered last");
    assert_eq!((before.version.build, before.known), (first, None), "only a suggestion");

    // Not confirmed, so nobody is told that it is newer.
    offer(&alex, item, vec![friend(&sam)]);
    wait_for("the next version", || (incoming(&sam).version.build == second).then_some(()));
    wait_order(&sam, item, second, Relationship::Unknown, None);
    assert_eq!(suggested(second).unwrap().known, None, "offering it says nothing about it either");
    // What he got before keeps its name, though nobody offers it any more.
    let installed = || version_of(&sam, item, first).unwrap().title;
    assert_eq!(installed().as_deref(), Some("Season 1"));

    let mut confirmed = request(item, second, vec![friend(&sam)]);
    confirmed.follows = vec![first];
    alex.engine.offer(confirmed).unwrap();
    let signed = Relationship::Newer(RelationBasis::ReleaseHistory);
    wait_order(&sam, item, second, signed, Some("Alex"));
    assert_eq!(suggested(second).unwrap().known, Some(RelationBasis::ReleaseHistory));
    assert_eq!(suggested(first), None, "the older one does not follow the newer one");
    assert_eq!(alex.engine.preview_share(item, Some(BuildId([9; 32]))).unwrap_err().kind(), ErrorKind::NotFound);

    // What was signed does not stand in the way of a better name.
    let name = VersionEdit { name: Some("Season 3".into()), ..VersionEdit::default() };
    alex.engine.edit_version(item, second, name).unwrap();
    let title = || version_of(&sam, item, second)?.title;
    wait_for("the name", || (title()? == "Season 3").then_some(()));
    wait_order(&sam, item, second, signed, Some("Alex"));

    // And it can be taken back.
    alex.engine.relate_versions(item, second, RelationChoice::Clear, first).unwrap();
    offer(&alex, item, vec![friend(&sam)]);
    wait_order(&sam, item, second, Relationship::Unknown, None);
    assert_eq!(suggested(second).unwrap().known, None);
    assert_eq!(installed().as_deref(), Some("Season 1"));
}

#[test]
fn an_order_set_by_hand_goes_along_and_a_contradiction_does_not() {
    let (alex, sam, item, first) = with_a_first_version(445);
    let by_hand = Relationship::Newer(RelationBasis::Person);
    let second = record_change(&alex, item, "Game", &patched(&game(445), 1446));
    alex.engine.relate_versions(item, second, RelationChoice::Newer, first).unwrap();
    assert_eq!(
        alex.engine.preview_share(item, None).unwrap().suggested_predecessor.unwrap().known,
        Some(RelationBasis::Person)
    );
    offer(&alex, item, vec![friend(&sam)]);
    wait_order(&sam, item, second, by_hand, Some("Alex"));

    // Sam publishes nothing here, but his word goes along with his name.
    wait_for("the next version to be there", || (!version_of(&sam, item, second)?.peers.is_empty()).then_some(()));
    install(&sam, item, second);
    let third = record_change(&sam, item, "Game", &patched(&game(445), 1447));
    let mut confirmed = request(item, third, vec![friend(&alex)]);
    confirmed.follows = vec![second];
    sam.engine.offer(confirmed).unwrap();
    wait_order(&alex, item, third, by_hand, Some("Sam"));

    // Once an offer has said it, offering the older one does not turn it round.
    let mut confirmed = request(item, second, vec![friend(&sam)]);
    confirmed.follows = vec![first];
    alex.engine.offer(confirmed).unwrap();
    assert_eq!(record_change(&alex, item, "Game", &game(445)), first);
    let mut wrong = request(item, first, vec![friend(&sam)]);
    wrong.follows = vec![second];
    alex.engine.offer(wrong).unwrap();
    wait_order(&alex, item, second, Relationship::Newer(RelationBasis::ReleaseHistory), Some("You"));
}

#[test]
fn an_offer_waits_for_somebody_who_is_away_and_survives_restarts() {
    let (mut alex, mut sam, item) = two(410);
    sam.engine.close();
    let id = offer(&alex, item, vec![friend(&sam)]);
    assert_eq!(state_of(&alex, id, &sam), Some(OfferState::NotReached));

    alex.reopen();
    assert_eq!(state_of(&alex, id, &sam), Some(OfferState::NotReached));
    sam.reopen();
    let got = incoming(&sam);
    wait_state(&alex, id, &sam, OfferState::Offered);

    sam.engine.answer_offer(got.id, OfferAnswer::NotNow).unwrap();
    assert_eq!(incoming(&sam).state, IncomingState::NotNow);
    wait_state(&alex, id, &sam, OfferState::NotNow);
    assert!(alex.engine.offers().unwrap()[0].is_answered());

    sam.reopen();
    alex.reopen();
    let after = incoming(&sam);
    assert_eq!((after.id, after.state), (got.id, IncomingState::NotNow));
    assert_eq!(state_of(&alex, id, &sam), Some(OfferState::NotNow));

    // Not now is not never.
    let target = sam.path("Game");
    link(&sam, &after, &target);
    install(&sam, item, after.version.build);
    wait_state(&alex, id, &sam, OfferState::HasIt);
}

/// Updates the item with a patch, which leaves the version before it complete.
#[track_caller]
fn update_by_patch(test: &TestEngine, item: CollectionId, folder: &str, tree: &Tree) -> BuildId {
    let new = test.folder(&format!("{folder} next"), tree);
    let patch = test.path(&format!("{folder}.udmpatch"));
    let request = udm_api::CreatePatch {
        base: PatchBase::OldFolder(test.path(folder)),
        new: PatchTarget::Folder(new),
        output: patch.clone(),
        preset: udm_api::Preset::Balanced,
        label: None,
        notes: String::new(),
    };
    test.done(test.engine.create_patch(request).unwrap());
    switch(test, udm_api::UpdateSource::Patch { file: patch, folder: test.path(folder) });
    current(test, item).build
}

/// The versions of the shared item that somebody can give this device.
fn on_offer(test: &TestEngine) -> Vec<BuildId> {
    let shared = test.engine.shared_items().unwrap();
    let versions = shared.into_iter().flat_map(|item| item.versions);
    versions.filter(|version| !version.peers.is_empty()).map(|version| version.build).collect()
}

#[test]
fn an_offer_gives_its_version_and_no_other_and_a_newer_one_replaces_it() {
    let (alex, sam, item) = two(420);
    alex.engine.set_retention(item, RetentionPolicy::KeepAll).unwrap();
    let first = current(&alex, item).build;
    let second = update_by_patch(&alex, item, "Game", &patched(&game(420), 425));
    let id = alex.engine.offer(request(item, second, vec![friend(&sam)])).unwrap();
    assert_eq!(incoming(&sam).version.build, second);
    wait_for("the offered version", || (!on_offer(&sam).is_empty()).then_some(()));
    let known: Vec<BuildId> = sam.engine.shared_items().unwrap()[0].versions.iter().map(|v| v.build).collect();
    assert_eq!(known, [second], "not even heard of the other one that is kept");

    let newer = alex.engine.offer(request(item, first, vec![friend(&sam)])).unwrap();
    assert_ne!(id, newer);
    assert_eq!(alex.engine.offers().unwrap().len(), 1);
    wait_for("the newer offer alone", || {
        let offers = sam.engine.incoming_offers().unwrap();
        (offers.len() == 1 && offers[0].version.build == first).then_some(())
    });
    wait_for("only what is offered now", || (on_offer(&sam) == [first]).then_some(()));
    assert!(sam.engine.friend_versions(item).unwrap().is_empty(), "what Alex has installed is not part of an offer");
}

#[test]
fn what_is_not_complete_here_or_not_agreed_to_is_not_offered() {
    let (alex, sam, item) = two(430);
    let build = current(&alex, item).build;
    let mut without = request(item, build, vec![friend(&sam)]);
    without.allow_uploads = false;
    assert!(alex.engine.offer(without).is_err());
    assert!(alex.engine.offer(request(item, BuildId([9; 32]), vec![friend(&sam)])).is_err());
    assert!(alex.engine.offer(request(item, build, Vec::new())).is_err());
    assert!(alex.engine.offers().unwrap().is_empty());
}

#[test]
fn progress_is_told_and_taking_an_offer_back_stops_the_download() {
    let alex = person("Alex");
    let sam = TestEngine::with(|config| {
        // Long enough for a slow computer, and what the test waits for in the end.
        config.network.as_mut().unwrap().stall_timeout = Duration::from_secs(15);
    });
    sam.engine.set_display_name("Sam").unwrap();
    let content = Tree::new().file("big.pak", random_bytes(440, 6_000_000));
    let item = alex.add(&alex.folder("Big", &content));
    befriend(&alex, &sam);
    let id = offer(&alex, item, vec![friend(&sam)]);
    let got = incoming(&sam);
    link(&sam, &got, &sam.path("Big"));
    // It would take most of a minute, so it is not over before it was looked at.
    limit_download(&sam, Some(128 * 1024));
    // An upload shows while something is read for it, not all the time.
    let mut events = alex.engine.subscribe();
    let job = start_install(&sam, item, got.version.build);

    wait_for("the progress of the offer", || match state_of(&alex, id, &sam)? {
        OfferState::Getting { done_bytes, total_bytes } => {
            (done_bytes > 0 && done_bytes < total_bytes && total_bytes == 6_000_000).then_some(())
        }
        _ => None,
    });
    assert_eq!(incoming(&sam).state, IncomingState::Getting);
    wait_for("an upload that names the friend", || {
        let told: Vec<Event> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        let OfferState::Getting { done_bytes, .. } = state_of(&alex, id, &sam)? else { return None };
        let is_it = |job: &udm_api::JobInfo| {
            let JobState::Running(live) = &job.state else { return false };
            // One that begins later shows what was still missing then.
            let all =
                live.progress.total_bytes.is_some_and(|total| (6_000_000 - done_bytes..=6_000_000).contains(&total));
            let to = job.person.as_ref().is_some_and(|to| to.id == id_of(&sam) && to.name == "Sam");
            job.kind == JobKind::Upload && to && all
        };
        told.iter().any(|event| matches!(event, Event::JobChanged(job) if is_it(job))).then_some(())
    });

    alex.engine.withdraw_offer(id).unwrap();
    assert!(alex.engine.offers().unwrap().is_empty());
    let ended = sam.finish(job);
    assert!(matches!(ended, JobState::Failed(_)), "{ended:?}");
    no_incoming(&sam);
}

#[test]
fn a_restart_in_the_middle_of_getting_it_ends_with_having_it() {
    let (mut alex, mut sam) = (person("Alex"), person("Sam"));
    let content = Tree::new().file("big.pak", random_bytes(450, 500_000));
    let item = alex.add(&alex.folder("Big", &content));
    befriend(&alex, &sam);
    let id = offer(&alex, item, vec![friend(&sam)]);
    let got = incoming(&sam);
    let target = sam.path("Big");
    link(&sam, &got, &target);
    limit_download(&sam, Some(96 * 1024));
    start_install(&sam, item, got.version.build);
    wait_for("the download", || matches!(state_of(&alex, id, &sam)?, OfferState::Getting { .. }).then_some(()));

    alex.reopen();
    sam.reopen();
    assert_eq!(incoming(&sam).id, got.id);
    limit_download(&sam, None);
    install(&sam, item, got.version.build);
    assert_folder(&target, &content);
    wait_state(&alex, id, &sam, OfferState::HasIt);
}

#[test]
fn blocked_and_removed_friends_lose_the_offer() {
    let (alex, sam, item) = two(460);
    let eve = person("Eve");
    befriend(&alex, &eve);
    let id = offer(&alex, item, vec![friend(&sam), friend(&eve)]);
    incoming(&sam);
    incoming(&eve);

    alex.engine.set_blocked(id_of(&sam), true).unwrap();
    assert_eq!(state_of(&alex, id, &sam), None);
    no_incoming(&sam);
    alex.engine.set_blocked(id_of(&sam), false).unwrap();
    wait_for("the offer again", || (!sam.engine.incoming_offers().unwrap().is_empty()).then_some(()));

    // The one who receives can block too.
    sam.engine.set_blocked(id_of(&alex), true).unwrap();
    assert!(sam.engine.incoming_offers().unwrap().is_empty());

    alex.engine.remove_friend(id_of(&eve)).unwrap();
    assert_eq!(state_of(&alex, id, &eve), None);
    no_incoming(&eve);
    alex.engine.remove_friend(id_of(&sam)).unwrap();
    assert!(alex.engine.offers().unwrap().is_empty(), "nobody is left");
}

/// Nobody tells a stranger that an offer has ended, and the item stays.
#[test]
fn an_offer_of_an_item_in_use_ends_with_the_friendship_or_a_block_too() {
    let (alex, sam, item) = two(465);
    offer(&alex, item, vec![friend(&sam)]);
    let got = incoming(&sam);
    link(&sam, &got, &sam.path("Game"));
    sam.engine.answer_offer(got.id, OfferAnswer::NotNow).unwrap();
    alex.engine.set_blocked(id_of(&sam), true).unwrap();
    no_incoming(&sam);
    alex.engine.set_blocked(id_of(&sam), false).unwrap();
    assert_eq!((incoming(&sam).id, incoming(&sam).state), (got.id, IncomingState::NotNow));
    alex.engine.remove_friend(id_of(&sam)).unwrap();
    no_incoming(&sam);
}

#[test]
fn a_group_hears_of_an_offer_also_later_and_nobody_sees_the_answers_of_others() {
    let (alex, sam, eve) = (person("Alex"), person("Sam"), person("Eve"));
    let item = alex.add(&alex.folder("Game", &game(470)));
    let crew = alex.engine.create_group("Crew").unwrap();
    join(&alex, &sam, crew, Role::Member);
    let id = offer(&alex, item, vec![Audience::Group { id: crew, name: "Crew".into() }]);
    let first = incoming(&sam);
    wait_state(&alex, id, &sam, OfferState::Offered);

    join(&alex, &eve, crew, Role::Member);
    let second = incoming(&eve);
    wait_state(&alex, id, &eve, OfferState::Offered);
    eve.engine.answer_offer(second.id, OfferAnswer::NotNow).unwrap();
    wait_state(&alex, id, &eve, OfferState::NotNow);
    assert!(!alex.engine.offers().unwrap()[0].is_answered(), "Sam has not answered");

    let target = sam.path("Game");
    link(&sam, &first, &target);
    install(&sam, item, first.version.build);
    wait_state(&alex, id, &sam, OfferState::HasIt);
    assert!(alex.engine.offers().unwrap()[0].is_answered());

    // Neither of them learns anything about the other.
    for (test, state) in [(&sam, IncomingState::HasIt), (&eve, IncomingState::NotNow)] {
        assert!(test.engine.offers().unwrap().is_empty());
        let offers = test.engine.incoming_offers().unwrap();
        assert_eq!((offers.len(), offers[0].state), (1, state));
    }
    assert!(eve.engine.friend_versions(item).unwrap().is_empty());

    alex.engine.withdraw_offer(id).unwrap();
    no_incoming(&sam);
    no_incoming(&eve);
}

#[test]
fn an_app_without_offers_still_shares_and_is_said_to_be_too_old() {
    let alex = person("Alex");
    let sam = TestEngine::with(|config| config.without_offers = true);
    let item = alex.add(&alex.folder("Game", &game(480)));
    befriend(&alex, &sam);
    let id = offer(&alex, item, vec![friend(&sam)]);
    wait_state(&alex, id, &sam, OfferState::AppTooOld);

    // It can get the version all the same, as anything that is shared.
    let target = sam.path("Game");
    receive(&sam, "Game", &target);
    assert_folder(&target, &game(480));
    assert!(sam.engine.incoming_offers().unwrap().is_empty());

    // And an old app can share with a new one.
    let theirs = sam.add(&sam.folder("Theirs", &game(485)));
    share(&sam, theirs, vec![friend(&alex)], "1", &[]);
    receive(&alex, "Theirs", &alex.path("Theirs"));
}

#[test]
fn friends_say_which_version_of_a_shared_folder_they_have_unless_told_not_to() {
    let (alex, sam, item) = two(490);
    let eve = person("Eve");
    befriend(&alex, &eve);
    alex.add(&alex.folder("Diary", &game(495)));
    let first = current(&alex, item).build;
    share(&alex, item, vec![friend(&sam)], "1", &[]);
    assert!(alex.engine.friend_versions(item).unwrap().is_empty(), "shared, but not taken");
    receive(&sam, "Game", &sam.path("Game"));

    let theirs = wait_for("Sam's version", || alex.engine.friend_versions(item).unwrap().into_iter().next());
    assert_eq!((theirs.who.name.as_str(), theirs.version.build), ("Sam", first));
    assert_eq!(theirs.download_bytes, Some(0));
    assert!(theirs.heard > 0);

    record_change(&alex, item, "Game", &patched(&game(490), 497));
    wait_for("what Sam would download", || {
        let theirs = alex.engine.friend_versions(item).unwrap().into_iter().next()?;
        (theirs.version.build == first && theirs.download_bytes == Some(60_000)).then_some(())
    });
    // Sam hears what Alex has, being somebody Alex shares it with.
    wait_for("Alex's version", || {
        let theirs = sam.engine.friend_versions(item).unwrap().into_iter().next()?;
        (theirs.who.name == "Alex").then_some(())
    });
    assert!(eve.engine.friend_versions(item).unwrap().is_empty());

    let settings = sam.engine.settings().unwrap();
    sam.engine.save_settings(Settings { tell_installed_version: false, ..settings }).unwrap();
    wait_for("Sam to say nothing", || alex.engine.friend_versions(item).unwrap().is_empty().then_some(()));
}

#[test]
fn what_was_said_survives_switching_sharing_off_and_on() {
    let (alex, sam, item) = two(520);
    let id = offer(&alex, item, vec![friend(&sam)]);
    let got = incoming(&sam);
    sam.engine.answer_offer(got.id, OfferAnswer::NotNow).unwrap();
    wait_state(&alex, id, &sam, OfferState::NotNow);

    let mut events = sam.engine.subscribe();
    let switch = |test: &TestEngine, on: bool| {
        let settings = test.engine.settings().unwrap();
        test.engine.save_settings(Settings { sharing_enabled: on, ..settings }).unwrap();
    };
    switch(&alex, false);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(incoming(&sam).id, got.id, "silence takes nothing back");
    switch(&alex, true);
    switch(&sam, false);
    switch(&sam, true);
    let text = "for you";
    let build = current(&alex, item).build;
    let mut again = request(item, build, vec![friend(&sam)]);
    again.text = Some(text.into());
    let id = alex.engine.offer(again).unwrap();
    wait_for("the other words", || (incoming(&sam).text.as_deref() == Some(text)).then_some(()));
    assert_eq!((incoming(&sam).id, incoming(&sam).state), (got.id, IncomingState::NotNow));
    wait_state(&alex, id, &sam, OfferState::NotNow);
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, Event::OfferReceived { .. }), "it is no second offer");
    }
}

#[test]
fn a_version_got_while_the_sender_is_away_is_told_later_also_when_it_was_replaced() {
    let (mut alex, sam, item) = two(530);
    let eve = person("Eve");
    befriend(&alex, &eve);
    befriend(&eve, &sam);
    share(&alex, item, vec![friend(&eve)], "1", &[]);
    receive(&eve, "Game", &eve.path("Game"));
    share(&eve, item, vec![friend(&sam)], "1", &[]);

    let id = offer(&alex, item, vec![friend(&sam)]);
    let got = incoming(&sam);
    wait_state(&alex, id, &sam, OfferState::Offered);
    link(&sam, &got, &sam.path("Game"));
    wait_for("Eve to have it, too", || (incoming(&sam).version.peers.len() == 2).then_some(()));
    alex.engine.close();
    install(&sam, item, got.version.build);
    record_change(&sam, item, "Game", &patched(&game(530), 531));
    assert_eq!(incoming(&sam).state, IncomingState::HasIt);
    alex.reopen();
    wait_state(&alex, id, &sam, OfferState::HasIt);
}

#[test]
fn a_version_that_was_cleared_away_is_said_to_be_gone() {
    let (alex, sam, item) = two(540);
    alex.engine.set_retention(item, RetentionPolicy::KeepAll).unwrap();
    let first = current(&alex, item).build;
    update_by_patch(&alex, item, "Game", &patched(&game(540), 541));
    let id = alex.engine.offer(request(item, first, vec![friend(&sam)])).unwrap();
    let available = || alex.engine.offers().unwrap().iter().find(|offer| offer.id == id).unwrap().available;
    assert!(available());
    incoming(&sam);
    wait_for("somebody who has it", || (!incoming(&sam).version.peers.is_empty()).then_some(()));

    alex.engine.remove_kept_version(item, first).unwrap();
    wait_for("it to be gone", || (!available()).then_some(()));
    wait_for("nobody to have it", || (on_offer(&sam).is_empty()).then_some(()));
    assert_eq!(state_of(&alex, id, &sam), Some(OfferState::Offered));
    // Nothing that cannot be had is held out to them.
    no_incoming(&sam);
}

#[test]
fn a_version_that_comes_back_is_offered_again_as_it_was_left() {
    let (alex, sam, item) = two(545);
    alex.engine.set_retention(item, RetentionPolicy::KeepAll).unwrap();
    let first = current(&alex, item).build;
    update_by_patch(&alex, item, "Game", &patched(&game(545), 546));
    alex.engine.offer(request(item, first, vec![friend(&sam)])).unwrap();
    let got = incoming(&sam);
    sam.engine.answer_offer(got.id, OfferAnswer::NotNow).unwrap();
    alex.engine.remove_kept_version(item, first).unwrap();
    no_incoming(&sam);

    record_change(&alex, item, "Game", &game(545));
    let again = incoming(&sam);
    assert_eq!((again.id, again.state, again.version.build), (got.id, IncomingState::NotNow, first));
}

/// Makes the patch between two versions of an item and compares its size with
/// the estimate.
#[track_caller]
fn estimated_and_made(alex: &TestEngine, item: CollectionId, old: BuildId, new: BuildId) -> (u64, u64) {
    let (base, target) = (PatchBase::KnownVersion { item, build: old }, PatchTarget::KnownVersion { item, build: new });
    let estimate = alex.engine.estimate_patch(base.clone(), target.clone()).unwrap().expect("both lists are here");
    let output = alex.path(&format!("{old}-{new}.udmpatch"));
    let request = udm_api::CreatePatch {
        base,
        new: target,
        output: output.clone(),
        preset: udm_api::Preset::Balanced,
        label: None,
        notes: String::new(),
    };
    alex.done(alex.engine.create_patch(request).unwrap());
    (estimate.estimated_bytes, fs::metadata(&output).unwrap().len())
}

/// An item that keeps all versions, with the one that holds `tree`.
fn kept(alex: &TestEngine, name: &str, tree: &Tree) -> (CollectionId, BuildId) {
    let item = alex.add(&alex.folder(name, tree));
    alex.engine.set_retention(item, RetentionPolicy::KeepAll).unwrap();
    (item, current(alex, item).build)
}

#[test]
fn estimates_are_right_for_patches_of_every_kind() {
    let alex = person("Alex");
    let close = |name: &str, (estimated, made): (u64, u64), slack: u64| {
        println!("{name}: estimated {estimated}, made {made}");
        assert!(estimated.abs_diff(made) <= slack, "{name}: estimated {estimated}, made {made}");
    };

    // Content inserted near the start of a large file.
    let long = random_bytes(600, 1_500_000);
    let (item, old) = kept(&alex, "Inserted", &Tree::new().file("big.pak", long.clone()));
    let inserted = [&long[..10_000], &random_bytes(601, 5_000), &long[10_000..]].concat();
    let new = record_change(&alex, item, "Inserted", &Tree::new().file("big.pak", inserted));
    let (estimated, made) = estimated_and_made(&alex, item, old, new);
    println!("inserted: estimated {estimated}, made {made}");
    assert!(made <= estimated + 2_000 && estimated < 400_000, "at most the blocks around it: {estimated}, {made}");

    // A file that only moved, and one that is there twice.
    let content = random_bytes(610, 300_000);
    let (item, old) = kept(&alex, "Moved", &Tree::new().file("a/old.pak", content.clone()).file("b.txt", "b"));
    fs::remove_file(alex.path("Moved").join("a/old.pak")).unwrap();
    let twice = Tree::new().file("c/new.pak", content.clone()).file("c/copy.pak", content);
    let new = record_change(&alex, item, "Moved", &twice);
    close("moved", estimated_and_made(&alex, item, old, new), 3_000);
    let sides = (PatchBase::KnownVersion { item, build: old }, PatchTarget::KnownVersion { item, build: new });
    let estimate = alex.engine.estimate_patch(sides.0, sides.1).unwrap().unwrap();
    assert_eq!((estimate.added_files, estimate.changed_files, estimate.removed_files), (2, 0, 1));

    // A small change among many files: most of the patch is the list.
    let many = |seed: u64| {
        (0..1_500u64).fold(Tree::new(), |tree, n| tree.file(&format!("data/{n:04}.bin"), random_bytes(seed + n, 100)))
    };
    let (item, old) = kept(&alex, "Many", &many(10_000));
    let new = record_change(&alex, item, "Many", &Tree::new().file("data/0007.bin", random_bytes(9, 100)));
    close("many files", estimated_and_made(&alex, item, old, new), 40_000);

    // Text is compressed, so this one is smaller than estimated, never larger.
    let text = |line: &str| line.repeat(20_000).into_bytes();
    let (item, old) = kept(&alex, "Text", &Tree::new().file("one.txt", text("one line\n")));
    let new = record_change(&alex, item, "Text", &Tree::new().file("two.txt", text("another line\n")));
    let (estimated, made) = estimated_and_made(&alex, item, old, new);
    println!("text: estimated {estimated}, made {made}");
    assert!(made < estimated, "{estimated}, {made}");
}

#[test]
fn an_estimate_is_close_to_the_patch_that_is_then_made() {
    let alex = person("Alex");
    let base = game(500);
    let folder = alex.folder("Game", &base);
    let item = alex.add(&folder);
    alex.engine.set_retention(item, RetentionPolicy::KeepAll).unwrap();
    let old = current(&alex, item).build;
    fs::remove_file(folder.join("game.exe")).unwrap();
    let new = record_change(
        &alex,
        item,
        "Game",
        &Tree::new().file("data/sound.pak", random_bytes(510, 60_000)).file("data/new.pak", random_bytes(511, 200_000)),
    );
    let side = |build| PatchBase::KnownVersion { item, build };
    let target = |build| PatchTarget::KnownVersion { item, build };
    let estimate = alex.engine.estimate_patch(side(old), target(new)).unwrap().expect("both lists are here");
    assert_eq!((estimate.added_files, estimate.changed_files, estimate.removed_files), (1, 1, 1));
    assert_eq!(estimate.full_size, 380_000);
    assert!((260_000..264_000).contains(&estimate.estimated_bytes), "{}", estimate.estimated_bytes);

    let output = alex.path("made.udmpatch");
    let job = alex
        .engine
        .create_patch(udm_api::CreatePatch {
            base: side(old),
            new: target(new),
            output: output.clone(),
            preset: udm_api::Preset::Balanced,
            label: None,
            notes: String::new(),
        })
        .unwrap();
    alex.done(job);
    let made = fs::metadata(&output).unwrap().len();
    assert!((260_000..290_000).contains(&made), "{made}");

    // The folder of an item stands for the version it holds; a plain folder is
    // not read, so nothing is known about it.
    let here = alex.engine.estimate_patch(side(old), PatchTarget::Folder(folder)).unwrap();
    assert_eq!(here, Some(estimate));
    let plain = alex.folder("Plain", &base);
    assert_eq!(alex.engine.estimate_patch(PatchBase::OldFolder(plain), target(new)).unwrap(), None);

    let list = alex.path("game.udmlist");
    alex.done(alex.engine.export_file_list(item, &list).unwrap());
    let from_list = alex.engine.estimate_patch(PatchBase::FileList(list), target(old)).unwrap().unwrap();
    assert_eq!(from_list.full_size, 220_000);
}
