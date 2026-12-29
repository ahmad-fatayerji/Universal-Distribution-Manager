//! What others are told is one state of things, however many threads are at it,
//! and what they were told before does not make an offer news again.

use std::collections::HashSet;

use udm_api::{IncomingState, OfferAnswer, RelationChoice};
use udm_sharing::MetadataBundle;

use super::*;

fn offered_to(test: &TestEngine, device: DeviceId) -> Vec<OfferId> {
    told(test, device).offers.iter().map(|offer| offer.id).collect()
}

/// Alex with an item, a group, and Sam in both, who is away.
fn sam_is_away() -> (TestEngine, DeviceId, GroupId, CollectionId) {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(900)));
    accept(&alex, &sam, None);
    let crew = alex.engine.create_group("Crew").unwrap();
    accept(&alex, &sam, Some(crew));
    let device = id_of(&sam);
    sam.engine.close();
    (alex, device, crew, item)
}

/// This is how a message is prepared while something changes: who may have what
/// was looked up before, the records are read after.
#[test]
fn a_message_that_is_prepared_during_a_change_says_what_was_true_before_it() {
    let (alex, sam, crew, item) = sam_is_away();
    let told_before = |change: &dyn Fn()| {
        let here = social::Here::new(alex.inner()).unwrap();
        change();
        let told = here.snapshot(sam).unwrap().expect("sharing was on");
        told.offers.iter().map(|offer| offer.id).collect::<Vec<_>>()
    };
    let first = offer_to(&alex, item, to_friend(sam));
    assert_eq!(offered_to(&alex, sam), [first]);

    assert_eq!(told_before(&|| _ = offer_to(&alex, item, to_friend(sam))), [first], "offered again");
    let second = offered_to(&alex, sam);
    assert!(second.len() == 1 && second != [first]);
    assert_eq!(told_before(&|| _ = offer_to(&alex, item, to_group(crew))), second, "to others, too");
    let third = offered_to(&alex, sam);
    assert!(third.len() == 1 && third != second);
    let sharing = |on: bool| {
        let settings = alex.engine.settings().unwrap();
        alex.engine.save_settings(udm_api::Settings { sharing_enabled: on, ..settings }).unwrap();
    };
    assert_eq!(told_before(&|| sharing(false)), third, "sharing switched off");
    assert!(social::Here::new(alex.inner()).unwrap().snapshot(sam).unwrap().is_none(), "nothing, not no offers");
    sharing(true);
    assert_eq!(offered_to(&alex, sam), third);
    assert_eq!(told_before(&|| alex.engine.withdraw_offer(third[0]).unwrap()), third, "taken back");
    assert!(offered_to(&alex, sam).is_empty());

    // The records are ahead until everybody goes by them.
    let fourth = offer_to(&alex, item, to_friend(sam));
    ledger(alex.inner()).change(|ledger| ledger.sent[0].id = OfferId::new()).unwrap();
    assert_eq!(offered_to(&alex, sam), [fourth]);
    refresh(alex.inner()).unwrap();
    assert!(!offered_to(&alex, sam).contains(&fourth));
}

#[test]
fn an_offer_is_never_out_of_sight_while_it_is_made_again_for_others() {
    let (alex, sam, crew, item) = sam_is_away();
    offer_to(&alex, item, to_friend(sam));
    let sees_sam = |offer: &Offer| offer.people.iter().any(|to| to.who.id == sam);
    std::thread::scope(|scope| {
        let changes = scope.spawn(|| {
            for _ in 0..12 {
                // Covers the one to Sam alone, and adds the item to the group.
                let to_all = offer_to(&alex, item, to_group(crew));
                let to_sam = offer_to(&alex, item, to_friend(sam));
                // Takes it out of the group again.
                alex.engine.withdraw_offer(to_all).unwrap();
                assert_eq!(offered_to(&alex, sam), [to_sam]);
            }
        });
        // Whatever may ask at any time, as often as there is time for it.
        let watch = |look: &dyn Fn() -> bool| {
            while !changes.is_finished() {
                assert!(look());
            }
        };
        std::thread::scope(|scope| {
            scope.spawn(|| watch(&|| rebuild(alex.inner()).unwrap().offered_to(sam).len() == 1));
            scope.spawn(|| watch(&|| offered_to(&alex, sam).len() == 1));
            scope.spawn(|| watch(&|| alex.engine.offers().unwrap().iter().any(sees_sam)));
            // Something else changes all the time.
            scope.spawn(|| watch(&|| refresh(alex.inner()).is_ok()));
        });
    });
}

/// Something else changed at the same time and took longer to see it through.
#[test]
fn who_was_looked_up_before_an_offer_was_made_does_not_end_it() {
    let (alex, sam, crew, item) = sam_is_away();
    let before = facts(alex.inner()).unwrap();
    let offer = offer_to(&alex, item, to_group(crew));
    leave_behind(alex.inner(), &before).unwrap();
    refresh(alex.inner()).unwrap();
    assert_eq!(offered_to(&alex, sam), [offer]);
}

/// The same on the other side.
#[test]
fn who_was_looked_up_before_an_offer_came_does_not_forget_it() {
    let (sam, item, build) = listener();
    let before = facts(sam.inner()).unwrap();
    let eve = absent_friend(&sam, "Eve");
    says(&sam, eve, 1, offers_this(item, build(1), ""));
    let now = facts(sam.inner()).unwrap();
    let use_these = |facts: &Arc<Facts>| *sam.inner().sharing.facts.write() = Some(facts.clone());
    use_these(&before);
    std::thread::scope(|scope| {
        let looks = |_: &ledger::Ledger| {
            scope.spawn(|| social::forget_strangers(sam.inner()).unwrap());
            // Long enough for it to have looked.
            std::thread::sleep(Duration::from_millis(300));
            use_these(&now);
        };
        ledger(sam.inner()).read(looks).unwrap();
    });
    assert_eq!(sam.engine.incoming_offers().unwrap().len(), 1);
}

/// Of two messages the one with the greater number counts. So it has its number
/// before it looks at anything, or it could undo one that was begun after a
/// change and was ready sooner.
#[test]
fn a_message_is_numbered_before_it_is_known_what_it_says() {
    let (alex, sam, _, item) = sam_is_away();
    let offer = offer_to(&alex, item, to_friend(sam));
    let social = &alex.inner().sharing.social;
    let before = social.begun();
    let message = std::thread::scope(|scope| {
        let message = ledger(alex.inner()).read(|_| {
            // It cannot be ready before the records can be read.
            let message = scope.spawn(|| social::outgoing(alex.inner(), sam).unwrap().unwrap());
            wait_for("the message to have its number", || (social.begun() > before).then_some(()));
            message
        });
        message.unwrap().join().unwrap()
    });
    assert_eq!((message.number, message.offers[0].id), (before + 1, offer));
}

/// Preparing one can take longer than everything that happens meanwhile, and
/// then it says something that nobody will look at again.
#[test]
fn a_message_that_was_ready_too_late_is_put_right() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(903)));
    accept(&alex, &sam, None);
    let (from, to) = (id_of(&alex), id_of(&sam));
    let offer = offer_to(&alex, item, to_friend(to));
    let is_offered = |wanted: bool| (sam.engine.incoming_offers().unwrap().is_empty() != wanted).then_some(());
    wait_for("the offer", || is_offered(true));
    // Or it would ask what this is, and hear that there is no such offer.
    sam.engine.link_shared_item(item, LinkTarget::NewFolder(sam.path("Game"))).unwrap();
    let said = social::Here::new(alex.inner()).unwrap().snapshot(to).unwrap().unwrap();
    alex.engine.withdraw_offer(offer).unwrap();
    wait_for("it to be taken back", || is_offered(false));
    let social = &alex.inner().sharing.social;
    wait_for("nothing more to be said", || {
        let before = social.begun();
        std::thread::sleep(Duration::from_secs(2));
        (social.begun() == before).then_some(())
    });

    // As if it had not been taken back.
    let late = social.says(to, social.begin(), said).unwrap();
    social::apply(sam.inner(), from, late).unwrap();
    wait_for("the truth", || is_offered(false));
}

#[test]
fn what_an_offer_gave_ends_with_it_also_for_requests_that_were_let_in_before() {
    let (alex, sam, _, item) = sam_is_away();
    let build = build_of(&alex, item);
    let note = VersionEdit { number: Some("1".into()), ..VersionEdit::default() };
    alex.engine.edit_version(item, build, note).unwrap();
    let port = node::Port::new(alex.inner());
    let gets = || (port.manifest(&sam, item, build).unwrap().is_some(), port.blobs(&sam, item).is_some());
    let offer = offer_to(&alex, item, to_friend(sam));
    assert_eq!(gets(), (true, true));
    let before = facts(alex.inner()).unwrap();
    // `authorize` said yes just before.
    alex.engine.withdraw_offer(offer).unwrap();
    assert_eq!(gets(), (false, false));
    // Nor does an item that was offered pass for one that is shared.
    assert!(serve::offering(alex.inner(), item).unwrap().card.as_ref().unwrap().metadata.is_some());
    let (cards, _) = exchange::page(alex.inner(), &before, sam, None, wire::ROOM).unwrap();
    let told = MetadataBundle::receive(cards[0].metadata.as_ref().unwrap(), &HashSet::from([build]), now_unix());
    let told = told.unwrap();
    assert!(cards.len() == 1 && told.claims.is_empty() && told.relations.is_empty());
}

/// Neither that there is a newer version nor what one is called that nobody got.
#[test]
fn whoever_is_offered_a_version_hears_only_which_of_those_that_others_know_it_follows() {
    let alex = person("Alex");
    let item = alex.add(&alex.folder("Game", &game(900)));
    let mut builds = vec![build_of(&alex, item)];
    for seed in [911, 912, 913] {
        game(seed).write_to(&alex.path("Game"));
        alex.done(alex.engine.scan(item).unwrap());
        let versions = alex.engine.versions(item).unwrap();
        builds.push(versions.iter().find(|version| version.is_current).unwrap().build);
        let [.., older, newer] = builds[..] else { unreachable!("there are two") };
        alex.engine.relate_versions(item, newer, RelationChoice::Newer, older).unwrap();
    }
    let [first, second, third, private] = builds[..] else { panic!("{builds:?}") };
    for build in [first, second, third] {
        alex.inner().db.record_version(item, build, VersionEvent::Shared, now_unix()).unwrap();
    }
    items::content_changed(alex.inner(), item);
    serve::offering(alex.inner(), item).unwrap();
    let told = |build| {
        let signed = cards::order_of(alex.inner(), item, build).unwrap().unwrap();
        let told = MetadataBundle::receive(&signed, &builds.iter().copied().collect(), now_unix()).unwrap();
        assert!(told.claims.is_empty());
        let mut steps: Vec<_> = told.relations.iter().map(|step| (step.subject, step.object)).collect();
        steps.sort_unstable();
        steps
    };
    let mut wanted = Vec::new();
    assert_eq!(told(first), wanted);
    for step in [(second, first), (third, second)] {
        wanted.push(step);
        wanted.sort_unstable();
        assert_eq!(told(step.0), wanted);
    }
    // Until it is offered itself.
    wanted.push((private, third));
    wanted.sort_unstable();
    assert_eq!(told(private), wanted);
}

#[test]
fn nothing_is_told_about_an_item_under_its_former_id() {
    let (alex, eve) = (person("Alex"), person("Eve"));
    let sam = absent_friend(&alex, "Sam");
    accept(&eve, &alex, None);
    let theirs = eve.add(&eve.folder("Game", &game(901)));
    share_with(&eve, theirs, &alex, "1");
    offered(&alex, theirs);
    let folder = alex.folder("Game", &game(901));
    let item = alex.add(&folder);
    offer_to(&alex, item, to_friend(sam));
    assert_eq!(offered_to(&alex, sam).len(), 1);
    alex.engine.link_shared_item(theirs, LinkTarget::ExistingFolder(folder)).unwrap();
    assert!(offered_to(&alex, sam).is_empty() && alex.engine.offers().unwrap().is_empty());
    assert!(!facts(alex.inner()).unwrap().may_download(sam, item));
}

/// Sam, who knows version `n` of an item, for the numbers used here.
fn listener() -> (TestEngine, CollectionId, impl Fn(u8) -> BuildId) {
    let sam = person("Sam");
    let item = sam.add(&sam.folder("Game", &game(902)));
    for n in 1..=3 {
        sam.inner().db.record_version(item, BuildId([n; 32]), VersionEvent::Seen, now_unix()).unwrap();
    }
    (sam, item, |n| BuildId([n; 32]))
}

#[test]
fn an_offer_that_was_left_out_for_a_moment_comes_back_as_it_was() {
    let (sam, item, build) = listener();
    let eve = absent_friend(&sam, "Eve");
    let mut events = sam.engine.subscribe();
    let only = || {
        let mut offers = sam.engine.incoming_offers().unwrap();
        assert_eq!(offers.len(), 1);
        offers.remove(0)
    };
    says(&sam, eve, 1, offers_this(item, build(1), "Look"));
    assert_eq!(notes(&mut events), 1);
    let first = only();
    sam.engine.answer_offer(first.id, OfferAnswer::NotNow).unwrap();

    // Taken back, for all anybody here can know.
    says(&sam, eve, 2, wire::Social::default());
    assert!(sam.engine.incoming_offers().unwrap().is_empty());
    assert_eq!(sam.engine.answer_offer(first.id, OfferAnswer::NotNow).unwrap_err().kind(), ErrorKind::NotFound);
    let again = offers_this(item, build(1), "Look again");
    let theirs = again.offers[0].id;
    let wire::Reply::Social(reply) = says(&sam, eve, 3, again) else { panic!("no answer") };
    assert_eq!(reply.answers, [(theirs, wire::WireAnswer::NotNow)]);
    assert_eq!((only().id, only().state), (first.id, IncomingState::NotNow));
    assert_eq!(only().text.as_deref(), Some("Look again"));
    assert_eq!(notes(&mut events), 0);

    // What is offered after a while is offered anew.
    says(&sam, eve, 4, wire::Social::default());
    sam.inner().sharing.social.time_is_up();
    says(&sam, eve, 5, offers_this(item, build(1), ""));
    assert_eq!((only().state, notes(&mut events)), (IncomingState::Open, 1));
    assert_ne!(only().id, first.id);

    // So is a version that another one had replaced: somebody chose it again.
    sam.engine.answer_offer(only().id, OfferAnswer::NotNow).unwrap();
    says(&sam, eve, 6, offers_this(item, build(2), ""));
    says(&sam, eve, 7, offers_this(item, build(1), ""));
    assert_eq!((only().state, notes(&mut events)), (IncomingState::Open, 2));
    // Also if nothing was offered in between.
    sam.engine.answer_offer(only().id, OfferAnswer::NotNow).unwrap();
    says(&sam, eve, 8, wire::Social::default());
    says(&sam, eve, 9, offers_this(item, build(2), ""));
    says(&sam, eve, 10, offers_this(item, build(1), ""));
    assert_eq!((only().state, notes(&mut events)), (IncomingState::Open, 2));

    // Nothing is remembered of somebody who was blocked.
    sam.engine.answer_offer(only().id, OfferAnswer::NotNow).unwrap();
    says(&sam, eve, 11, wire::Social::default());
    sam.engine.set_blocked(eve, true).unwrap();
    sam.engine.set_blocked(eve, false).unwrap();
    says(&sam, eve, 12, offers_this(item, build(1), ""));
    assert_eq!(only().state, IncomingState::Open);
}

#[test]
fn an_answer_is_not_lost_with_a_message_that_could_not_be_written_down() {
    let (sam, item, build) = listener();
    let eve = absent_friend(&sam, "Eve");
    says(&sam, eve, 1, offers_this(item, build(1), ""));
    let first = sam.engine.incoming_offers().unwrap().remove(0);
    sam.engine.answer_offer(first.id, OfferAnswer::NotNow).unwrap();
    says(&sam, eve, 2, wire::Social::default());
    // It is in the way of every new file.
    let in_the_way = sam.config.data_dir.join("offers.tmp");
    std::fs::create_dir(&in_the_way).unwrap();
    let again = offers_this(item, build(1), "");
    assert!(matches!(says(&sam, eve, 3, again.clone()), wire::Reply::Later));
    std::fs::remove_dir(&in_the_way).unwrap();
    // Eve tries once more.
    says(&sam, eve, 4, again);
    let offers = sam.engine.incoming_offers().unwrap();
    assert_eq!((offers[0].id, offers[0].state), (first.id, IncomingState::NotNow));
}

#[test]
fn what_was_said_to_an_offer_is_told_once_more_when_it_is_made_again() {
    let (sam, item, build) = listener();
    let eve = absent_friend(&sam, "Eve");
    let numbered = |number: u64, social: wire::Social| wire::Social { number, ..social };
    let first = offers_this(item, build(1), "");
    assert!(social::apply(sam.inner(), eve, numbered(1, first.clone())).unwrap(), "it is new");
    assert!(!social::apply(sam.inner(), eve, numbered(2, first)).unwrap(), "it is known, and Eve knows that");
    // She does not know yet that the answer to the first one is for this, too.
    assert!(social::apply(sam.inner(), eve, numbered(3, offers_this(item, build(1), ""))).unwrap());
}

#[test]
fn offers_that_are_missing_cannot_fill_the_memory() {
    let (sam, _, _) = listener();
    let eve = absent_friend(&sam, "Eve");
    let build = BuildId([1; 32]);
    for number in 1..=8 {
        let items: Vec<CollectionId> = (0..wire::MAX_OFFERS).map(|_| CollectionId::new()).collect();
        let one =
            |collection| wire::WireOffer { id: OfferId::new(), collection, build, text: String::new(), gone: false };
        let offers = items.into_iter().map(one).collect();
        social::apply(sam.inner(), eve, wire::Social { number, offers, ..wire::Social::default() }).unwrap();
        // As if all of them had been described and shown.
        ledger(sam.inner()).change(|ledger| ledger.received.iter_mut().for_each(|o| o.announced = true)).unwrap();
    }
    assert!(sam.inner().sharing.social.missing() <= 256);
}
