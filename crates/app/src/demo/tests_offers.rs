use udm_api::*;

use super::{DemoBackend, seed};
use crate::cli::DemoState;

fn meridian(backend: &DemoBackend) -> CollectionId {
    let library = backend.library().unwrap();
    library.iter().find(|item| item.name == "Project Meridian").unwrap().id
}

#[test]
fn the_samples_hold_an_offer_from_robin_and_one_with_mixed_answers() {
    let backend = DemoBackend::manual(DemoState::Full);
    let incoming = backend.incoming_offers().unwrap();
    assert!(incoming.iter().any(|offer| offer.from.name == "Robin" && offer.state == IncomingState::Open));
    assert!(incoming.iter().any(|offer| matches!(offer.folder, OfferedFolder::LooksLike(_))));
    assert!(incoming.iter().any(|offer| offer.folder == OfferedFolder::NotHere));

    let offers = backend.offers().unwrap();
    let states: Vec<OfferState> = offers[0].people.iter().map(|person| person.state).collect();
    assert!(matches!(
        states[..],
        [OfferState::HasIt, OfferState::Getting { done_bytes: 1.., .. }, OfferState::NotReached]
    ));
    assert!(!offers[0].is_answered());

    let theirs = backend.friend_versions(meridian(&backend)).unwrap();
    assert_eq!(theirs.len(), 3);
    assert!(DemoBackend::manual(DemoState::Empty).incoming_offers().unwrap().is_empty());
}

#[test]
fn a_new_offer_replaces_the_one_to_the_same_people_and_can_be_taken_back() {
    let backend = DemoBackend::manual(DemoState::Full);
    let item = meridian(&backend);
    let old = backend.offers().unwrap()[0].clone();
    let build = backend.item(item).unwrap().versions.iter().find(|version| version.is_current).unwrap().build;
    let request = OfferRequest {
        item,
        build,
        audience: old.audience,
        invitation: None,
        follows: Vec::new(),
        text: None,
        allow_uploads: true,
    };
    let id = backend.offer(request).unwrap();
    let offers = backend.offers().unwrap();
    assert!(offers.iter().any(|offer| offer.id == id) && offers.iter().all(|offer| offer.id != old.id));
    backend.withdraw_offer(id).unwrap();
    assert_eq!(backend.withdraw_offer(id).unwrap_err().kind(), ErrorKind::NotFound);
}

#[test]
fn not_now_stays_and_getting_an_offered_version_ends_with_having_it() {
    let backend = DemoBackend::manual(DemoState::Full);
    let offer = backend.incoming_offers().unwrap().into_iter().find(|offer| offer.from.id == seed::device(1)).unwrap();
    backend.answer_offer(offer.id, OfferAnswer::NotNow).unwrap();
    let state = || backend.incoming_offers().unwrap().into_iter().find(|now| now.id == offer.id).unwrap().state;
    assert_eq!(state(), IncomingState::NotNow);

    backend.preview_update(UpdateSource::Version { item: offer.item, build: offer.version.build }).unwrap();
    backend.advance(600.0);
    let preview = backend.jobs().unwrap().into_iter().find_map(|job| match job.state {
        JobState::Completed(JobOutcome::Preview(preview)) if job.collection == Some(offer.item) => Some(preview),
        _ => None,
    });
    backend
        .install(InstallRequest {
            preview: preview.unwrap().id,
            keep_previous: true,
            conflicts: ConflictChoice::KeepCopies,
        })
        .unwrap();
    assert_eq!(state(), IncomingState::Getting);
    backend.advance(600.0);
    assert_eq!(state(), IncomingState::HasIt);
}
