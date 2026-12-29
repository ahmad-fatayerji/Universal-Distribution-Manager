use udm_api::*;

use super::DemoBackend;
use crate::cli::DemoState;

fn demo() -> DemoBackend {
    DemoBackend::manual(DemoState::Full)
}

fn standing(backend: &DemoBackend, text: &str) -> InvitationStanding {
    backend.inspect_invitation(text).unwrap().standing
}

/// Friends, members of every group and whether sharing is on.
fn seen(backend: &DemoBackend) -> (usize, Vec<usize>, bool) {
    let groups = backend.groups().unwrap().into_iter().map(|group| group.members.len()).collect();
    (backend.friends().unwrap().len(), groups, backend.settings().unwrap().sharing_enabled)
}

fn open(backend: &DemoBackend) -> Vec<IssuedInvitation> {
    backend.invitations().unwrap().into_iter().filter(|invitation| invitation.used_by.is_none()).collect()
}

#[test]
fn the_samples_hold_an_open_invitation_with_an_offer_and_a_used_one() {
    let backend = demo();
    let listed = backend.invitations().unwrap();
    assert!(listed.iter().any(|invitation| invitation.used_by.is_some()));
    let waiting = open(&backend)[0].id;
    let offers = backend.offers().unwrap();
    let offer = offers.iter().find(|offer| offer.invitation == Some(waiting)).unwrap();
    assert!(offer.audience.is_empty() && offer.people.is_empty() && !offer.is_answered());
    assert!(DemoBackend::manual(DemoState::Empty).invitations().unwrap().is_empty());
}

#[test]
fn an_own_invitation_looks_real_and_is_never_accepted() {
    let backend = demo();
    for group in [None, Some(backend.groups().unwrap()[0].id)] {
        let made = backend.create_invitation(group, Role::Member).unwrap();
        assert!(made.text.len() > 300 && made.text.starts_with("udm1"));
        assert!(made.text.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
        let mut settings = backend.settings().unwrap();
        settings.sharing_enabled = false;
        backend.save_settings(settings).unwrap();
        let before = seen(&backend);
        let pasted = format!("Get versions of my folders with UDM:\n{}\nsee you", made.text);
        for text in [made.text.clone(), pasted] {
            assert_eq!(standing(&backend, &text), InvitationStanding::Own);
            assert_eq!(backend.accept_invitation(&text).unwrap_err().kind(), ErrorKind::NotPossible);
        }
        assert_eq!(seen(&backend), before);
        assert_eq!(backend.invitation(made.id).unwrap().text, made.text);
    }
}

#[test]
fn friends_members_and_the_blocked_are_told_apart_and_nothing_changes() {
    let backend = demo();
    let before = seen(&backend);
    let expected = [
        ("udm1-robin", InvitationStanding::Friend),
        ("udm1-crew", InvitationStanding::Member),
        ("udm1-priya", InvitationStanding::Blocked),
    ];
    for (text, wanted) in expected {
        assert_eq!(standing(&backend, &format!("here: {text} bye")), wanted, "{text}");
        assert_eq!(backend.accept_invitation(text).unwrap_err().kind(), ErrorKind::NotPossible);
    }
    assert_eq!(seen(&backend), before);
    assert_eq!(standing(&backend, "udm1-friend"), InvitationStanding::Acceptable);
    backend.accept_invitation("udm1-friend").unwrap();
    backend.advance(60.0);
    assert_eq!(standing(&backend, "udm1-friend"), InvitationStanding::Friend);
    let words = |text: &str| backend.inspect_invitation(text).unwrap_err().kind();
    assert_eq!(words("see you on friday"), ErrorKind::Malformed);
    assert_eq!(words(&"a".repeat(70_000)), ErrorKind::LimitExceeded);
}

#[test]
fn an_offer_goes_to_whoever_uses_the_invitation_it_waits_for() {
    let backend = demo();
    let library = backend.library().unwrap();
    let item = library.iter().find(|item| item.name == "Project Meridian").unwrap().id;
    let build = backend.versions(item).unwrap().into_iter().find(|version| version.is_current).unwrap().build;
    let made = backend.create_invitation(None, Role::Member).unwrap();
    let request = OfferRequest {
        item,
        build,
        audience: Vec::new(),
        invitation: Some(made.id),
        follows: Vec::new(),
        text: None,
        allow_uploads: true,
    };
    let id = backend.offer(request).unwrap();
    backend.advance(120.0);
    let offer = backend.offers().unwrap().into_iter().find(|offer| offer.id == id).unwrap();
    assert_eq!((offer.invitation, offer.people.len()), (None, 1));
    let who = &offer.people[0].who;
    assert!(backend.friends().unwrap().iter().any(|friend| friend.id == who.id));
    let used = backend.invitations().unwrap().into_iter().find(|invitation| invitation.id == made.id).unwrap();
    assert_eq!(used.used_by.map(|by| by.id), Some(who.id));
    assert_eq!(backend.invitation(made.id).unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(backend.withdraw_invitation(made.id).unwrap_err().kind(), ErrorKind::NotPossible);

    backend.remove_friend(who.id).unwrap();
    assert!(backend.invitations().unwrap().iter().all(|invitation| invitation.id != made.id));
    assert_eq!(standing(&backend, &made.text), InvitationStanding::Own, "it stays one's own");
}

#[test]
fn a_withdrawn_invitation_takes_its_offer_along() {
    let backend = demo();
    let waiting = open(&backend)[0].id;
    backend.withdraw_invitation(waiting).unwrap();
    assert!(open(&backend).is_empty());
    assert!(backend.offers().unwrap().iter().all(|offer| offer.invitation.is_none()));
    assert_eq!(backend.invitation(waiting).unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(backend.withdraw_invitation(waiting).unwrap_err().kind(), ErrorKind::NotFound);
}

#[test]
fn an_offered_version_that_was_removed_is_said_to_be_gone() {
    let backend = demo();
    let library = backend.library().unwrap();
    let item = library.iter().find(|item| item.name == "Project Meridian").unwrap().id;
    let kept = backend.versions(item).unwrap().into_iter().find(|v| !v.is_current && v.kept_bytes > 0).unwrap();
    let friend = backend.friends().unwrap().remove(0);
    let audience = vec![Audience::Friend { id: friend.id, name: friend.name }];
    let request = OfferRequest {
        item,
        build: kept.build,
        audience,
        invitation: None,
        follows: Vec::new(),
        text: None,
        allow_uploads: true,
    };
    let id = backend.offer(request).unwrap();
    let available = || backend.offers().unwrap().into_iter().find(|offer| offer.id == id).unwrap().available;
    assert!(available());
    backend.remove_kept_version(item, kept.build).unwrap();
    backend.advance(600.0);
    assert!(!available());
}
