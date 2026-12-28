//! What cannot be seen through the interface: traces in the database, what a
//! crash leaves behind, and what the network says to people without access. The
//! rest is in `tests/sharing`.

use std::collections::BTreeSet;
use std::sync::Barrier;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use udm_api::{Backend, Channel, ErrorKind, JobState, LinkTarget, ShareRequest, VersionEdit};
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::version::{MetadataSource, VersionFact};
use udm_core::{BlobRef, BlobSource, ChunkRef, FileEntry, RelPath, TrackedScope};
use udm_network::Host;
use udm_sharing::InviteScope;
use udm_storage::Collection;

use super::*;
use crate::testing::{TestEngine, wait_for};
use crate::{items, now_unix};

fn person(name: &str) -> TestEngine {
    let test = TestEngine::with(|config| {
        let network = config.network.as_mut().expect("tests set their own network");
        network.connect_timeout = Duration::from_secs(2);
        network.stall_timeout = Duration::from_secs(2);
    });
    test.engine.set_display_name(name).unwrap();
    test
}

fn id_of(test: &TestEngine) -> DeviceId {
    test.engine.my_device().unwrap().id
}

fn accept(host: &TestEngine, guest: &TestEngine, group: Option<GroupId>) {
    let role = Role::Member;
    let invitation = host.engine.create_invitation(group, role).unwrap();
    guest.done(guest.engine.accept_invitation(&invitation.text).unwrap());
}

fn share_with(test: &TestEngine, item: CollectionId, other: &TestEngine, number: &str) {
    let request = ShareRequest {
        item,
        audience: vec![Audience::Friend { id: id_of(other), name: String::new() }],
        version: VersionEdit { number: Some(number.into()), ..VersionEdit::default() },
        follows: Vec::new(),
        channel: Channel::Stable,
        allow_uploads: true,
    };
    test.done(test.engine.share(request).unwrap());
}

fn offered(test: &TestEngine, item: CollectionId) -> SharedItem {
    wait_for("the offer", || test.engine.shared_items().unwrap().into_iter().find(|shared| shared.collection == item))
}

fn game(seed: u64) -> Tree {
    Tree::new().file("game.exe", random_bytes(seed, 40_000)).file("data/levels.pak", random_bytes(seed + 1, 90_000))
}

#[test]
fn strangers_leave_no_trace_and_private_items_look_like_unknown_ones() {
    let (alex, sam, eve) = (person("Alex"), person("Sam"), person("Eve"));
    let shared = alex.add(&alex.folder("Game", &game(1)));
    let private = alex.add(&alex.folder("Diary", &game(5)));
    let build = alex.engine.item(private).unwrap().versions[0].build;
    let used = alex.engine.create_invitation(None, Role::Member).unwrap().text;
    sam.done(sam.engine.accept_invitation(&used).unwrap());
    share_with(&alex, shared, &sam, "1");
    offered(&sam, shared);

    let node = &node::running(sam.inner()).unwrap().node;
    let alex_id = id_of(&alex);
    assert_eq!(node.offers(alex_id).unwrap().len(), 1);
    let ctx = OpContext::detached();
    let list = |of| node.fetch_manifest(alex_id, of, build, &ctx).unwrap_err();
    let (known, unknown) = (list(private), list(CollectionId::new()));
    assert_eq!((known.kind(), known.to_string()), (unknown.kind(), unknown.to_string()));
    // Nor can the content be had through the item that is shared.
    assert_eq!(list(shared).kind(), known.kind());
    let content = game(5).manifest(TEST_CHUNKING);
    let wanted: Vec<BlobRef> =
        content.files.iter().flat_map(|f| &f.chunks).map(|c| BlobRef { hash: c.hash, len: c.len }).collect();
    for of in [private, shared, CollectionId::new()] {
        let remote = node.remote_blobs(of, vec![alex_id], Arc::new(udm_core::MemoryBlobs::new()));
        assert_eq!(remote.prepare(&wanted, &ctx).unwrap_err().kind(), ErrorKind::MissingData);
    }

    let JobState::Failed(_) = eve.finish(eve.engine.accept_invitation(&used).unwrap()) else { panic!("used twice") };
    let eve_node = node::running(eve.inner()).unwrap();
    assert!(eve_node.node.offers(alex_id).is_err());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(alex.inner().db.device(id_of(&eve)).unwrap(), None);
    assert!(alex.inner().db.device(id_of(&sam)).unwrap().is_some());
}

#[test]
fn an_item_nobody_offers_any_more_is_forgotten() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(10)));
    accept(&alex, &sam, None);
    share_with(&alex, item, &sam, "1");
    offered(&sam, item);
    let audience = Audience::Friend { id: id_of(&sam), name: String::new() };
    alex.engine.stop_sharing(item, audience).unwrap();
    wait_for("it to be forgotten", || sam.inner().db.collection(item).unwrap().is_none().then_some(()));
    wait_for("the records to follow", || {
        let left = |records: &book::Records| records.terms.contains_key(&item) || !records.offered.is_empty();
        (!book(sam.inner()).read(left).unwrap()).then_some(())
    });
}

#[test]
fn a_list_is_shown_while_offers_come_and_go() {
    let sam = person("Sam");
    let (db, friend) = (&sam.inner().db, DeviceId([7; 32]));
    friends::remember_device(sam.inner(), friend, Some("Alex"), true).unwrap();
    let build = db.put_manifest(&game(80).manifest(TEST_CHUNKING)).unwrap();
    let item = Collection { id: CollectionId::new(), ..alike_collection(&sam) };
    let ended = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..400 {
                db.batch(|| {
                    db.save_collection(&item)?;
                    db.set_offers(item.id, friend, &[build], now_unix())
                })
                .unwrap();
                db.remove_collection(item.id).unwrap();
            }
            ended.store(true, Ordering::Release);
        });
        while !ended.load(Ordering::Acquire) {
            let listed = sam.engine.shared_items().map(|items| items.len());
            assert!(matches!(listed, Ok(0 | 1)), "{listed:?}");
        }
    });
}

/// Any collection, to make others from.
fn alike_collection(test: &TestEngine) -> Collection {
    let id = test.add(&test.folder("Other", &game(85)));
    test.inner().db.collection(id).unwrap().unwrap()
}

#[test]
fn an_offer_that_gets_lost_is_asked_for_again() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    accept(&alex, &sam, None);
    let from = id_of(&alex);
    // Only what the test does counts from here on.
    alex.engine.close();
    let content = game(90).manifest(TEST_CHUNKING);
    let id = CollectionId::new();
    let build = udm_network::BuildOffer {
        build: content.build_id(),
        total_size: content.total_size(),
        file_count: content.files.len() as u64,
        claims: Vec::new(),
        release: None,
    };
    let offers = || vec![udm_network::CollectionOffer { collection: id, builds: vec![build.clone()] }];
    let card = || wire::Card {
        collection: id,
        name: "Game".into(),
        scope: TrackedScope::default(),
        chunking: TEST_CHUNKING,
        releases: Vec::new(),
        metadata: None,
    };
    let take = |interrupt: bool| {
        let mut intake = intake::Intake::new(from);
        intake.expect(&offers());
        intake.card(sam.inner(), card()).unwrap();
        if interrupt {
            // Somebody else, the last one to offer it until now, withdraws it.
            sam.inner().db.remove_collection(id).unwrap();
        }
        let result = intake.offers(sam.inner(), offers());
        intake.finish(sam.inner()).unwrap();
        result
    };
    assert!(take(true).is_err(), "this device would pass for up to date");
    take(false).unwrap();
    assert_eq!(offered(&sam, id).versions[0].build, content.build_id());
}

#[test]
fn news_that_could_not_be_fetched_are_not_forgotten() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    accept(&alex, &sam, None);
    let from = id_of(&alex);
    let fresh = || sam.inner().sharing.queue.is_fresh(from);
    wait_for("the first exchange", || fresh().then_some(()));
    // Alex's app is there but cannot answer for a moment.
    alex.inner().closed.store(true, Ordering::Release);
    sam.inner().sharing.queue.push(worker::Task::Refresh(from));
    wait_for("the failure to be noticed", || (!fresh()).then_some(()));
    assert!(node::is_connected(&node::running(sam.inner()).unwrap(), from));
    alex.inner().closed.store(false, Ordering::Release);
    wait_for("another attempt", || fresh().then_some(()));
}

#[test]
fn what_releases_establish_is_made_up_for_after_a_crash() {
    let (alex, mut sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(20)));
    accept(&alex, &sam, None);
    share_with(&alex, item, &sam, "1.0");
    let build = offered(&sam, item).versions[0].build;
    sam.engine.link_shared_item(item, LinkTarget::NewFolder(sam.path("Game"))).unwrap();
    alex.engine.close();

    // As if the app had ended right after storing the release.
    let publisher = Some(id_of(&alex));
    sam.inner().db.apply_release(item, build, publisher, now_unix(), Vec::new(), Vec::new()).unwrap();
    let official = |test: &TestEngine| {
        let claims = test.inner().db.claims(item, build).unwrap();
        claims.iter().any(|c| c.source == MetadataSource::Release && c.fact == VersionFact::Number("1.0".into()))
    };
    assert!(!official(&sam));
    sam.reopen();
    wait_for("the release to count again", || official(&sam).then_some(()));
}

#[test]
fn only_the_last_word_of_a_publisher_counts_in_whatever_order_it_arrives() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(30)));
    accept(&alex, &sam, None);
    share_with(&alex, item, &sam, "1.0");
    share_with(&alex, item, &sam, "1.1");
    let signed: Vec<_> = releases::known(alex.inner(), item).unwrap().all.iter().map(|r| r.signed().clone()).collect();
    assert_eq!(signed.len(), 2);
    let build = offered(&sam, item).versions[0].build;
    alex.engine.close();

    sam.engine.link_shared_item(item, LinkTarget::NewFolder(sam.path("Game"))).unwrap();
    let number = || {
        let claims = sam.inner().db.claims(item, build).unwrap();
        claims.iter().filter(|c| c.source == MetadataSource::Release).map(|c| c.fact.clone()).collect::<Vec<_>>()
    };
    for order in [[0, 1], [1, 0]] {
        // Sam has the folder but no release.
        let other = CollectionId::new();
        sam.inner().db.change_collection_id(item, other).unwrap();
        sam.inner().db.change_collection_id(other, item).unwrap();
        sam.inner().db.apply_release(item, build, Some(id_of(&alex)), now_unix(), Vec::new(), Vec::new()).unwrap();
        sam.inner().sharing.releases.forget(item);
        assert!(releases::known(sam.inner(), item).unwrap().all.is_empty() && number().is_empty());
        for at in order {
            release_from_file(sam.inner(), item, &signed[at]).unwrap();
        }
        assert_eq!(number(), [VersionFact::Number("1.1".into())], "{order:?}");
    }
}

#[test]
fn a_linked_folder_takes_over_the_rules_after_a_crash() {
    let (alex, mut sam) = (person("Alex"), person("Sam"));
    let content = game(40);
    let item = alex.add(&alex.folder("Game", &content.clone().file("logs/today.txt", "noise")));
    alex.done(alex.engine.set_exclusions(item, vec!["logs".into()]).unwrap());
    accept(&alex, &sam, None);
    share_with(&alex, item, &sam, "1");
    offered(&sam, item);
    let folder = sam.folder("Copy", &content.file("logs/today.txt", "other noise"));
    sam.add(&folder);
    sam.engine.link_shared_item(item, LinkTarget::ExistingFolder(folder)).unwrap();
    let same = |test: &TestEngine| {
        let detail = test.engine.item(item).unwrap();
        detail.versions.iter().any(|version| version.is_current && !version.peers.is_empty()).then_some(())
    };
    wait_for("equal folders to be recognised", || same(&sam));
    let adopting = |test: &TestEngine| book(test.inner()).read(|records| records.adopting.contains(&item)).unwrap();
    wait_for("nothing to be left to do", || (!adopting(&sam)).then_some(()));

    // As if it had ended before the scan: the old rules, and the note.
    let mut installation = sam.inner().db.installations_of(item).unwrap().remove(0);
    installation.scope = TrackedScope::default();
    sam.inner().db.save_installation(&installation).unwrap();
    book(sam.inner()).change(|records| _ = records.adopting.insert(item)).unwrap();
    sam.reopen();
    wait_for("the rules to be taken over", || {
        let rules = sam.inner().db.installations_of(item).unwrap().remove(0).scope.exclude;
        (rules == ["logs"] && !adopting(&sam)).then_some(())
    });
    wait_for("equal folders to be recognised", || same(&sam));
}

#[test]
fn a_long_group_history_is_fetched_in_parts() {
    let (owner, member) = (person("Olga"), person("Mia"));
    let group = owner.engine.create_group("Crew").unwrap();
    for _ in 0..30 {
        owner.engine.create_invitation(Some(group), Role::Member).unwrap();
    }
    let whole = groups::end_of(owner.inner(), group, u64::MAX).unwrap().len();
    assert!(groups::from_start(owner.inner(), group).unwrap().len() < whole, "the answer does not hold all of it");
    accept(&owner, &member, Some(group));
    let info = member.engine.groups().unwrap();
    assert_eq!((info.len(), info[0].members.len()), (1, 2));
}

#[test]
fn who_was_removed_is_told_only_what_happened_until_then() {
    let mut owner = person("Olga");
    assert_eq!(owner.engine.my_device().unwrap().connection, ConnectionState::Off);
    let group = owner.engine.create_group("Crew").unwrap();
    // A group is there to be reached, so having one switches sharing on.
    assert_eq!(owner.engine.my_device().unwrap().connection, ConnectionState::LocalOnly);
    let gone = DeviceId([9; 32]);
    partings::note(owner.inner(), group, &BTreeSet::from([gone])).unwrap();
    let before = groups::end_of(owner.inner(), group, u64::MAX).unwrap();
    owner.engine.create_invitation(Some(group), Role::Member).unwrap();
    // It is not forgotten when the app ends.
    owner.reopen();
    assert_eq!(partings::waiting(owner.inner()).unwrap(), BTreeSet::from([gone]));
    let parting = book(owner.inner()).read(|records| records.partings[&(gone, group)]).unwrap();
    assert_eq!(groups::end_of(owner.inner(), group, parting.entries).unwrap(), before);
    assert_eq!(groups::length(owner.inner(), group).unwrap(), parting.entries + 1);
    // Nor is it kept for ever, or for somebody who is back.
    book(owner.inner()).change(|r| r.partings.values_mut().for_each(|p| p.since -= 40 * 86_400)).unwrap();
    assert!(partings::waiting(owner.inner()).unwrap().is_empty());
    partings::note(owner.inner(), group, &BTreeSet::from([gone])).unwrap();
    partings::withdraw(owner.inner(), group, Some(gone)).unwrap();
    assert!(partings::waiting(owner.inner()).unwrap().is_empty());
}

#[test]
fn an_expired_invitation_is_refused_by_both_sides() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let first = alex.engine.create_invitation(None, Role::Member).unwrap();
    assert!((6 * 86_400..8 * 86_400).contains(&(first.expires - now_unix())));
    let (host, guest) = (identity(alex.inner()).unwrap(), identity(sam.inner()).unwrap());
    let made = now_unix() - 100;
    let short = udm_sharing::Invitation::create(&host, InviteScope::Friend, made + 50, Vec::new(), made).unwrap();
    book(alex.inner()).change(|records| records.invites.push(short.record())).unwrap();
    assert!(sam.engine.inspect_invitation(&short.to_text()).unwrap().is_expired);
    assert_eq!(sam.engine.accept_invitation(&short.to_text()).unwrap_err().kind(), ErrorKind::NotPossible);
    // Somebody whose clock is wrong presents it all the same.
    let acceptance = short.accept(&guest, made).unwrap().to_bytes().unwrap();
    let join = wire::Join { name: "Sam".into(), hints: Vec::new(), acceptance };
    let refused = friends::admit(alex.inner(), guest.device_id(), &wire::encode(&join).unwrap()).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Unauthorized);
    assert!(alex.engine.friends().unwrap().is_empty());
}

#[test]
fn switching_sharing_on_says_who_this_is_and_whether_a_relay_answers() {
    let test = TestEngine::with(|config| {
        let network = config.network.as_mut().expect("tests set their own network");
        // Nothing listens there.
        network.relays = udm_network::Relays::Custom("http://127.0.0.1:9".into());
    });
    assert_eq!(id_of(&test), NOBODY);
    let mut settings = test.engine.settings().unwrap();
    settings.sharing_enabled = true;
    test.engine.save_settings(settings).unwrap();
    let me = test.engine.my_device().unwrap();
    assert_eq!((me.id != NOBODY, me.connection), (true, ConnectionState::Connecting));
}

#[test]
fn many_who_ask_at_once_wait_for_one_answer() {
    let alex = person("Alex");
    let item = alex.add(&alex.folder("Game", &game(50)));
    identity(alex.inner()).unwrap();
    let start = Barrier::new(12);
    let answers: Vec<_> = std::thread::scope(|scope| {
        let ask = || {
            start.wait();
            serve::offering(alex.inner(), item).unwrap()
        };
        let threads: Vec<_> = (0..12).map(|_| scope.spawn(ask)).collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect()
    });
    assert_eq!(answers[0].builds.len(), 1);
    assert!(answers.iter().all(|answer| Arc::ptr_eq(answer, &answers[0])));
    alex.engine.rename_item(item, "Other").unwrap();
    assert!(!Arc::ptr_eq(&serve::offering(alex.inner(), item).unwrap(), &answers[0]));
}

#[test]
fn what_was_noted_about_a_version_nobody_was_offered_stays_here() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let folder = alex.folder("Game", &game(70));
    let item = alex.add(&folder);
    let private = alex.engine.item(item).unwrap().versions[0].build;
    let note = |text: &str| VersionEdit { notes: Some(text.into()), number: Some(text.into()), ..Default::default() };
    alex.engine.edit_version(item, private, note("from work, tell nobody")).unwrap();
    std::fs::write(folder.join("game.exe"), random_bytes(71, 40_000)).unwrap();
    alex.done(alex.engine.scan(item).unwrap());
    let public = alex.engine.item(item).unwrap().versions.into_iter().find(|v| v.is_current).unwrap().build;
    assert_ne!(private, public);

    accept(&alex, &sam, None);
    share_with(&alex, item, &sam, "2");
    offered(&sam, item);
    alex.engine.edit_version(item, public, note("2, for all")).unwrap();
    wait_for("the open note", || {
        let claims = sam.inner().db.claims(item, public).unwrap();
        claims.iter().any(|claim| claim.fact == VersionFact::Notes("2, for all".into())).then_some(())
    });
    assert!(sam.inner().db.claims(item, private).unwrap().is_empty());
    // Neither the text nor even that there is such a version leaves this device.
    let offering = serve::offering(alex.inner(), item).unwrap();
    assert_eq!(offering.builds.iter().map(|offer| offer.build).collect::<Vec<_>>(), [public]);
    let sent = wire::encode(offering.card.as_ref().unwrap()).unwrap();
    let says = |bytes: &[u8]| sent.windows(bytes.len()).any(|part| part == bytes);
    assert!(says(b"2, for all") && says(&public.0));
    assert!(!says(b"tell nobody") && !says(&private.0));
}

#[test]
fn closing_the_app_is_not_taken_for_a_farewell() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    accept(&alex, &sam, None);
    let port = node::Port::new(alex.inner());
    let state = |device| (port.is_known(&device), port.is_blocked(&device));
    let (friend, stranger) = (id_of(&sam), DeviceId([9; 32]));
    assert_eq!((state(friend), state(stranger)), ((true, false), (false, false)));
    // Requests still arrive while the jobs come to an end. Told that it is a
    // stranger or blocked, the friend would drop everything offered to it.
    alex.engine.close();
    assert_eq!((state(friend), state(stranger)), ((true, false), (false, false)));
    assert!(port.sync(&friend, &[]).is_err() && !port.authorize(&friend, CollectionId::new()));
}

/// What `from` would hear if it sent this, the `number`th message of a run
/// that is later than any real one.
fn says(to: &TestEngine, from: DeviceId, number: u64, mut social: wire::Social) -> wire::Reply {
    social.sequence = (u64::MAX / 2, number);
    let request = wire::encode(&wire::Request::Social(social)).unwrap();
    wire::reply(&exchange::answer(to.inner(), from, &request).unwrap()).unwrap()
}

fn answers(offer: udm_core::OfferId, answer: wire::WireAnswer) -> wire::Social {
    wire::Social { answers: vec![(offer, answer)], ..wire::Social::default() }
}

fn state_for(test: &TestEngine, device: DeviceId) -> udm_api::OfferState {
    let offers = test.engine.offers().unwrap();
    offers[0].people.iter().find(|person| person.who.id == device).unwrap().state
}

#[test]
fn only_the_device_it_is_about_sets_a_state_and_old_messages_change_nothing() {
    use udm_api::OfferState;
    use wire::WireAnswer;

    let (alex, sam, eve) = (person("Alex"), person("Sam"), person("Eve"));
    let item = alex.add(&alex.folder("Game", &game(70)));
    accept(&alex, &sam, None);
    accept(&alex, &eve, None);
    let (sam_id, eve_id) = (id_of(&sam), id_of(&eve));
    // Away, so that nothing real comes in between.
    sam.engine.close();
    eve.engine.close();
    let build = alex.engine.item(item).unwrap().versions[0].build;
    let request = udm_api::OfferRequest {
        item,
        build,
        audience: vec![Audience::Friend { id: sam_id, name: String::new() }],
        text: None,
        allow_uploads: true,
    };
    let offer = alex.engine.offer(request).unwrap();

    says(&alex, eve_id, 1, answers(offer, WireAnswer::HasIt));
    assert_eq!(state_for(&alex, sam_id), OfferState::NotReached);
    says(&alex, sam_id, 5, answers(offer, WireAnswer::NotNow));
    assert_eq!(state_for(&alex, sam_id), OfferState::NotNow);
    // Repeated, and an earlier one arriving late.
    says(&alex, sam_id, 5, answers(offer, WireAnswer::HasIt));
    says(&alex, sam_id, 4, answers(offer, WireAnswer::Received));
    assert_eq!(state_for(&alex, sam_id), OfferState::NotNow);
    // More than it says it wants is not shown as more.
    says(&alex, sam_id, 6, answers(offer, WireAnswer::Getting { done: 900, total: 10 }));
    assert_eq!(state_for(&alex, sam_id), OfferState::Getting { done_bytes: 10, total_bytes: 10 });

    // What one said is never passed on to another.
    for device in [sam_id, eve_id] {
        let told = social::snapshot(alex.inner(), device).unwrap();
        assert!(told.answers.is_empty() && told.versions.len() <= 1, "{told:?}");
        assert_eq!(told.offers.len(), usize::from(device == sam_id));
    }
    // Sharing off: nothing at all.
    let settings = alex.engine.settings().unwrap();
    alex.engine.save_settings(udm_api::Settings { sharing_enabled: false, ..settings }).unwrap();
    let told = social::snapshot(alex.inner(), sam_id).unwrap();
    assert!(told.offers.is_empty() && told.answers.is_empty() && told.versions.is_empty());
}

#[test]
fn a_flood_of_offers_costs_next_to_nothing() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    accept(&alex, &sam, None);
    let sam_id = id_of(&sam);
    sam.engine.close();
    let offers = |count: usize| {
        let offer = |_| wire::WireOffer {
            id: udm_core::OfferId::new(),
            collection: CollectionId::new(),
            build: udm_core::BuildId([1; 32]),
            text: "x".repeat(280),
        };
        wire::Social { offers: (0..count).map(offer).collect(), ..wire::Social::default() }
    };
    let too_many = wire::encode(&wire::Request::Social(offers(10_000))).unwrap();
    let refused = exchange::answer(alex.inner(), sam_id, &too_many).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::LimitExceeded);

    let mut later = 0;
    for number in 1..=300 {
        let reply = says(&alex, sam_id, number, offers(wire::MAX_OFFERS));
        later += usize::from(matches!(reply, wire::Reply::Later));
    }
    assert!(later > 200, "{later}");
    let kept = ledger(alex.inner()).read(|ledger| ledger.received.len()).unwrap();
    assert!(kept <= wire::MAX_OFFERS, "{kept}");
    assert!(std::fs::metadata(alex.config.data_dir.join("offers.dat")).unwrap().len() < 64 * 1024);
    // Nothing is known about any of those items, so none is shown.
    assert!(alex.engine.incoming_offers().unwrap().is_empty());
}

/// A version with many files and blocks, none of which exist.
fn large(files: usize, blocks: usize) -> Manifest {
    let chunking = udm_core::ChunkingParams::DEFAULT;
    let len = chunking.avg;
    let chunk = |n: usize| ChunkRef { hash: udm_core::ContentHash::of(&n.to_le_bytes()), len };
    let mut files: Vec<FileEntry> = (0..files)
        .map(|file| FileEntry {
            path: RelPath::parse(&format!("data/{:03}/file_{file:06}.bin", file % 500)).unwrap(),
            size: blocks as u64 * u64::from(len),
            hash: udm_core::ContentHash::of(&(file + (1 << 40)).to_le_bytes()),
            attributes: Default::default(),
            chunks: (0..blocks).map(|block| chunk(file * blocks + block)).collect(),
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Manifest { chunking, files, empty_dirs: Vec::new() }
}

#[test]
#[ignore = "a measurement; run with --release -- --ignored --nocapture"]
fn how_fast_blocks_are_read_for_others() {
    const SIZE: usize = 512 << 20;
    let alex = person("Alex");
    identity(alex.inner()).unwrap();
    let block_kib = udm_api::Settings::default().block_kib;
    alex.engine.save_settings(udm_api::Settings { block_kib, ..alex.engine.settings().unwrap() }).unwrap();
    let item = alex.add(&alex.folder("Big", &Tree::new().file("big.pak", random_bytes(200, SIZE))));
    let sam = person("Sam");
    accept(&alex, &sam, None);
    share_with(&alex, item, &sam, "1");
    let device = id_of(&sam);
    let record = items::find(alex.inner(), item).unwrap();
    let content = items::applied(alex.inner(), &record).unwrap().unwrap();
    let blocks: Vec<BlobRef> = content.files[0].chunks.iter().map(|c| BlobRef { hash: c.hash, len: c.len }).collect();
    for readers in [1, 4, 8] {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let started = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..readers {
                scope.spawn(|| {
                    // A request brings a batch of blocks, each request its own source.
                    loop {
                        let at = next.fetch_add(16, std::sync::atomic::Ordering::Relaxed);
                        let Some(rest) = blocks.get(at..).filter(|rest| !rest.is_empty()) else { return };
                        let source = serve::blobs(alex.inner(), device, item).unwrap().unwrap();
                        rest.iter().take(16).for_each(|blob| _ = source.read(blob).unwrap());
                    }
                });
            }
        });
        let seconds = started.elapsed().as_secs_f64();
        println!("{} blocks, {readers} at a time: {:.0} MiB/s", blocks.len(), (SIZE >> 20) as f64 / seconds);
    }
}

#[test]
#[ignore = "a measurement; run with --release -- --ignored --nocapture"]
fn how_long_it_takes_to_say_what_a_large_item_offers() {
    let alex = person("Alex");
    identity(alex.inner()).unwrap();
    let item = alex.add(&alex.folder("Game", &game(60)));
    let content = large(50_000, 20);
    let build = alex.inner().db.put_manifest(&content).unwrap();
    let mut installation = alex.inner().db.installations_of(item).unwrap().remove(0);
    installation.chunking = content.chunking;
    alex.inner().db.save_installation(&installation).unwrap();
    alex.inner().db.record_version(item, build, udm_storage::VersionEvent::Installed, now_unix()).unwrap();
    alex.inner().db.set_installed_state(installation.id, Some(build), None, Some(build)).unwrap();
    let time = |what: &str, work: &dyn Fn()| {
        let started = Instant::now();
        work();
        println!("{what}: {:?}", started.elapsed());
    };
    let offer = || assert_eq!(serve::offering(alex.inner(), item).unwrap().builds.len(), 1);
    alex.inner().sharing.serving.outdated(item);
    time("50,000 files in a million blocks, for the first time", &offer);
    time("asked again", &offer);
    alex.inner().sharing.serving.outdated(item);
    time("after a change of its description", &offer);
    time("its file list as it is sent", &|| {
        assert!(serve::manifest(alex.inner(), DeviceId([9; 32]), item, build).unwrap().is_some());
    });
    let other = large(50_100, 20);
    time("comparing it with another one", &|| assert!(udm_manifest::similarity(&content, &other) > 0.9));
}
