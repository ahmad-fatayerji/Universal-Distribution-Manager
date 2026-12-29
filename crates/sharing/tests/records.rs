//! Releases, shared metadata, invitations and access decisions.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use udm_core::codec::encode_framed;
use udm_core::release::{Channel, RELEASE_CONTEXT, ReleaseRecord, SignedBytes};
use udm_core::version::{BuildRelation, MetadataSource, RelationBasis, RelationKind, VersionFact};
use udm_core::{
    BuildId, CalendarDate, CollectionId, Confidence, DeviceId, ErrorKind, GroupId, ReleaseId, TrackedScope,
    VersionClaim,
};
use udm_sharing::{
    Acceptance, Access, Action, Friend, GroupLog, GroupState, Identity, Invitation, InviteScope, MetadataBundle,
    Observation, Pairing, Role, SequenceTracker, sign_release, verify_release,
};

const NOW: i64 = 1_800_000_000;
const LATER: i64 = NOW + 86_400;

fn record(publisher: &Identity, collection: CollectionId) -> ReleaseRecord {
    ReleaseRecord {
        id: ReleaseId::new(),
        collection,
        collection_name: "Project".into(),
        build: BuildId([2; 32]),
        scope: TrackedScope { only: None, exclude: TrackedScope::suggested_exclusions() },
        predecessors: vec![BuildId([1; 32])],
        version_number: Some("1.4".into()),
        version_name: None,
        release_date: Some((CalendarDate::from_unix(NOW).unwrap(), Confidence::UserConfirmed)),
        published_unix: NOW,
        channel: Channel::Stable,
        notes: "Fixes".into(),
        publisher: publisher.device_id(),
        sequence: 1,
        total_size: 10,
        file_count: 1,
    }
}

/// Everything an [`Access`] borrows, empty until a test fills it.
#[derive(Default)]
struct World {
    own: BTreeSet<CollectionId>,
    accepted: BTreeSet<(GroupId, CollectionId)>,
    friends: BTreeMap<DeviceId, Friend>,
    blocked: BTreeSet<DeviceId>,
}

impl World {
    fn access<'a>(&'a self, me: DeviceId, groups: &'a [&'a GroupState]) -> Access<'a> {
        Access { me, own: &self.own, groups, accepted: &self.accepted, friends: &self.friends, blocked: &self.blocked }
    }
}

#[test]
fn a_release_from_a_publisher_is_official_and_from_others_nothing() {
    let publisher = Identity::generate();
    let me = Identity::generate().device_id();
    let collection = CollectionId::new();
    let release = verify_release(&sign_release(&publisher, &record(&publisher, collection)).unwrap(), NOW).unwrap();

    let mut world = World::default();
    let nothing = release.evidence(&world.access(me, &[]), NOW);
    assert!(nothing.claims.is_empty() && nothing.relations.is_empty());

    let trusted = Friend { may_publish: BTreeSet::from([collection]), ..Friend::default() };
    world.friends.insert(publisher.device_id(), trusted);
    let evidence = release.evidence(&world.access(me, &[]), NOW);
    assert_eq!(evidence.claims.len(), 3);
    assert!(evidence.claims.iter().all(|c| c.confidence == Confidence::Official
        && c.source == MetadataSource::Release
        && c.contributor == Some(publisher.device_id())));
    assert_eq!(evidence.relations.len(), 1);
    assert_eq!(evidence.relations[0].basis, RelationBasis::ReleaseHistory);
    assert_eq!((evidence.relations[0].subject, evidence.relations[0].object), (BuildId([2; 32]), BuildId([1; 32])));

    world.blocked.insert(publisher.device_id());
    assert!(release.evidence(&world.access(me, &[]), NOW).claims.is_empty());
}

#[test]
fn an_estimated_date_stays_an_estimate() {
    let publisher = Identity::generate();
    let collection = CollectionId::new();
    let mut wanted = record(&publisher, collection);
    wanted.release_date = Some((CalendarDate::new(2020, 1, 1).unwrap(), Confidence::Estimate));
    let release = verify_release(&sign_release(&publisher, &wanted).unwrap(), NOW).unwrap();
    let mut world = World::default();
    world.own.insert(collection);
    let claims = release.evidence(&world.access(publisher.device_id(), &[]), NOW).claims;
    let date = claims.iter().find(|c| matches!(c.fact, VersionFact::ReleaseDate(_))).unwrap();
    assert_eq!((date.confidence, date.contributor), (Confidence::Estimate, None));
}

#[test]
fn every_altered_byte_of_a_release_is_detected() {
    let publisher = Identity::generate();
    let signed = sign_release(&publisher, &record(&publisher, CollectionId::new())).unwrap();
    verify_release(&signed, NOW).unwrap();
    for at in 0..signed.payload.len() {
        let mut bad = signed.clone();
        bad.payload[at] ^= 1;
        assert!(verify_release(&bad, NOW).is_err(), "payload byte {at}");
    }
    for at in 0..signed.signature.len() {
        let mut bad = signed.clone();
        bad.signature[at] ^= 1;
        assert!(verify_release(&bad, NOW).is_err(), "signature byte {at}");
    }
    for at in 0..32 {
        let mut bad = signed.clone();
        bad.signer.0[at] ^= 1;
        assert!(verify_release(&bad, NOW).is_err(), "signer byte {at}");
    }
    for length in 0..signed.payload.len() {
        let cut = publisher.sign(RELEASE_CONTEXT, signed.payload[..length].to_vec());
        assert!(verify_release(&cut, NOW).is_err(), "length {length}");
    }
}

#[test]
fn releases_with_false_or_implausible_contents_are_refused() {
    let publisher = Identity::generate();
    let impostor = Identity::generate();
    let good = record(&publisher, CollectionId::new());
    // Signed correctly by someone else, naming the publisher.
    assert_eq!(sign_release(&impostor, &good).unwrap_err().kind(), ErrorKind::Unauthorized);
    let raw = |who: &Identity, record: &ReleaseRecord| -> SignedBytes {
        who.sign(RELEASE_CONTEXT, encode_framed(*b"UDMRELSE", 1, record).unwrap())
    };
    assert_eq!(verify_release(&raw(&impostor, &good), NOW).unwrap_err().kind(), ErrorKind::Unauthorized);
    assert!(verify_release(&raw(&publisher, &good), NOW).is_ok());

    let changes: [fn(&mut ReleaseRecord); 11] = [
        |r| r.collection_name = String::new(),
        |r| r.version_number = Some("\u{7}".into()),
        |r| r.version_name = Some("x".repeat(121)),
        |r| r.predecessors = vec![r.build],
        |r| r.predecessors = vec![BuildId([1; 32]); 2],
        |r| r.published_unix = NOW + 10 * 86_400,
        |r| r.release_date = Some((CalendarDate::new(2099, 1, 1).unwrap(), Confidence::Official)),
        |r| r.sequence = 0,
        // Beyond what a database stores as a number.
        |r| r.sequence = 1 << 63,
        |r| r.total_size = 1 << 63,
        |r| r.file_count = u64::MAX,
    ];
    for (at, change) in changes.into_iter().enumerate() {
        let mut bad = good.clone();
        change(&mut bad);
        assert!(verify_release(&raw(&publisher, &bad), NOW).is_err(), "change {at}");
        assert!(sign_release(&publisher, &bad).is_err() || at == 5, "change {at}");
    }

    // A non-canonical encoding: an over-long variable-length integer.
    let mut payload = encode_framed(*b"UDMRELSE", 1, &good).unwrap();
    payload.truncate(payload.len() - 32);
    let last = payload.pop().unwrap();
    payload.extend([last | 0x80, 0]);
    let checksum = udm_core::ContentHash::of(&payload);
    payload.extend(checksum.0);
    let error = verify_release(&publisher.sign(RELEASE_CONTEXT, payload), NOW).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
}

#[test]
fn replayed_and_contradicting_releases_are_noticed() {
    let publisher = Identity::generate();
    let collection = CollectionId::new();
    let release = |sequence: u64, notes: &str| {
        let mut r = record(&publisher, collection);
        (r.sequence, r.notes) = (sequence, notes.into());
        verify_release(&sign_release(&publisher, &r).unwrap(), NOW).unwrap()
    };
    let mut tracker = SequenceTracker::default();
    assert_eq!(tracker.next_sequence(collection, publisher.device_id()), Some(1));
    let third = release(3, "a");
    assert_eq!(tracker.observe(&third), Observation::New);
    assert_eq!(tracker.observe(&third), Observation::Replayed);
    assert_eq!(tracker.observe(&release(2, "b")), Observation::Late);
    assert_eq!(tracker.observe(&release(3, "other")), Observation::Conflicting { first: third.record_hash() });
    assert_eq!(tracker.next_sequence(collection, publisher.device_id()), Some(4));
    assert_eq!(tracker.observe(&release(i64::MAX as u64, "z")), Observation::New);
    assert_eq!(tracker.next_sequence(collection, publisher.device_id()), None);
}

fn claim(build: u8, contributor: Option<DeviceId>, recorded_unix: i64) -> VersionClaim {
    VersionClaim {
        build: BuildId([build; 32]),
        fact: VersionFact::Number(format!("{build}.0")),
        source: MetadataSource::Person,
        confidence: Confidence::Official,
        contributor,
        recorded_unix,
    }
}

fn relation(subject: u8, object: u8, contributor: Option<DeviceId>) -> BuildRelation {
    BuildRelation {
        subject: BuildId([subject; 32]),
        kind: RelationKind::NewerThan,
        object: BuildId([object; 32]),
        basis: RelationBasis::Person,
        contributor,
        recorded_unix: NOW,
    }
}

#[test]
fn shared_metadata_is_attributed_to_its_sender_and_never_official() {
    let sender = Identity::generate();
    let third = Identity::generate().device_id();
    let collection = CollectionId::new();
    let mut release_claim = claim(1, None, NOW);
    release_claim.source = MetadataSource::Release;
    let mut history = relation(2, 1, None);
    history.basis = RelationBasis::ReleaseHistory;
    let signed = MetadataBundle::sign(
        &sender,
        collection,
        &[claim(1, None, NOW + 999_999), claim(2, Some(third), NOW), claim(9, None, NOW), release_claim],
        &[relation(2, 1, None), relation(9, 8, None), relation(3, 1, Some(third)), history],
        NOW,
    )
    .unwrap();

    let held = HashSet::from([BuildId([1; 32]), BuildId([2; 32])]);
    let received = MetadataBundle::receive(&signed, &held, NOW).unwrap();
    assert_eq!((received.collection, received.from), (collection, sender.device_id()));
    assert_eq!(received.issued_unix, NOW);
    assert_eq!(received.claims.len(), 1, "own claims about held builds only");
    assert_eq!(received.claims[0].confidence, Confidence::UserConfirmed);
    assert_eq!(received.claims[0].contributor, Some(sender.device_id()));
    assert_eq!(received.claims[0].recorded_unix, NOW, "future times are cut back");
    assert_eq!(received.relations, [BuildRelation { contributor: Some(sender.device_id()), ..relation(2, 1, None) }]);

    let mut tampered = signed.clone();
    tampered.payload[20] ^= 1;
    assert!(MetadataBundle::receive(&tampered, &held, NOW).is_err());
    let sign = |claims: &[VersionClaim], at| MetadataBundle::sign(&sender, collection, claims, &[], at);
    let many = vec![claim(1, None, NOW); 2_001];
    assert_eq!(sign(&many, NOW).unwrap_err().kind(), ErrorKind::LimitExceeded);
    let mut unprintable = claim(1, None, NOW);
    unprintable.fact = VersionFact::Name("\n".into());
    assert!(sign(&[unprintable], NOW).is_err(), "others would refuse it");
    // A clock far ahead would make this the newest bundle for years.
    let ahead = sign(&[], NOW + 30 * 86_400).unwrap();
    assert_eq!(MetadataBundle::receive(&ahead, &held, NOW).unwrap_err().kind(), ErrorKind::Malformed);
}

#[test]
fn an_order_says_nothing_but_the_order() {
    let sender = Identity::generate();
    let (collection, from) = (CollectionId::new(), sender.device_id());
    let held = HashSet::from([BuildId([1; 32]), BuildId([2; 32])]);
    let signed = MetadataBundle::sign_order(&sender, collection, &[relation(2, 1, None)], NOW).unwrap();
    let received = MetadataBundle::receive(&signed, &held, NOW).unwrap();
    assert!(received.order_only && received.claims.is_empty());
    assert_eq!(received.relations, [BuildRelation { contributor: Some(from), ..relation(2, 1, None) }]);
    let whole = MetadataBundle::sign(&sender, collection, &[], &[], NOW).unwrap();
    assert!(!MetadataBundle::receive(&whole, &held, NOW).unwrap().order_only);

    let forged = |context, claims: Vec<VersionClaim>| {
        let body = (collection, from, NOW, claims, Vec::<BuildRelation>::new());
        sender.sign(context, encode_framed(*b"UDMORDER", 1, &body).unwrap())
    };
    assert!(MetadataBundle::receive(&forged("udm version order v1", vec![]), &held, NOW).is_ok());
    let names_something = forged("udm version order v1", vec![claim(1, Some(from), NOW)]);
    assert!(MetadataBundle::receive(&names_something, &held, NOW).is_err());
    assert!(MetadataBundle::receive(&forged("udm metadata bundle v1", vec![]), &held, NOW).is_err());
}

#[test]
fn a_bundle_speaking_for_someone_else_is_rejected_whole() {
    let sender = Identity::generate();
    let victim = Identity::generate().device_id();
    let from = sender.device_id();
    let held = HashSet::from([BuildId([1; 32]), BuildId([2; 32])]);
    let forged = |claims: Vec<VersionClaim>, relations: Vec<BuildRelation>| {
        let body = (CollectionId::new(), from, NOW, claims, relations);
        sender.sign("udm metadata bundle v1", encode_framed(*b"UDMMETAB", 1, &body).unwrap())
    };
    assert!(MetadataBundle::receive(&forged(vec![claim(1, Some(from), NOW)], vec![]), &held, NOW).is_ok());
    let mut as_release = claim(1, Some(from), NOW);
    as_release.source = MetadataSource::Release;
    let mut as_history = relation(2, 1, Some(from));
    as_history.basis = RelationBasis::ReleaseHistory;
    let mut unprintable = claim(1, Some(from), NOW);
    unprintable.fact = VersionFact::Name("\u{1b}[2J".into());
    for bad in [
        forged(vec![claim(1, Some(victim), NOW)], vec![]),
        forged(vec![claim(1, None, NOW)], vec![]),
        forged(vec![as_release], vec![]),
        forged(vec![unprintable], vec![]),
        forged(vec![], vec![relation(2, 1, Some(victim))]),
        forged(vec![], vec![as_history]),
    ] {
        assert!(MetadataBundle::receive(&bad, &held, NOW).is_err());
    }
}

#[test]
fn friends_pair_through_a_single_use_invitation() {
    let (alice, bob, eve) = (Identity::generate(), Identity::generate(), Identity::generate());
    let hints = vec![b"relay".to_vec()];
    let invitation = Invitation::create(&alice, InviteScope::Friend, LATER, hints.clone(), NOW).unwrap();
    let text = invitation.to_text();
    assert!(text.starts_with("udm1"));
    let mut record = invitation.record();

    // Pasted with a line break and in capitals.
    let pasted = format!("  {}\n{}\n", &text[..10], text[10..].to_uppercase());
    let parsed = Invitation::parse(&pasted).unwrap();
    assert_eq!((parsed.inviter(), parsed.hints()), (alice.device_id(), &hints[..]));
    assert_eq!(parsed.secret_hash(), invitation.secret_hash());
    assert!(!format!("{parsed:?}").contains("secret"));
    assert!(parsed.accept(&alice, NOW).is_err(), "own invitation");

    let answer = parsed.accept(&bob, NOW).unwrap();
    let answer = Acceptance::from_bytes(&answer.to_bytes().unwrap()).unwrap();
    assert_eq!(answer.device().unwrap(), bob.device_id());
    let me = alice.device_id();
    assert!(record.clone().redeem(&answer, eve.device_id(), NOW).is_err(), "another inviter");
    assert!(record.clone().redeem(&answer, me, LATER + 1).is_err(), "expired");
    assert_eq!(record.redeem(&answer, me, NOW).unwrap(), Pairing::New(bob.device_id()));
    // A lost reply is harmless, also after the time is up, and is told apart
    // from a new friendship.
    assert_eq!(record.redeem(&answer, me, LATER + 1).unwrap(), Pairing::Repeated(bob.device_id()));
    let second = parsed.accept(&eve, NOW).unwrap();
    assert_eq!(record.redeem(&second, me, NOW).unwrap_err().kind(), ErrorKind::Unauthorized);

    // Bob's signature cannot carry someone else's secret.
    let other = Invitation::create(&alice, InviteScope::Friend, LATER, Vec::new(), NOW).unwrap();
    let mut bytes = answer.to_bytes().unwrap();
    let theirs = other.accept(&bob, NOW).unwrap().to_bytes().unwrap();
    let secret_at = bytes.len() - 64;
    bytes.truncate(secret_at);
    bytes.extend_from_slice(&theirs[secret_at..secret_at + 32]);
    let checksum = udm_core::ContentHash::of(&bytes);
    bytes.extend(checksum.0);
    assert_eq!(Acceptance::from_bytes(&bytes).unwrap_err().kind(), ErrorKind::Unauthorized);
}

#[test]
fn damaged_invitation_text_is_refused() {
    let alice = Identity::generate();
    let text = Invitation::create(&alice, InviteScope::Friend, LATER, Vec::new(), NOW).unwrap().to_text();
    for at in 4..text.len() {
        let mut bad = text.clone().into_bytes();
        bad[at] = if bad[at] == b'a' { b'b' } else { b'a' };
        assert!(Invitation::parse(std::str::from_utf8(&bad).unwrap()).is_err(), "character {at}");
    }
    for end in 0..text.len() {
        assert!(Invitation::parse(&text[..end]).is_err(), "cut at {end}");
    }
    assert_eq!(Invitation::parse(&"a".repeat(1 << 20)).unwrap_err().kind(), ErrorKind::LimitExceeded);
    assert!(Invitation::create(&alice, InviteScope::Friend, NOW, Vec::new(), NOW).is_err());
    assert!(Invitation::create(&alice, InviteScope::Friend, LATER, vec![vec![0; 257]], NOW).is_err());
    let owner = InviteScope::Group {
        group: GroupId::new(),
        genesis: udm_core::ContentHash::of(b"g"),
        name: "g".into(),
        role: Role::Owner,
    };
    assert!(Invitation::create(&alice, owner, LATER, Vec::new(), NOW).is_err());
}

#[test]
fn a_group_invitation_names_the_group_it_leads_to() {
    let (owner, guest) = (Identity::generate(), Identity::generate());
    let mut log = GroupLog::create(&owner, "Modders", NOW).unwrap();
    let (invitation, _) = log.invite(&owner, Role::Publisher, LATER, Vec::new(), NOW).unwrap();
    let parsed = Invitation::parse(&invitation.to_text()).unwrap();
    let InviteScope::Group { group, genesis, name, role } = parsed.scope() else { panic!("a group invitation") };
    assert_eq!((*group, *genesis, name.as_str(), *role), (log.id(), log.genesis_hash(), "Modders", Role::Publisher));
    let answer = parsed.accept(&guest, NOW).unwrap();
    // A group acceptance is not a friend acceptance, nor valid elsewhere.
    assert!(parsed.record().redeem(&answer, owner.device_id(), NOW).is_err());
    let mut elsewhere = GroupLog::create(&owner, "Other", NOW).unwrap();
    assert!(elsewhere.admit(&owner, &answer, NOW).is_err());
    log.admit(&owner, &answer, NOW).unwrap();
    assert_eq!(log.state().role(guest.device_id()), Some(Role::Publisher));
}

#[test]
fn access_is_denied_unless_granted_and_blocking_beats_everything() {
    let [me, publisher, member, friend, stranger] = std::array::from_fn(|_| Identity::generate());
    let (shared, private) = (CollectionId::new(), CollectionId::new());
    let mut log = GroupLog::create(&me, "Modders", NOW).unwrap();
    for (who, role) in [(&publisher, Role::Publisher), (&member, Role::Member)] {
        let (invitation, _) = log.invite(&me, role, LATER, Vec::new(), NOW).unwrap();
        log.admit(&me, &invitation.accept(who, NOW).unwrap(), NOW).unwrap();
    }
    // A publisher names a collection of mine that I never offered to them.
    for collection in [shared, private] {
        log.append(&publisher, Action::ShareCollection { collection, name: "c".into() }, NOW).unwrap();
    }
    let [me_id, publisher_id, member_id, friend_id, stranger_id] =
        [&me, &publisher, &member, &friend, &stranger].map(Identity::device_id);
    let groups = [log.state()];
    let mut world = World::default();

    for device in [publisher_id, member_id, friend_id, stranger_id] {
        assert!(!world.access(me_id, &groups).may_download(device, shared), "nothing accepted yet");
    }
    world.accepted.insert((log.id(), shared));
    world.friends.insert(friend_id, Friend { may_download: BTreeSet::from([private]), ..Friend::default() });
    let access = world.access(me_id, &groups);
    assert!(access.may_download(member_id, shared) && access.may_download(publisher_id, shared));
    assert!(!access.may_download(member_id, private) && !access.may_download(publisher_id, private));
    assert!(access.may_download(friend_id, private) && !access.may_download(friend_id, shared));
    assert!(!access.may_download(stranger_id, shared) && !access.is_known(stranger_id));
    assert!(access.is_known(member_id) && access.is_known(friend_id));
    assert!(access.may_sync_group(member_id, log.state()));
    assert!(!access.may_sync_group(friend_id, log.state()) && !access.may_sync_group(stranger_id, log.state()));

    assert!(access.may_publish(publisher_id, shared) && access.may_publish(me_id, shared));
    assert!(!access.may_publish(member_id, shared) && !access.may_publish(friend_id, private));
    assert!(!access.may_publish(publisher_id, private));
    assert!(access.may_invite(me_id, log.state(), Role::Admin));
    assert!(!access.may_invite(me_id, log.state(), Role::Owner));
    assert!(!access.may_invite(publisher_id, log.state(), Role::Member));

    world.blocked.extend([publisher_id, member_id, friend_id, me_id]);
    let access = world.access(me_id, &groups);
    for device in [publisher_id, member_id, friend_id] {
        assert!(!access.may_download(device, shared) && !access.may_download(device, private));
        assert!(!access.may_publish(device, shared) && !access.is_known(device));
        assert!(!access.may_sync_group(device, log.state()));
    }
    assert!(!access.may_invite(me_id, log.state(), Role::Member));

    // Once removed from the group, it grants this device's members nothing.
    world.blocked.clear();
    log.append(&me, Action::TransferOwnership { to: publisher_id }, NOW).unwrap();
    log.append(&publisher, Action::Remove { member: me_id }, NOW).unwrap();
    let groups = [log.state()];
    assert!(!world.access(me_id, &groups).may_download(member_id, shared));
    assert!(!world.access(me_id, &groups).is_known(member_id));
    assert!(!world.access(me_id, &groups).may_sync_group(member_id, log.state()));
}

#[test]
fn an_invitation_is_found_inside_a_chat_message() {
    let host = Identity::generate();
    let made = Invitation::create(&host, InviteScope::Friend, 2_000, Vec::new(), 1_000).unwrap();
    let text = made.to_text();
    let wrapped: String =
        text.as_bytes().chunks(40).map(|line| format!("{}\r\n", str::from_utf8(line).unwrap())).collect();
    let messages = [
        text.clone(),
        format!("Get versions of my folders with UDM. Open UDM, then Paste invitation:\n{text}"),
        format!("[21:04] Alex: here you go: {}\nsee you on friday", text.to_uppercase()),
        format!("udm1 is what it begins with \"{text}\"."),
        format!("here:\n{wrapped}thanks and bye"),
        // A field of one line drops the breaks, and then words stick to it.
        format!("Paste invitation:{text}See you on friday"),
        format!("udm1{text}a"),
    ];
    for message in messages {
        let found = Invitation::find(&message).unwrap_or_else(|error| panic!("{error}: {message:?}"));
        assert_eq!(found.secret_hash(), made.secret_hash());
    }
}

#[test]
fn looking_for_an_invitation_takes_bounded_length_and_effort() {
    let kind = |message: &str| Invitation::find(message).unwrap_err().kind();
    assert_eq!(kind("see you on friday"), ErrorKind::Malformed);
    assert_eq!(kind("udm1abcdefgh and no more"), ErrorKind::Malformed);
    assert_eq!(kind(&"a".repeat(64 * 1024 + 1)), ErrorKind::LimitExceeded);
    // Full of beginnings, or of short words after one: given up soon.
    let started = std::time::Instant::now();
    assert_eq!(kind(&"udm1 ".repeat(13_000)), ErrorKind::Malformed);
    assert_eq!(kind(&format!("udm1 {}", "ab ".repeat(21_000))), ErrorKind::Malformed);
    assert_eq!(kind(&format!("udm1{}", "a".repeat(8_188)).repeat(7)), ErrorKind::Malformed);
    assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
}
