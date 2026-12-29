//! Invitations made here: listed, copied again, withdrawn, offers that wait for
//! them, and invitations that are not for this device to accept.

use std::fs;

use udm_api::{
    Audience, Backend, ErrorKind, Event, InvitationStanding, JobState, OfferRequest, OfferState, OfferedFolder, Role,
};
use udm_core::testkit::Tree;
use udm_core::{BuildId, CollectionId, DeviceId, InvitationId};
use udm_engine::testing::{TestEngine, wait_for};

use super::support::*;

fn waiting_for(item: CollectionId, build: BuildId, invitation: InvitationId) -> OfferRequest {
    let text = Some("Come and get it".into());
    OfferRequest {
        item,
        build,
        audience: Vec::new(),
        invitation: Some(invitation),
        follows: Vec::new(),
        text,
        allow_uploads: true,
    }
}

fn open_ids(test: &TestEngine) -> Vec<InvitationId> {
    let listed = test.engine.invitations().unwrap().into_iter();
    listed.filter(|invitation| invitation.used_by.is_none()).map(|invitation| invitation.id).collect()
}

#[test]
fn an_offer_waits_for_an_unused_invitation_and_goes_to_whoever_uses_it() {
    let (mut alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(700)));
    let build = current(&alex, item).build;
    let invitation = alex.engine.create_invitation(None, Role::Member).unwrap();
    let id = alex.engine.offer(waiting_for(item, build, invitation.id)).unwrap();

    alex.reopen();
    let sent = alex.engine.offers().unwrap();
    assert_eq!((sent.len(), sent[0].id, sent[0].invitation), (1, id, Some(invitation.id)));
    assert!(sent[0].audience.is_empty() && sent[0].people.is_empty() && !sent[0].is_answered());
    assert_eq!(open_ids(&alex), [invitation.id]);
    assert_eq!(alex.engine.invitation(invitation.id).unwrap().text, invitation.text);

    sam.done(sam.engine.accept_invitation(&invitation.text).unwrap());
    let got = wait_for("the offer", || sam.engine.incoming_offers().unwrap().into_iter().next());
    assert_eq!((got.name.as_str(), got.version.build, got.folder), ("Game", build, OfferedFolder::NotHere));
    assert_eq!(got.text.as_deref(), Some("Come and get it"));
    let sent = wait_for("to hear that it arrived", || {
        let offer = alex.engine.offers().unwrap().into_iter().next()?;
        (offer.people.first()?.state == OfferState::Offered).then_some(offer)
    });
    assert_eq!((sent.id, sent.invitation, sent.people.len()), (id, None, 1));
    assert!(matches!(&sent.audience[..], [Audience::Friend { name, .. }] if name == "Sam"));

    let used = alex.engine.invitations().unwrap();
    assert_eq!(used[0].used_by.as_ref().map(|who| who.name.as_str()), Some("Sam"));
    assert!(used[0].group.is_none());
    assert_eq!(alex.engine.invitation(invitation.id).unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(alex.engine.withdraw_invitation(invitation.id).unwrap_err().kind(), ErrorKind::NotPossible);
}

#[test]
fn an_offer_can_only_wait_for_an_open_invitation_for_a_friend() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(710)));
    let build = current(&alex, item).build;
    let group = alex.engine.create_group("Crew").unwrap();
    let into_group = alex.engine.create_invitation(Some(group), Role::Member).unwrap();
    let used = alex.engine.create_invitation(None, Role::Member).unwrap();
    sam.done(sam.engine.accept_invitation(&used.text).unwrap());
    for id in [into_group.id, used.id, InvitationId([7; 32])] {
        let refused = alex.engine.offer(waiting_for(item, build, id)).unwrap_err();
        assert!(matches!(refused.kind(), ErrorKind::NotPossible | ErrorKind::NotFound), "{refused}");
    }
    assert!(alex.engine.offers().unwrap().is_empty());
}

#[test]
fn a_withdrawn_invitation_is_worthless_and_takes_its_offer_along() {
    let (mut alex, sam) = (person("Alex"), person("Sam"));
    let item = alex.add(&alex.folder("Game", &game(720)));
    let build = current(&alex, item).build;
    let first = alex.engine.create_invitation(None, Role::Member).unwrap();
    let group = alex.engine.create_group("Crew").unwrap();
    let second = alex.engine.create_invitation(Some(group), Role::Publisher).unwrap();
    alex.engine.offer(waiting_for(item, build, first.id)).unwrap();

    alex.reopen();
    let listed = alex.engine.invitations().unwrap();
    assert_eq!(listed.len(), 2);
    let into = listed.iter().find(|found| found.id == second.id).unwrap();
    assert_eq!(into.group, Some((group, "Crew".into())));
    assert_eq!((into.role, into.expires), (Role::Publisher, second.expires));
    assert_eq!(alex.engine.invitation(second.id).unwrap().text, second.text);

    for invitation in [&first, &second] {
        alex.engine.withdraw_invitation(invitation.id).unwrap();
        assert_eq!(alex.engine.invitation(invitation.id).unwrap_err().kind(), ErrorKind::NotFound);
        assert_eq!(alex.engine.withdraw_invitation(invitation.id).unwrap_err().kind(), ErrorKind::NotFound);
        let job = sam.engine.accept_invitation(&invitation.text).unwrap();
        let JobState::Failed(failure) = sam.finish(job) else { panic!("it still works") };
        assert_eq!(failure.kind, ErrorKind::Unauthorized);
    }
    assert!(alex.engine.invitations().unwrap().is_empty());
    assert!(alex.engine.offers().unwrap().is_empty());
    assert!(alex.engine.friends().unwrap().is_empty());
    assert_eq!(alex.engine.groups().unwrap()[0].members.len(), 1);
}

#[test]
fn of_two_who_use_an_invitation_at_once_the_other_learns_that_it_is_gone() {
    let (alex, sam, eve) = (person("Alex"), person("Sam"), person("Eve"));
    let item = alex.add(&alex.folder("Game", &game(730)));
    let build = current(&alex, item).build;
    let invitation = alex.engine.create_invitation(None, Role::Member).unwrap();
    alex.engine.offer(waiting_for(item, build, invitation.id)).unwrap();
    let jobs = [&sam, &eve].map(|guest| guest.engine.accept_invitation(&invitation.text).unwrap());
    let ends = [sam.finish(jobs[0]), eve.finish(jobs[1])];
    let (winner, loser, end) = match &ends {
        [JobState::Completed(_), end] => (&sam, &eve, end),
        [end, JobState::Completed(_)] => (&eve, &sam, end),
        other => panic!("nobody got in: {other:?}"),
    };
    let JobState::Failed(failure) = end else { panic!("both got in") };
    assert_eq!(failure.kind, ErrorKind::Unauthorized);
    assert!(failure.detail.contains("used or taken back"), "{failure:?}");
    assert!(loser.engine.friends().unwrap().is_empty() && loser.engine.incoming_offers().unwrap().is_empty());
    let friends: Vec<_> = alex.engine.friends().unwrap().into_iter().map(|friend| friend.id).collect();
    assert_eq!(friends, [id_of(winner)]);
    wait_for("the offer", || winner.engine.incoming_offers().unwrap().into_iter().next());
}

#[test]
fn a_version_that_is_gone_when_the_invitation_is_used_is_not_promised_until_it_is_back() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let folder = alex.folder("Game", &game(740));
    let item = alex.add(&folder);
    let build = current(&alex, item).build;
    let invitation = alex.engine.create_invitation(None, Role::Member).unwrap();
    alex.engine.offer(waiting_for(item, build, invitation.id)).unwrap();
    let is = |available: bool| {
        wait_for("the version to come or go", || {
            (alex.engine.offers().unwrap()[0].available == available).then_some(())
        });
    };
    is(true);
    let becomes = |tree: Tree| {
        tree.write_to(&folder);
        alex.done(alex.engine.scan(item).unwrap());
    };
    becomes(patched(&game(740), 741));
    is(false);

    let mut events = sam.engine.subscribe();
    sam.done(sam.engine.accept_invitation(&invitation.text).unwrap());
    wait_for("Sam to hear of it", || {
        let offer = alex.engine.offers().unwrap().remove(0);
        offer.people.first().is_some_and(|to| to.state == OfferState::Offered).then_some(())
    });
    assert!(sam.engine.incoming_offers().unwrap().is_empty());
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, Event::OfferReceived { .. }), "there is nothing to get");
    }
    becomes(game(740));
    is(true);
    let got = wait_for("the offer", || sam.engine.incoming_offers().unwrap().into_iter().next());
    assert_eq!(got.version.build, build);
}

#[test]
fn a_message_of_many_megabytes_costs_nothing() {
    let sam = person("Sam");
    let message = "udm1abc ".repeat(4 << 20);
    let refuse = || {
        let started = std::time::Instant::now();
        assert_eq!(sam.engine.inspect_invitation(&message).unwrap_err().kind(), ErrorKind::LimitExceeded);
        assert_eq!(sam.engine.accept_invitation(&message).unwrap_err().kind(), ErrorKind::LimitExceeded);
        started.elapsed()
    };
    // The quickest counts: a busy computer can hold up any one of them.
    let took = (0..5).map(|_| refuse()).min().unwrap();
    assert!(took.as_secs() < 2, "{took:?}");
    assert!(sam.engine.jobs().unwrap().is_empty() && !sam.engine.settings().unwrap().sharing_enabled);
}

#[test]
fn a_chat_message_is_enough_to_accept() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let text = alex.engine.create_invitation(None, Role::Member).unwrap().text;
    let message = format!("Get versions of my folders with UDM:\n{text}\nSee you!");
    let info = sam.engine.inspect_invitation(&message).unwrap();
    assert_eq!((info.from.as_str(), info.standing), ("Alex", InvitationStanding::Acceptable));
    sam.done(sam.engine.accept_invitation(&message).unwrap());
    assert_eq!(sam.engine.friends().unwrap().len(), 1);
}

/// The small files with what is remembered about sharing.
fn records(test: &TestEngine) -> Vec<Option<Vec<u8>>> {
    ["sharing.dat", "offers.dat", "invitations.dat"].map(|name| fs::read(test.config.data_dir.join(name)).ok()).into()
}

/// Refused when read and when accepted, and nothing is different afterwards.
#[track_caller]
fn refuses(test: &TestEngine, text: &str, standing: InvitationStanding) -> udm_api::InvitationInfo {
    let seen = || {
        let friends: Vec<_> = test.engine.friends().unwrap().into_iter().map(|f| (f.id, f.blocked)).collect();
        let groups: Vec<_> = test.engine.groups().unwrap().into_iter().map(|g| (g.id, g.members.len())).collect();
        let me = (test.engine.settings().unwrap().sharing_enabled, test.engine.my_device().unwrap().id);
        (friends, groups, me, records(test))
    };
    let before = seen();
    let jobs = test.engine.jobs().unwrap().len();
    let info = test.engine.inspect_invitation(text).unwrap();
    assert_eq!(info.standing, standing);
    assert_eq!(test.engine.accept_invitation(text).unwrap_err().kind(), ErrorKind::NotPossible);
    assert_eq!(seen(), before);
    assert_eq!(test.engine.jobs().unwrap().len(), jobs);
    info
}

fn sharing_off(test: &TestEngine) {
    let settings = test.engine.settings().unwrap();
    test.engine.save_settings(udm_api::Settings { sharing_enabled: false, ..settings }).unwrap();
}

#[test]
fn nobody_becomes_their_own_friend_or_joins_their_own_group() {
    let mut alex = person("Alex");
    let (first, used) = [(); 2].map(|()| alex.engine.create_invitation(None, Role::Member).unwrap()).into();
    let sam = person("Sam");
    sam.done(sam.engine.accept_invitation(&used.text).unwrap());
    alex.engine.remove_friend(id_of(&sam)).unwrap();
    let group = alex.engine.create_group("Crew").unwrap();
    let for_group = alex.engine.create_invitation(Some(group), Role::Member).unwrap().text;
    sharing_off(&alex);
    // It stays one's own after a restart and also when it is used or withdrawn.
    alex.reopen();
    for text in [&first.text, &used.text, &for_group] {
        refuses(&alex, text, InvitationStanding::Own);
    }
    alex.engine.withdraw_invitation(first.id).unwrap();
    refuses(&alex, &format!("look: {} (mine)", first.text), InvitationStanding::Own);
    assert!(alex.engine.friends().unwrap().is_empty());
    assert_eq!(alex.engine.groups().unwrap()[0].members.len(), 1);
}

#[test]
fn who_is_a_friend_or_member_already_or_blocked_is_not_accepted_again() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    befriend(&alex, &sam);
    let again = alex.engine.create_invitation(None, Role::Member).unwrap().text;
    alex.engine.set_display_name("Somebody Else").unwrap();
    sharing_off(&sam);
    let info = refuses(&sam, &again, InvitationStanding::Friend);
    assert_eq!(info.from_device, id_of(&alex));

    let group = alex.engine.create_group("Crew").unwrap();
    join(&alex, &sam, group, Role::Member);
    let into = alex.engine.create_invitation(Some(group), Role::Publisher).unwrap().text;
    sharing_off(&sam);
    assert_eq!(refuses(&sam, &into, InvitationStanding::Member).group.as_deref(), Some("Crew"));

    sam.engine.set_blocked(id_of(&alex), true).unwrap();
    for text in [&again, &into] {
        refuses(&sam, text, InvitationStanding::Blocked);
    }
}

#[test]
fn a_stranger_who_reads_an_invitation_gets_no_identity_by_it() {
    let alex = person("Alex");
    let sam = person("Sam");
    let text = alex.engine.create_invitation(None, Role::Member).unwrap().text;
    let info = sam.engine.inspect_invitation(&text).unwrap();
    assert_eq!(info.standing, InvitationStanding::Acceptable);
    assert!(!sam.engine.settings().unwrap().sharing_enabled);
    assert_eq!(sam.engine.my_device().unwrap().id, DeviceId([0; 32]), "there is still no key");
    assert!(sam.engine.friends().unwrap().is_empty());
}
