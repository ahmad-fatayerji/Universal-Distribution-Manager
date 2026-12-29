//! What cannot be seen through the interface: traces in the database, what a
//! crash leaves behind, and what the network says to people without access. The
//! rest is in `tests/sharing`.

mod one_state;

use std::collections::BTreeSet;
use std::sync::Barrier;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use udm_api::{Backend, Channel, ErrorKind, JobState, LinkTarget, ShareRequest, VersionEdit};
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::version::{MetadataSource, VersionFact};
use udm_core::{BlobRef, BlobSource, ChunkRef, ContentHash, FileEntry, RelPath, TrackedScope};
use udm_network::Host;
use udm_sharing::InviteScope;
use udm_storage::{Collection, VersionEvent};

use super::*;
use crate::testing::{TestEngine, wait_for};
use crate::{items, now_unix};

fn person(name: &str) -> TestEngine {
    let test = TestEngine::with(|config| {
        // Nothing here downloads; what is refused is not waited for long.
        config.network.as_mut().expect("tests set their own network").stall_timeout = Duration::from_secs(2);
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
fn a_group_with_nobody_else_is_left_and_gone() {
    let mut owner = person("Olga");
    let group = owner.engine.create_group("Crew").unwrap();
    let invitation = owner.engine.create_invitation(Some(group), Role::Member).unwrap();
    owner.engine.leave_group(group).unwrap();
    assert!(owner.engine.groups().unwrap().is_empty());
    owner.reopen();
    assert!(owner.engine.groups().unwrap().is_empty(), "and it stays gone");
    // Whoever still has the invitation does not bring it back.
    let late = person("Lars");
    let job = late.engine.accept_invitation(&invitation.text).unwrap();
    wait_for("the refusal", || {
        let job = late.engine.jobs().unwrap().into_iter().find(|known| known.id == job)?;
        matches!(job.state, JobState::Failed(_)).then_some(())
    });
    assert!(owner.engine.groups().unwrap().is_empty());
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

/// What `host` answers when `guest` presents this invitation.
fn presents(host: &TestEngine, guest: &Identity, text: &str) -> Result<Vec<u8>> {
    let invitation = udm_sharing::Invitation::parse(text).unwrap();
    let acceptance = invitation.accept(guest, now_unix()).unwrap().to_bytes().unwrap();
    let join = wire::Join { name: "Guest".into(), hints: Vec::new(), acceptance };
    friends::admit(host.inner(), guest.device_id(), &wire::encode(&join).unwrap())
}

fn invited(test: &TestEngine) -> Invitation {
    test.engine.create_invitation(None, Role::Member).unwrap()
}

/// An offer of what the item holds now, for whoever uses this invitation.
fn offer_waiting(test: &TestEngine, item: CollectionId, invitation: InvitationId) -> OfferId {
    let request = udm_api::OfferRequest {
        item,
        build: build_of(test, item),
        audience: Vec::new(),
        invitation: Some(invitation),
        follows: Vec::new(),
        text: None,
        allow_uploads: true,
    };
    test.engine.offer(request).unwrap()
}

/// Each open offer: its number, the invitation it waits for, and who it is for.
fn open_offers(test: &TestEngine) -> Vec<(OfferId, Option<InvitationId>, Vec<DeviceId>)> {
    let offers = test.engine.offers().unwrap().into_iter();
    offers.map(|offer| (offer.id, offer.invitation, offer.people.iter().map(|to| to.who.id).collect())).collect()
}

#[test]
fn of_many_who_use_an_invitation_at_once_one_becomes_a_friend_and_gets_the_offer() {
    let alex = person("Alex");
    let item = alex.add(&alex.folder("Game", &game(800)));
    for round in 1..=3 {
        let invitation = invited(&alex);
        let id = offer_waiting(&alex, item, invitation.id);
        let guests: Vec<Identity> = (0..8).map(|_| Identity::generate()).collect();
        let start = Barrier::new(guests.len());
        let let_in: Vec<DeviceId> = std::thread::scope(|scope| {
            let present = |guest| {
                start.wait();
                presents(&alex, guest, &invitation.text).is_ok().then(|| guest.device_id())
            };
            let threads: Vec<_> = guests.iter().map(|guest| scope.spawn(move || present(guest))).collect();
            threads.into_iter().filter_map(|thread| thread.join().unwrap()).collect()
        });
        assert_eq!(let_in.len(), 1);
        let friends = alex.engine.friends().unwrap();
        assert!(friends.len() == round && friends.iter().any(|friend| friend.id == let_in[0]));
        assert!(open_offers(&alex).contains(&(id, None, let_in)));
    }
}

#[test]
fn an_invitation_that_was_used_just_before_a_crash_is_not_lost_and_a_removed_friend_stays_removed() {
    let mut alex = person("Alex");
    let item = alex.add(&alex.folder("Game", &game(810)));
    let invitation = invited(&alex);
    let id = offer_waiting(&alex, item, invitation.id);
    let guest = Identity::generate();
    // Noted as used, and then the app dies before the friend is saved.
    let parsed = udm_sharing::Invitation::parse(&invitation.text).unwrap();
    let acceptance = parsed.accept(&guest, now_unix()).unwrap();
    let me = id_of(&alex);
    let redeemed = book(alex.inner()).change(|records| records.invites[0].redeem(&acceptance, me, now_unix()));
    assert!(redeemed.unwrap().is_ok());
    alex.reopen();
    assert!(alex.engine.friends().unwrap().is_empty());
    assert_eq!(open_offers(&alex), [(id, Some(invitation.id), Vec::new())], "it still waits");
    assert!(presents(&alex, &Identity::generate(), &invitation.text).is_err(), "it was somebody else's");

    // The friend is saved, and then it dies before anything follows from it.
    let me = identity(alex.inner()).unwrap();
    assert!(friends::befriend(alex.inner(), &me, &acceptance, "Guest").unwrap());
    alex.reopen();
    assert_eq!(alex.engine.friends().unwrap()[0].id, guest.device_id());
    assert_eq!(open_offers(&alex), [(id, None, vec![guest.device_id()])]);
    // And once more, because the answer got lost.
    presents(&alex, &guest, &invitation.text).unwrap();

    alex.engine.remove_friend(guest.device_id()).unwrap();
    for _ in 0..2 {
        assert_eq!(presents(&alex, &guest, &invitation.text).unwrap_err().kind(), ErrorKind::Unauthorized);
        assert!(alex.engine.friends().unwrap().is_empty() && open_offers(&alex).is_empty());
        alex.reopen();
    }
}

#[test]
fn an_offer_that_changes_before_the_invitation_is_used_arrives_as_it_is_then() {
    let mut alex = person("Alex");
    let (first, second) = (alex.add(&alex.folder("One", &game(820))), alex.add(&alex.folder("Two", &game(830))));
    let invitation = invited(&alex);
    offer_waiting(&alex, first, invitation.id);
    let replaced = offer_waiting(&alex, first, invitation.id);
    let back = offer_waiting(&alex, second, invitation.id);
    assert_eq!(open_offers(&alex).len(), 2, "one for each folder");
    alex.engine.withdraw_offer(back).unwrap();
    alex.reopen();
    let guest = Identity::generate();
    presents(&alex, &guest, &invitation.text).unwrap();
    assert_eq!(open_offers(&alex), [(replaced, None, vec![guest.device_id()])]);
    let heard = told(&alex, guest.device_id()).offers;
    assert_eq!((heard.len(), heard[0].id, heard[0].collection), (1, replaced, first));
}

#[test]
fn of_an_offer_that_waited_and_one_made_directly_the_newer_stays() {
    let alex = person("Alex");
    let item = alex.add(&alex.folder("Game", &game(840)));
    for directly_last in [true, false] {
        let guest = Identity::generate();
        presents(&alex, &guest, &invited(&alex).text).unwrap();
        let waited = invited(&alex);
        let direct = || offer_to(&alex, item, to_friend(guest.device_id()));
        let newer = match directly_last {
            true => (offer_waiting(&alex, item, waited.id), direct()).1,
            false => (direct(), offer_waiting(&alex, item, waited.id)).1,
        };
        // The app of a friend refuses to use one, but it could be another app.
        presents(&alex, &guest, &waited.text).unwrap();
        let theirs = open_offers(&alex).into_iter().filter(|(id, ..)| {
            ledger(alex.inner())
                .read(|ledger| {
                    let sent = ledger.sent.iter().find(|sent| sent.id == *id);
                    sent.is_some_and(|sent| sent.audience.contains(&To::Friend(guest.device_id())))
                })
                .unwrap()
        });
        assert_eq!(theirs.collect::<Vec<_>>(), [(newer, None, vec![guest.device_id()])]);
    }
}

#[test]
fn somebody_blocked_neither_gets_in_nor_uses_the_invitation_up() {
    let alex = person("Alex");
    let item = alex.add(&alex.folder("Game", &game(850)));
    let (blocked, other) = (Identity::generate(), Identity::generate());
    presents(&alex, &blocked, &invited(&alex).text).unwrap();
    alex.engine.set_blocked(blocked.device_id(), true).unwrap();
    alex.engine.remove_friend(blocked.device_id()).unwrap();
    let invitation = invited(&alex);
    let id = offer_waiting(&alex, item, invitation.id);
    assert_eq!(presents(&alex, &blocked, &invitation.text).unwrap_err().kind(), ErrorKind::Unauthorized);
    assert_eq!(open_offers(&alex), [(id, Some(invitation.id), Vec::new())]);
    assert!(alex.engine.friends().unwrap().iter().all(|friend| friend.blocked));
    // Its text can be copied again, and works for somebody else.
    let text = alex.engine.invitation(invitation.id).unwrap().text;
    presents(&alex, &other, &text).unwrap();
    assert_eq!(open_offers(&alex), [(id, None, vec![other.device_id()])]);
}

#[test]
fn an_expired_invitation_ends_with_its_text_and_its_offer() {
    let mut alex = person("Alex");
    let item = alex.add(&alex.folder("Game", &game(860)));
    let invitation = invited(&alex);
    offer_waiting(&alex, item, invitation.id);
    let used = invited(&alex);
    let guest = Identity::generate();
    presents(&alex, &guest, &used.text).unwrap();
    let past = now_unix() - 1;
    book(alex.inner()).change(|r| r.invites.iter_mut().for_each(|invite| invite.expires_unix = past)).unwrap();
    // Also if it is noticed only by the next start.
    alex.reopen();
    assert!(alex.engine.invitations().unwrap().is_empty() && open_offers(&alex).is_empty());
    assert_eq!(alex.engine.invitation(invitation.id).unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(alex.engine.withdraw_invitation(invitation.id).unwrap_err().kind(), ErrorKind::NotFound);
    let written = || std::fs::metadata(alex.config.data_dir.join("sharing.dat")).unwrap().modified().unwrap();
    let before = written();
    assert!(presents(&alex, &Identity::generate(), &invitation.text).is_err());
    assert_eq!(written(), before, "strangers have nothing written");
    assert_eq!(alex.engine.friends().unwrap().len(), 1, "who used one in time stays");
    assert_eq!(issued::count(alex.inner()), 0, "the texts are gone");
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

/// What `from` would hear if it sent this, the `number`th message since its app
/// started.
fn says(to: &TestEngine, from: DeviceId, number: u64, mut social: wire::Social) -> wire::Reply {
    social.number = number;
    let request = wire::encode(&wire::Request::Social(social)).unwrap();
    wire::reply(&exchange::answer(to.inner(), from, &request).unwrap()).unwrap()
}

/// Everything `device` is told now.
fn told(test: &TestEngine, device: DeviceId) -> wire::Social {
    let here = social::Here::new(test.inner()).unwrap();
    here.keep_up().unwrap();
    here.snapshot(device).unwrap().expect("there is talking to it")
}

fn answers(offer: OfferId, answer: wire::WireAnswer) -> wire::Social {
    wire::Social { answers: vec![(offer, answer)], ..wire::Social::default() }
}

/// An offer from somebody else.
fn offers_this(item: CollectionId, build: BuildId, text: &str) -> wire::Social {
    let offer = wire::WireOffer { id: OfferId::new(), collection: item, build, text: text.into(), gone: false };
    wire::Social { offers: vec![offer], ..wire::Social::default() }
}

fn state_for(test: &TestEngine, device: DeviceId) -> udm_api::OfferState {
    let offers = test.engine.offers().unwrap();
    offers[0].people.iter().find(|person| person.who.id == device).unwrap().state
}

fn build_of(test: &TestEngine, item: CollectionId) -> BuildId {
    test.engine.item(item).unwrap().versions[0].build
}

fn offer_to(test: &TestEngine, item: CollectionId, audience: Audience) -> OfferId {
    let build = build_of(test, item);
    let request = udm_api::OfferRequest {
        item,
        build,
        audience: vec![audience],
        invitation: None,
        follows: Vec::new(),
        text: None,
        allow_uploads: true,
    };
    test.engine.offer(request).unwrap()
}

fn to_friend(id: DeviceId) -> Audience {
    Audience::Friend { id, name: String::new() }
}

fn to_group(id: GroupId) -> Audience {
    Audience::Group { id, name: String::new() }
}

/// A friend of `test` who is not there and never was, so that nothing real comes
/// in between, not even the end of a connection.
fn absent_friend(test: &TestEngine, name: &str) -> DeviceId {
    // As inviting somebody does.
    let settings = test.engine.settings().unwrap();
    test.engine.save_settings(udm_api::Settings { sharing_enabled: true, ..settings }).unwrap();
    let id = DeviceId(ContentHash::of(name.as_bytes()).0);
    friends::remember_device(test.inner(), id, Some(name), true).unwrap();
    refresh(test.inner()).unwrap();
    id
}

/// How often the user was told that an offer arrived.
fn notes(events: &mut udm_api::EventReceiver) -> usize {
    let mut notes = 0;
    while let Ok(event) = events.try_recv() {
        notes += usize::from(matches!(event, Event::OfferReceived { .. }));
    }
    notes
}

#[test]
fn only_the_device_it_is_about_sets_a_state_and_old_messages_change_nothing() {
    use udm_api::OfferState;
    use wire::WireAnswer;

    let alex = person("Alex");
    let item = alex.add(&alex.folder("Game", &game(70)));
    let (sam, eve) = (absent_friend(&alex, "Sam"), absent_friend(&alex, "Eve"));
    let offer = offer_to(&alex, item, to_friend(sam));

    says(&alex, eve, 1, answers(offer, WireAnswer::HasIt));
    assert_eq!(state_for(&alex, sam), OfferState::NotReached);
    says(&alex, sam, 5, answers(offer, WireAnswer::NotNow));
    assert_eq!(state_for(&alex, sam), OfferState::NotNow);
    // Repeated, and an earlier one arriving late.
    says(&alex, sam, 5, answers(offer, WireAnswer::HasIt));
    says(&alex, sam, 4, answers(offer, WireAnswer::Received));
    assert_eq!(state_for(&alex, sam), OfferState::NotNow);
    // More than it says it wants is not shown as more.
    says(&alex, sam, 6, answers(offer, WireAnswer::Getting { done: 900, total: 10 }));
    assert_eq!(state_for(&alex, sam), OfferState::Getting { done_bytes: 10, total_bytes: 10 });
    says(&alex, sam, 7, answers(offer, WireAnswer::Getting { done: 4, total: 10 }));
    assert_eq!(offers::reported(alex.inner(), item, sam).unwrap(), Some((10, 4)));
    assert_eq!(offers::reported(alex.inner(), item, eve).unwrap(), None);

    // Its app started again and counts from the beginning.
    let again = wire::Social { run: 1, ..answers(offer, WireAnswer::HasIt) };
    says(&alex, sam, 1, again);
    assert_eq!(state_for(&alex, sam), OfferState::HasIt);
    // So it does after the connection was lost, with whatever number.
    alex.inner().sharing.social.gone(sam);
    says(&alex, sam, 1, wire::Social { run: 1, ..answers(offer, WireAnswer::NotNow) });
    assert_eq!(state_for(&alex, sam), OfferState::NotNow);

    // What one said is never passed on to another.
    for device in [sam, eve] {
        let told = told(&alex, device);
        assert!(told.answers.is_empty() && told.versions.is_empty(), "{told:?}");
        assert_eq!(told.offers.len(), usize::from(device == sam));
    }
    // Sharing off: nothing at all, which is not the same as having nothing.
    let settings = alex.engine.settings().unwrap();
    alex.engine.save_settings(udm_api::Settings { sharing_enabled: false, ..settings }).unwrap();
    assert!(social::Here::new(alex.inner()).unwrap().snapshot(sam).unwrap().is_none());
    assert!(matches!(says(&alex, sam, 2, wire::Social::default()), wire::Reply::Later));
}

#[test]
fn a_flood_of_offers_costs_next_to_nothing() {
    let alex = person("Alex");
    let sam = absent_friend(&alex, "Sam");
    let offers = |count: usize| {
        let offer = |_| wire::WireOffer {
            id: OfferId::new(),
            collection: CollectionId::new(),
            build: BuildId([1; 32]),
            text: "x".repeat(280),
            gone: false,
        };
        wire::Social { offers: (0..count).map(offer).collect(), ..wire::Social::default() }
    };
    let too_many = wire::encode(&wire::Request::Social(offers(10_000))).unwrap();
    let refused = exchange::answer(alex.inner(), sam, &too_many).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::LimitExceeded);

    let mut later = 0;
    let started = Instant::now();
    for number in 1..=300 {
        let reply = says(&alex, sam, number, offers(wire::MAX_OFFERS));
        later += usize::from(matches!(reply, wire::Reply::Later));
    }
    // On a slow computer this takes longer than the time that the limit is for.
    let (most, window) = social::MESSAGES;
    let windows = 1 + (started.elapsed().as_secs() / window.as_secs()) as usize;
    let taken = 300 - later;
    assert!(taken >= 1 && taken <= windows * most as usize, "{taken} in {windows}");
    let kept = ledger(alex.inner()).read(|ledger| ledger.received.len()).unwrap();
    assert!(kept <= wire::MAX_OFFERS, "{kept}");
    assert!(std::fs::metadata(alex.config.data_dir.join("offers.dat")).unwrap().len() < 128 * 1024);
    // Nothing is known about any of those items, so none is shown.
    assert!(alex.engine.incoming_offers().unwrap().is_empty());
}

#[test]
fn offering_the_same_again_or_all_the_time_does_not_bother_anybody() {
    use udm_api::IncomingState;

    let sam = person("Sam");
    let item = sam.add(&sam.folder("Game", &game(71)));
    let installed = build_of(&sam, item);
    let eve = absent_friend(&sam, "Eve");
    let described = |n: u8| {
        let build = BuildId([n; 32]);
        sam.inner().db.record_version(item, build, VersionEvent::Seen, now_unix()).unwrap();
        build
    };
    let mut events = sam.engine.subscribe();
    says(&sam, eve, 1, offers_this(item, described(1), "Look"));
    assert_eq!(notes(&mut events), 1);
    let first = sam.engine.incoming_offers().unwrap().remove(0);
    sam.engine.answer_offer(first.id, udm_api::OfferAnswer::NotNow).unwrap();

    // Taken back and offered once more: the answer still stands.
    says(&sam, eve, 2, offers_this(item, described(1), "Look again"));
    let again = sam.engine.incoming_offers().unwrap().remove(0);
    assert_eq!((again.id, again.state, again.text.as_deref()), (first.id, IncomingState::NotNow, Some("Look again")));
    assert_eq!(notes(&mut events), 0);

    for n in 3..=20 {
        says(&sam, eve, n.into(), offers_this(item, described(n), ""));
    }
    assert!((1..=8).contains(&notes(&mut events)), "a few, then they are only listed");
    let listed = sam.engine.incoming_offers().unwrap();
    assert_eq!((listed.len(), listed[0].version.build), (1, BuildId([20; 32])));

    // What is installed already is no news.
    let other = absent_friend(&sam, "Kim");
    says(&sam, other, 1, offers_this(item, installed, ""));
    assert_eq!(notes(&mut events), 0);
}

#[test]
fn claiming_to_offer_or_to_have_something_teaches_nobody_what_is_installed() {
    use udm_api::IncomingState;
    use wire::WireAnswer;

    let sam = person("Sam");
    let diary = sam.add(&sam.folder("Diary", &game(72)));
    let build = build_of(&sam, diary);
    let eve = absent_friend(&sam, "Eve");
    let claims = |number: u64| {
        let claim = wire::Social { versions: vec![(diary, build)], ..offers_this(diary, build, "") };
        let wire::Reply::Social(told) = says(&sam, eve, number, claim) else { panic!("no answer") };
        told
    };
    // As if it had said so in the list of what it offers, too.
    book(sam.inner()).change(|records| _ = records.offered.entry(eve).or_default().insert(diary)).unwrap();
    let heard = claims(1);
    assert_eq!(heard.answers.iter().map(|(_, answer)| *answer).collect::<Vec<_>>(), [WireAnswer::Received]);
    assert!(heard.versions.is_empty());
    assert!(sam.engine.friend_versions(diary).unwrap().is_empty(), "nor is its claim believed");
    // The user sees what is true.
    assert_eq!(sam.engine.incoming_offers().unwrap()[0].state, IncomingState::HasIt);

    // Shared between the two, it is told, unless the user is against it.
    sam.inner().db.share_with(diary, SharedWith::Friend(eve)).unwrap();
    refresh(sam.inner()).unwrap();
    let heard = claims(2);
    assert_eq!((heard.answers[0].1, heard.versions), (WireAnswer::HasIt, vec![(diary, build)]));
    assert_eq!(sam.engine.friend_versions(diary).unwrap().len(), 1);
    let settings = sam.engine.settings().unwrap();
    sam.engine.save_settings(udm_api::Settings { tell_installed_version: false, ..settings }).unwrap();
    let heard = claims(3);
    assert_eq!((heard.answers[0].1, heard.versions), (WireAnswer::Received, Vec::new()));
    assert_eq!(sam.engine.incoming_offers().unwrap()[0].state, IncomingState::HasIt);
}

#[test]
fn of_two_offers_the_newer_counts_and_a_group_that_gives_an_item_up_ends_its_offer() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(73)));
    accept(&alex, &sam, None);
    let crew = alex.engine.create_group("Crew").unwrap();
    accept(&alex, &sam, Some(crew));
    let sam_id = id_of(&sam);
    sam.engine.close();

    let to_all = offer_to(&alex, item, to_group(crew));
    let to_him = offer_to(&alex, item, to_friend(sam_id));
    assert_eq!(told(&alex, sam_id).offers.iter().map(|offer| offer.id).collect::<Vec<_>>(), [to_him]);
    let people = |id| {
        let offers = alex.engine.offers().unwrap();
        offers.iter().find(|offer| offer.id == id).map(|offer| offer.people.len())
    };
    assert_eq!((people(to_him), people(to_all)), (Some(1), Some(0)));
    // An answer to the other one is an answer to nothing.
    says(&alex, sam_id, 1, answers(to_all, wire::WireAnswer::HasIt));
    assert_eq!(state_for(&alex, sam_id), udm_api::OfferState::NotReached);

    alex.engine.withdraw_offer(to_him).unwrap();
    assert_eq!(people(to_all), Some(1), "the offer to the group is still open");
    // One to everybody covers him, so the one to him alone is over.
    offer_to(&alex, item, to_friend(sam_id));
    let last = offer_to(&alex, item, to_group(crew));
    let left: Vec<OfferId> = alex.engine.offers().unwrap().iter().map(|offer| offer.id).collect();
    assert_eq!(left, [last]);
    assert!(facts(alex.inner()).unwrap().may_download(sam_id, item));

    // As an admin would.
    let action = udm_sharing::Action::WithdrawCollection { collection: item };
    groups::append(alex.inner(), &identity(alex.inner()).unwrap(), crew, action).unwrap();
    refresh(alex.inner()).unwrap();
    assert!(!facts(alex.inner()).unwrap().may_download(sam_id, item));
    assert!(alex.engine.offers().unwrap().is_empty());
}

#[test]
fn an_offer_taken_back_leaves_the_list_of_a_group_unless_somebody_else_gives_the_item() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(74)));
    let crew = alex.engine.create_group("Crew").unwrap();
    accept(&alex, &sam, Some(crew));
    let sam_id = id_of(&sam);
    sam.engine.close();
    let listed = || offers::is_listed(&facts(alex.inner()).unwrap(), crew, item);

    let offer = offer_to(&alex, item, to_group(crew));
    assert!(listed());
    alex.engine.withdraw_offer(offer).unwrap();
    assert!(!listed());

    let offer = offer_to(&alex, item, to_group(crew));
    book(alex.inner()).change(|records| _ = records.offered.entry(sam_id).or_default().insert(item)).unwrap();
    alex.engine.withdraw_offer(offer).unwrap();
    assert!(listed(), "Sam gives it to the others now");
    assert!(!facts(alex.inner()).unwrap().may_download(sam_id, item), "but Alex does not");
}

#[test]
fn members_who_are_no_friends_cannot_fill_the_records() {
    let (alex, eve) = (person("Alex"), person("Eve"));
    let crew = alex.engine.create_group("Crew").unwrap();
    accept(&alex, &eve, Some(crew));
    let eve_id = id_of(&eve);
    eve.engine.close();
    let me = identity(alex.inner()).unwrap();
    let items: Vec<CollectionId> = (0..40).map(|_| CollectionId::new()).collect();
    for &collection in &items {
        let action = udm_sharing::Action::ShareCollection { collection, name: "x".into() };
        groups::append(alex.inner(), &me, crew, action).unwrap();
    }
    refresh(alex.inner()).unwrap();
    let friend = facts(alex.inner()).unwrap().friends.contains_key(&eve_id);
    assert!(!friend);

    let one = |collection| wire::WireOffer {
        id: OfferId::new(),
        collection,
        build: BuildId([1; 32]),
        text: String::new(),
        gone: false,
    };
    // One item twice, one that is not the group's, and more than there is room for.
    let mut offers = vec![one(items[0]), one(items[0]), one(CollectionId::new())];
    offers.extend(items[1..].iter().copied().map(one));
    says(&alex, eve_id, 1, wire::Social { offers, ..wire::Social::default() });
    let kept = || ledger(alex.inner()).read(|ledger| ledger.received.clone()).unwrap();
    assert_eq!(kept().len(), 32);
    let different: BTreeSet<CollectionId> = kept().iter().map(|offer| offer.collection).collect();
    assert!(different.len() == 32 && different.iter().all(|item| items.contains(item)));

    // What is not the group's any more is none of her business.
    for &collection in &items[..20] {
        let action = udm_sharing::Action::WithdrawCollection { collection };
        groups::append(alex.inner(), &me, crew, action).unwrap();
    }
    refresh(alex.inner()).unwrap();
    assert!(kept().iter().all(|offer| items[20..].contains(&offer.collection)));
    alex.engine.remove_member(crew, eve_id).unwrap();
    assert!(kept().is_empty());
}

#[test]
fn a_wrong_clock_neither_keeps_an_offer_for_ever_nor_ends_it_early() {
    let alex = person("Alex");
    let item = alex.add(&alex.folder("Game", &game(75)));
    let sam = absent_friend(&alex, "Sam");
    let offer = offer_to(&alex, item, to_friend(sam));
    says(&alex, sam, 1, answers(offer, wire::WireAnswer::NotNow));
    let answered = |at: i64| {
        ledger(alex.inner()).change(|ledger| {
            ledger.sent[0].answered = Some(at);
            ledger.sent[0].answers.get_mut(&sam).unwrap().1 = at;
        })
    };
    // The clock was years ahead when that was written down.
    answered(now_unix() + 500_000_000).unwrap();
    assert_eq!(alex.engine.offers().unwrap().len(), 1);
    let since = ledger(alex.inner()).read(|ledger| ledger.sent[0].answered.unwrap()).unwrap();
    assert!(since <= now_unix());
    says(&alex, sam, 2, answers(offer, wire::WireAnswer::NotNow));
    assert!(alex.engine.offers().unwrap()[0].people[0].heard.unwrap() <= now_unix());

    answered(now_unix() - 15 * 86_400).unwrap();
    assert!(alex.engine.offers().unwrap().is_empty());
    assert!(!facts(alex.inner()).unwrap().may_download(sam, item));
}

#[test]
fn sharing_goes_on_without_the_records_of_offers() {
    let mut alex = person("Alex");
    let item = alex.add(&alex.folder("Game", &game(76)));
    let sam = absent_friend(&alex, "Sam");
    offer_to(&alex, item, to_friend(sam));
    alex.engine.close();
    std::fs::write(alex.config.data_dir.join("offers.dat"), b"damaged").unwrap();
    alex.reopen();
    assert_eq!(alex.engine.friends().unwrap().len(), 1);
    assert!(alex.engine.offers().unwrap().is_empty());
    assert!(!facts(alex.inner()).unwrap().may_download(sam, item), "access ends with the offer");
    offer_to(&alex, item, to_friend(sam));
}

#[test]
fn there_is_room_for_a_new_offer_once_an_old_one_is_answered() {
    let alex = person("Alex");
    let item = alex.add(&alex.folder("Game", &game(77)));
    let sam = absent_friend(&alex, "Sam");
    offer_to(&alex, item, to_friend(sam));
    let build = build_of(&alex, item);
    ledger(alex.inner())
        .change(|ledger| {
            let first = ledger.sent.remove(0);
            for _ in 0..wire::MAX_OFFERS {
                ledger.sent.push(ledger::Sent { id: OfferId::new(), collection: CollectionId::new(), ..first.clone() });
            }
        })
        .unwrap();
    let request = || udm_api::OfferRequest {
        item,
        build,
        audience: vec![to_friend(sam)],
        invitation: None,
        follows: Vec::new(),
        text: None,
        allow_uploads: true,
    };
    assert_eq!(alex.engine.offer(request()).unwrap_err().kind(), ErrorKind::NotPossible);
    ledger(alex.inner()).change(|ledger| ledger.sent[5].answered = Some(now_unix())).unwrap();
    alex.engine.offer(request()).unwrap();
    assert_eq!(ledger(alex.inner()).read(|ledger| ledger.sent.len()).unwrap(), wire::MAX_OFFERS);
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
    alex.inner().db.set_installed_state(installation.id, Some(build), None, Some(build), None).unwrap();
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

/// Its publisher corrects what a version is called before anybody could get it,
/// and is then the first who has it.
#[test]
fn a_followed_version_that_is_released_anew_while_nobody_has_it_is_told_of_once() {
    let sam = person("Sam");
    let item = sam.add(&sam.folder("Game", &game(904)));
    let (pat, build) = (absent_friend(&sam, "Pat"), BuildId([1; 32]));
    book(sam.inner()).change(|records| _ = records.trusted_friends.insert((pat, item))).unwrap();
    refresh(sam.inner()).unwrap();
    let following = udm_api::Following { publisher: pat, mode: udm_api::FollowMode::Notify };
    sam.engine.follow(item, following).unwrap();
    let mut events = sam.engine.subscribe();
    let mut told = || {
        let events = std::iter::from_fn(|| events.try_recv().ok());
        events.filter(|event| matches!(event, Event::VersionOffered { .. })).count()
    };
    let arrival = awaited::Arrival { collection: item, build, publisher: pat };
    awaited::arrived(sam.inner(), arrival).unwrap();
    awaited::look_again(sam.inner()).unwrap();
    assert_eq!(told(), 0);
    sam.inner().db.set_offers(item, pat, &[build], now_unix()).unwrap();
    awaited::arrived(sam.inner(), arrival).unwrap();
    awaited::look_again(sam.inner()).unwrap();
    assert_eq!(told(), 1);
}
