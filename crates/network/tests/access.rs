//! Who gets what: exchange, authorisation and invitations.

mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use support::*;
use udm_core::codec::encode_manifest;
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::version::{MetadataSource, VersionFact};
use udm_core::{
    BlobRef, BlobSource, BuildId, CollectionId, Confidence, ErrorKind, MemoryBlobs, OpContext, VersionClaim,
};
use udm_network::{BuildOffer, CollectionOffer, ConnectionState, Event, Relays, Settings};

#[test]
fn two_devices_exchange_offers_a_manifest_and_blobs() {
    let publisher = Device::new(1);
    // It takes this long to notice that somebody is gone.
    let friend = Device::with(2, Settings { connect_timeout: Duration::from_secs(5), ..settings() });
    let tree = Tree::new()
        .file("game.exe", random_bytes(1, 300_000))
        .file("data/text.txt", "compressible ".repeat(20_000))
        .file("empty", "")
        .dir("saves");
    let manifest = tree.manifest(TEST_CHUNKING);
    let build = manifest.build_id();
    let collection = CollectionId::new();
    publisher.share(&friend, collection, Arc::new(tree.blobs(TEST_CHUNKING)));
    publisher.host.manifests.write().unwrap().insert((collection, build), encode_manifest(&manifest).unwrap());
    let claim = VersionClaim {
        build,
        fact: VersionFact::Number("1.4".into()),
        source: MetadataSource::Person,
        confidence: Confidence::Official,
        contributor: None,
        recorded_unix: 7,
    };
    let offer = BuildOffer { build, total_size: 1, file_count: 3, claims: vec![claim], release: None };
    publisher.host.offered.write().unwrap().extend([
        CollectionOffer { collection, builds: vec![offer] },
        CollectionOffer { collection: CollectionId::new(), builds: Vec::new() },
    ]);

    assert_eq!(friend.node.connection_state(publisher.id()), ConnectionState::Offline);
    friend.node.ping(publisher.id()).unwrap();
    assert_eq!(friend.node.connection_state(publisher.id()), ConnectionState::Direct);

    let offers = friend.node.offers(publisher.id()).unwrap();
    assert_eq!(offers.len(), 1, "the collection that is not authorised is not named");
    let claim = &offers[0].builds[0].claims[0];
    assert_eq!((claim.confidence, claim.contributor), (Confidence::UserConfirmed, Some(publisher.id())));

    let ctx = OpContext::detached();
    let received = friend.node.fetch_manifest(publisher.id(), collection, build, &ctx).unwrap();
    assert_eq!(received, manifest);
    let other = BuildId([9; 32]);
    let missing = friend.node.fetch_manifest(publisher.id(), collection, other, &ctx).unwrap_err();
    assert_eq!(missing.kind(), ErrorKind::NotFound);
    // A source that answers with a different version is not believed.
    publisher.host.manifests.write().unwrap().insert((collection, other), encode_manifest(&manifest).unwrap());
    let wrong = friend.node.fetch_manifest(publisher.id(), collection, other, &ctx).unwrap_err();
    assert_eq!(wrong.kind(), ErrorKind::Corrupted);

    let needed: Vec<BlobRef> =
        received.files.iter().flat_map(|f| &f.chunks).map(|c| BlobRef { hash: c.hash, len: c.len }).collect();
    let landing = Arc::new(MemoryBlobs::new());
    let remote = friend.node.remote_blobs(collection, vec![publisher.id()], landing.clone());
    remote.prepare(&needed, &ctx).unwrap();
    assert_landed(&*landing, &needed);
    assert!(needed.iter().all(|b| remote.contains(b) && remote.read(b).is_ok()));
    let status = remote.status();
    assert_eq!((status.done_bytes, status.active_peers), (status.total_bytes, 0));

    assert_eq!(friend.node.sync(publisher.id(), vec![1, 2, 3]).unwrap(), [3, 2, 1]);
    // A question it does not know is no offence, and no lost connection.
    for _ in 0..5 {
        assert_eq!(friend.node.try_sync(publisher.id(), UNKNOWN.to_vec()).unwrap(), None);
    }
    assert_eq!(friend.node.sync(publisher.id(), UNKNOWN.to_vec()).unwrap_err().kind(), ErrorKind::Network);
    assert_eq!(friend.node.try_sync(publisher.id(), vec![1, 2]).unwrap(), Some(vec![2, 1]));
    assert!(friend.node.traffic().received > 300_000);
    assert!(publisher.node.traffic().sent > 300_000);
    assert!(publisher.node.traffic().sent < 500_000, "the text was compressed");

    publisher.node.stop();
    assert!(friend.node.ping(publisher.id()).is_err());
    assert_eq!(friend.node.try_sync(publisher.id(), UNKNOWN.to_vec()).unwrap_err().kind(), ErrorKind::Network);
    std::thread::sleep(Duration::from_millis(200));
    let events = friend.host.events.read().unwrap();
    assert_eq!(events.first(), Some(&Event::Connected(publisher.id())));
    assert!(events.iter().any(|e| matches!(e, Event::OffersReceived(_, o) if o.len() == 1)));
    assert!(events.contains(&Event::Disconnected(publisher.id())));
}

#[test]
fn a_stranger_gets_nothing_until_invited() {
    let publisher = Device::new(3);
    // The same device twice, because some downloads cannot succeed.
    let (stranger, impatient) = (Device::new(4), Device::with(4, hasty()));
    let (store, refs) = blobs(3, 4);
    let source = Arc::new(Partial::new(store));
    let collection = CollectionId::new();
    publisher.host.sources.write().unwrap().insert(collection, source.clone());
    for device in [&stranger, &impatient] {
        device.node.add_address(publisher.id(), &publisher.node.address_hints()).unwrap();
    }
    let ctx = OpContext::detached();
    let nothing = |device: &Device| {
        let id = publisher.id();
        assert_eq!(device.node.offers(id).unwrap_err().kind(), ErrorKind::NotFound);
        assert_eq!(device.node.sync(id, vec![1]).unwrap_err().kind(), ErrorKind::NotFound);
        let manifest = device.node.fetch_manifest(id, collection, BuildId([0; 32]), &ctx);
        assert_eq!(manifest.unwrap_err().kind(), ErrorKind::NotFound);
    };
    nothing(&stranger);
    nothing(&impatient);
    let remote = impatient.node.remote_blobs(collection, vec![publisher.id()], Arc::new(MemoryBlobs::new()));
    assert_eq!(remote.prepare(&refs, &ctx).unwrap_err().kind(), ErrorKind::MissingData);
    assert_eq!(source.reads.load(Ordering::Relaxed), 0);

    let refused = stranger.node.accept_invitation(publisher.id(), b"guess".to_vec()).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Unauthorized);
    assert_eq!(stranger.node.accept_invitation(publisher.id(), INVITATION.to_vec()).unwrap(), b"welcome");
    // Known, but not authorised for the collection: sync works, content not.
    assert_eq!(stranger.node.sync(publisher.id(), vec![1]).unwrap(), [1]);
    assert_eq!(remote.prepare(&refs, &ctx).unwrap_err().kind(), ErrorKind::MissingData);
    assert_eq!(source.reads.load(Ordering::Relaxed), 0);

    // Authorisation is checked when served, not when the connection was made.
    publisher.host.allowed.write().unwrap().insert((stranger.id(), collection));
    let allowed = stranger.node.remote_blobs(collection, vec![publisher.id()], Arc::new(MemoryBlobs::new()));
    allowed.prepare(&refs, &ctx).unwrap();
    publisher.host.allowed.write().unwrap().clear();
    let again = impatient.node.remote_blobs(collection, vec![publisher.id()], Arc::new(MemoryBlobs::new()));
    assert_eq!(again.prepare(&refs, &ctx).unwrap_err().kind(), ErrorKind::MissingData);
}

#[test]
fn repeated_wrong_invitations_are_refused_for_a_while() {
    let publisher = Device::new(5);
    let stranger = Device::new(6);
    stranger.node.add_address(publisher.id(), &publisher.node.address_hints()).unwrap();
    for _ in 0..3 {
        assert!(stranger.node.accept_invitation(publisher.id(), b"guess".to_vec()).is_err());
    }
    std::thread::sleep(Duration::from_millis(200));
    assert!(stranger.node.accept_invitation(publisher.id(), INVITATION.to_vec()).is_err());
    assert!(!publisher.host.known.read().unwrap().contains(&stranger.id()));
    assert!(publisher.host.events.read().unwrap().contains(&Event::Refused(stranger.id())));
}

#[test]
fn a_hash_is_not_a_permission() {
    let publisher = Device::new(7);
    let friend = Device::with(8, hasty());
    let (open, _) = blobs(7, 2);
    let (private, secret) = blobs(8, 2);
    let (allowed, forbidden) = (CollectionId::new(), CollectionId::new());
    publisher.share(&friend, allowed, open);
    publisher.host.sources.write().unwrap().insert(forbidden, private);
    for collection in [allowed, forbidden, CollectionId::new()] {
        let remote = friend.node.remote_blobs(collection, vec![publisher.id()], Arc::new(MemoryBlobs::new()));
        let error = remote.prepare(&secret, &OpContext::detached()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::MissingData);
    }
}

#[test]
fn a_device_is_found_at_the_same_port_after_a_restart() {
    let (first, other) = (Device::new(11), Device::new(12));
    let (port, hints) = (first.node.port(), first.node.address_hints());
    assert_ne!(port, 0);
    first.node.stop();
    drop(first);
    let again = Device::with(11, Settings { port, ..settings() });
    assert_eq!(again.node.port(), port);
    other.node.add_address(again.id(), &hints).unwrap();
    other.node.ping(again.id()).unwrap();
    // Something else may have it by then, which is no reason to stay offline.
    let second = Device::with(13, Settings { port, ..settings() });
    assert!(second.node.port() != 0 && second.node.port() != port);
}

#[test]
fn a_port_can_be_kept_on_all_interfaces() {
    let everywhere = |port| Settings { bind: None, port, ..settings() };
    let first = Device::with(14, everywhere(0));
    let port = first.node.port();
    first.node.stop();
    drop(first);
    let again = Device::with(14, everywhere(port));
    assert_eq!(again.node.port(), port);
    let second = Device::with(15, everywhere(port));
    assert!(second.node.port() != 0 && second.node.port() != port);
}

#[test]
fn a_relay_that_does_not_answer_does_not_count() {
    assert!(!Device::new(9).node.has_relay(), "switched off");
    // Nothing listens there.
    let relays = Relays::Custom("http://127.0.0.1:9".into());
    let device = Device::with(10, Settings { relays, ..settings() });
    std::thread::sleep(Duration::from_millis(300));
    assert!(!device.node.has_relay());
}

/// Finds others on the local network. One attempt is short, because those before
/// the announcement cannot succeed.
fn nearby() -> Settings {
    Settings { local_discovery: true, connect_timeout: Duration::from_secs(3), ..settings() }
}

/// Asks until there is an answer: the announcement may take a while.
fn sync_within(from: &Device, to: &Device, patience: Duration) -> udm_core::Result<Vec<u8>> {
    let until = std::time::Instant::now() + patience;
    loop {
        match from.node.sync(to.id(), b"abc".to_vec()) {
            Err(error) if error.kind() == ErrorKind::Network && std::time::Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(200));
            }
            answer => return answer,
        }
    }
}

#[test]
fn a_device_nearby_is_found_by_its_id_alone() {
    let (first, second) = (Device::with(20, nearby()), Device::with(21, nearby()));
    first.host.known.write().unwrap().insert(second.node.id());
    second.host.known.write().unwrap().insert(first.node.id());
    // Neither was told an address of the other.
    assert_eq!(sync_within(&second, &first, Duration::from_secs(30)).unwrap(), b"cba");
}

/// What is remembered of a device from its last visit is often no longer true
/// after a restart. The announcement has to count beside it.
#[test]
fn a_device_nearby_is_found_although_its_old_address_is_wrong() {
    let (first, second) = (Device::with(24, nearby()), Device::with(25, nearby()));
    first.host.known.write().unwrap().insert(second.node.id());
    let hints = {
        let gone = Device::with(24, settings());
        gone.node.address_hints()
    };
    second.node.add_address(first.node.id(), &hints).unwrap();
    assert_eq!(sync_within(&second, &first, Duration::from_secs(30)).unwrap(), b"cba");
}

#[test]
fn without_local_discovery_an_id_alone_leads_nowhere() {
    let first = Device::with(22, Settings { local_discovery: true, ..settings() });
    let second = Device::with(23, settings());
    first.host.known.write().unwrap().insert(second.node.id());
    let error = second.node.sync(first.node.id(), b"abc".to_vec()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Network);
}
