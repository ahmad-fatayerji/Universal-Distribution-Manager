use std::fs;

use udm_api::{
    Availability, Backend, ItemStatus, PeerRef, RelationChoice, Relationship, VersionEdit, VersionInfo, VersionStatus,
};
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::version::{Field, MetadataSource, RelationBasis, VersionFact};
use udm_core::{
    BlobRef, BlobSink, BlobSource, BuildId, CalendarDate, CollectionId, Confidence, DeviceId, ErrorKind, TransactionId,
    VersionClaim,
};
use udm_storage::{Device, Owner, VersionEvent};

use crate::testing::{TestEngine, wait_for};

fn tree(seed: u64) -> Tree {
    Tree::new().file("app.bin", random_bytes(seed, 40_000)).file("shared.dat", random_bytes(100, 40_000))
}

/// An item whose folder held the contents of each seed one after the other.
fn item(t: &TestEngine, seeds: &[u64]) -> (CollectionId, Vec<BuildId>) {
    let folder = t.folder("App", &tree(seeds[0]));
    let id = t.add(&folder);
    let mut builds = vec![t.item(id).version.unwrap().build];
    for seed in &seeds[1..] {
        tree(*seed).write_to(&folder);
        t.done(t.engine.scan(id).unwrap());
        builds.push(t.item(id).version.unwrap().build);
    }
    (id, builds)
}

fn version(t: &TestEngine, id: CollectionId, build: BuildId) -> VersionInfo {
    t.engine.versions(id).unwrap().into_iter().find(|v| v.build == build).expect("listed")
}

fn friend(t: &TestEngine, name: &str, byte: u8, blocked: bool) -> DeviceId {
    let id = DeviceId([byte; 32]);
    let device = Device { id, name: name.into(), friend: true, blocked, last_seen: None };
    t.inner().db.save_device(&device).unwrap();
    id
}

/// What sharing stores when somebody offers a build.
fn offer(t: &TestEngine, id: CollectionId, tree: &Tree, devices: &[DeviceId]) -> BuildId {
    let db = &t.inner().db;
    let manifest = tree.manifest(TEST_CHUNKING);
    let build = manifest.build_id();
    db.batch(|| {
        db.put_manifest(&manifest)?;
        db.record_version(id, build, VersionEvent::Seen, 1_800_000_000)
    })
    .unwrap();
    for device in devices {
        db.set_offers(id, *device, &[build], 1_800_000_000).unwrap();
    }
    build
}

#[test]
fn names_and_dates_are_stated_corrected_and_withdrawn() {
    let t = TestEngine::new();
    let (id, builds) = item(&t, &[1]);
    let build = builds[0];
    let unnamed = version(&t, id, build);
    assert_eq!((unnamed.title.as_deref(), unnamed.title()), (None, "Unknown version"));

    let edit = VersionEdit {
        number: Some(" 2.0 ".into()),
        release_date: CalendarDate::new(2026, 5, 4),
        notes: Some("First\nSecond".into()),
        ..VersionEdit::default()
    };
    t.engine.edit_version(id, build, edit).unwrap();
    let named = version(&t, id, build);
    assert_eq!(named.title(), "V2.0");
    assert_eq!(named.dates.headline().to_string(), "Released: May 4, 2026");
    assert_eq!(named.notes.unwrap().value, "First\nSecond");
    assert_eq!(t.item(id).version.unwrap().title.as_deref(), Some("V2.0"));

    let name = |name: &str| VersionEdit { name: Some(name.into()), ..VersionEdit::default() };
    t.engine.edit_version(id, build, name("Spring")).unwrap();
    assert_eq!(version(&t, id, build).title(), "Spring");
    t.engine.edit_version(id, build, name("")).unwrap();
    assert_eq!(version(&t, id, build).title(), "V2.0", "an empty text removes the name");
    assert_eq!(t.engine.edit_version(id, build, name("bad\u{7}")).unwrap_err().kind(), ErrorKind::NotPossible);
    let unknown = t.engine.edit_version(id, BuildId([7; 32]), name("x")).unwrap_err();
    assert_eq!(unknown.kind(), ErrorKind::NotFound);
}

#[test]
fn disagreements_are_shown_until_the_user_settles_them() {
    let t = TestEngine::new();
    let (id, builds) = item(&t, &[1]);
    let build = builds[0];
    let alex = friend(&t, "Alex", 1, false);
    let claim = |number: &str, contributor, recorded_unix| VersionClaim {
        build,
        fact: VersionFact::Number(number.into()),
        source: MetadataSource::Person,
        confidence: Confidence::UserConfirmed,
        contributor,
        recorded_unix,
    };
    t.inner().db.record_claim(id, claim("1.0", None, 100)).unwrap();
    t.inner().db.record_claim(id, claim("1.1", Some(alex), 200)).unwrap();
    let conflicted = version(&t, id, build);
    assert_eq!(conflicted.conflicts.len(), 1);
    assert_eq!(conflicted.conflicts[0].field, Field::Number);
    let who: Vec<_> = conflicted.conflicts[0].options.iter().map(|o| o.contributor.as_str()).collect();
    assert_eq!(who, ["You", "Alex"], "the value in use first");

    let settle = VersionEdit { number: Some("1.0".into()), ..VersionEdit::default() };
    t.engine.edit_version(id, build, settle).unwrap();
    let settled = version(&t, id, build);
    assert!(settled.conflicts.is_empty());
    assert_eq!(settled.title(), "V1.0");
    // Somebody disagreeing later opens it again.
    let later = crate::now_unix() + 10;
    t.inner().db.record_claim(id, claim("1.2", Some(alex), later)).unwrap();
    assert_eq!(version(&t, id, build).conflicts.len(), 1);
    // The user has the last word, even if the other clock is ahead, and even
    // if this one was, the last time the user said something.
    let settle = |number: &str| VersionEdit { number: Some(number.into()), ..VersionEdit::default() };
    t.engine.edit_version(id, build, settle("1.0")).unwrap();
    assert!(version(&t, id, build).conflicts.is_empty());
    t.inner().db.record_claim(id, claim("1.3", None, later + 100)).unwrap();
    t.engine.edit_version(id, build, settle("1.4")).unwrap();
    assert_eq!(version(&t, id, build).title(), "V1.4");
}

#[test]
fn order_is_only_what_somebody_said_and_contradictions_are_refused() {
    let t = TestEngine::new();
    let (id, builds) = item(&t, &[1, 2, 3]);
    let [a, b, c] = builds[..] else { panic!() };
    assert_eq!(version(&t, id, a).relationship, Relationship::Unknown);
    assert_eq!(version(&t, id, a).status(), VersionStatus::Unknown);
    assert_eq!(version(&t, id, c).status(), VersionStatus::Current);

    // The oldest content is said to be the newest release.
    t.engine.relate_versions(id, a, RelationChoice::Newer, b).unwrap();
    t.engine.relate_versions(id, c, RelationChoice::Older, b).unwrap();
    let order: Vec<_> = t.engine.versions(id).unwrap().iter().map(|v| v.build).collect();
    assert_eq!(order, [a, b, c], "newest first by the stated order");
    assert_eq!(version(&t, id, a).relationship, Relationship::Newer(RelationBasis::Person));
    assert_eq!(version(&t, id, b).relationship, Relationship::Newer(RelationBasis::Person));

    let cycle = t.engine.relate_versions(id, c, RelationChoice::Newer, a).unwrap_err();
    assert_eq!(cycle.kind(), ErrorKind::Conflict);
    assert_eq!(version(&t, id, a).relationship, Relationship::Newer(RelationBasis::Person), "nothing changed");
    assert_eq!(t.engine.relate_versions(id, a, RelationChoice::Newer, a).unwrap_err().kind(), ErrorKind::Conflict);

    // A new statement replaces the old one about the same two.
    t.engine.relate_versions(id, b, RelationChoice::Alternative, c).unwrap();
    assert_eq!(version(&t, id, b).relationship, Relationship::Alternative);
    t.engine.relate_versions(id, b, RelationChoice::Clear, c).unwrap();
    assert_eq!(version(&t, id, b).relationship, Relationship::Unknown);
}

#[test]
fn offers_are_grouped_per_build_and_availability_is_accounted_for() {
    let t = TestEngine::new();
    let (id, builds) = item(&t, &[1]);
    let alex = friend(&t, "Alex", 1, false);
    let sam = friend(&t, "Sam", 2, false);
    let eve = friend(&t, "Eve", 3, true);
    let offered = tree(2);
    let other = offer(&t, id, &offered, &[alex, sam, eve]);

    let info = version(&t, id, other);
    let mut names: Vec<_> = info.peers.iter().map(|p: &PeerRef| p.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Alex", "Sam"], "one entry, blocked devices left out");
    assert_eq!(info.availability, Availability::Unavailable, "nobody is reachable");
    assert_eq!((info.full_size, info.file_count), (80_000, 2));
    let measured = wait_for("the size to download", || version(&t, id, other).download_bytes);
    assert!((30_000..50_000).contains(&measured), "only the changed file: {measured}");
    let ItemStatus::OtherVersionAvailable { version: label, relationship, download_bytes } = t.item(id).status else {
        panic!("{:?}", t.item(id).status)
    };
    assert_eq!((label.build, relationship), (other, Relationship::Unknown));
    assert_eq!(download_bytes, Some(measured));
    assert_eq!(version(&t, id, builds[0]).availability, Availability::Installed);

    // Content that the folder already has entirely needs nothing.
    let smaller = Tree::new().file("shared.dat", random_bytes(100, 40_000));
    let subset = offer(&t, id, &smaller, &[alex]);
    wait_for("it to be available", || (version(&t, id, subset).availability == Availability::Offline).then_some(()));
    assert_eq!(version(&t, id, subset).download_bytes, Some(0));

    // Not once the folder changed.
    fs::remove_file(t.path("App").join("shared.dat")).unwrap();
    t.done(t.engine.check_files(id).unwrap());
    assert_eq!(version(&t, id, subset).availability, Availability::Unavailable);
}

#[test]
fn a_shared_item_without_a_folder_has_versions_and_kept_ones_are_available() {
    let t = TestEngine::new();
    let (id, builds) = item(&t, &[1, 2]);
    // Version 1 as keeping would leave it: listed as kept, pinned.
    t.inner().db.keep_version(id, builds[0], true).unwrap();
    assert!(!version(&t, id, builds[0]).pinned, "a pin does not keep files that are gone");
    // Only the file that both versions share is still on this computer.
    wait_for("the comparison", || (version(&t, id, builds[0]).availability == Availability::Unavailable).then_some(()));

    // Nor one of which not even the file list is left.
    let lost = BuildId([9; 32]);
    t.inner().db.record_version(id, lost, VersionEvent::Installed, 1).unwrap();
    t.inner().db.keep_version(id, lost, false).unwrap();
    let unavailable = || (version(&t, id, lost).availability == Availability::Unavailable).then_some(());
    wait_for("the comparison", unavailable);

    t.engine.remove_item(id).unwrap();
    assert_eq!(t.engine.versions(id).unwrap_err().kind(), ErrorKind::NotFound);
    let shared = CollectionId::new();
    let collection = udm_storage::Collection {
        id: shared,
        name: "Shared".into(),
        retention: udm_storage::retention::RetentionPolicy::LatestOnly,
        following: None,
        created: 0,
    };
    t.inner().db.save_collection(&collection).unwrap();
    let alex = friend(&t, "Alex", 1, false);
    let offered = offer(&t, shared, &tree(3), &[alex]);
    let listed = t.compared(shared);
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].build, listed[0].is_current, listed[0].download_bytes),
        (offered, false, Some(80_000)),
        "without a folder, everything"
    );
}

#[test]
fn the_version_mentioned_on_an_item_is_the_one_worth_looking_at() {
    let t = TestEngine::new();
    let (id, builds) = item(&t, &[1]);
    let alex = friend(&t, "Alex", 1, false);
    let sam = friend(&t, "Sam", 2, false);
    let offers = |seeds: &[u64], device: DeviceId, at: i64| {
        let builds: Vec<BuildId> = seeds.iter().map(|seed| offer(&t, id, &tree(*seed), &[])).collect();
        t.inner().db.set_offers(id, device, &builds, at).unwrap();
        builds
    };
    let mentioned = || match t.item(id).status {
        ItemStatus::OtherVersionAvailable { version, relationship, .. } => Some((version.build, relationship)),
        ItemStatus::Ready => None,
        other => panic!("{other:?}"),
    };
    assert_eq!(mentioned(), None);
    let [two, three] = offers(&[2, 3], alex, 100)[..] else { panic!() };
    let four = offers(&[4], sam, 200)[0];
    assert_eq!(mentioned(), Some((four, Relationship::Unknown)), "nothing is known: the latest offer");
    // Being offered last does not make it newer, and a known order counts more.
    t.engine.relate_versions(id, four, RelationChoice::Older, builds[0]).unwrap();
    t.engine.relate_versions(id, two, RelationChoice::Newer, builds[0]).unwrap();
    assert_eq!(mentioned(), Some((two, Relationship::Newer(RelationBasis::Person))));
    t.engine.relate_versions(id, three, RelationChoice::Newer, two).unwrap();
    offers(&[4, 2], sam, 300);
    assert_eq!(mentioned(), Some((three, Relationship::Newer(RelationBasis::Person))), "two is replaced by three");
    t.inner().db.set_offers(id, alex, &[], 400).unwrap();
    offers(&[4], sam, 400);
    assert_eq!(mentioned(), Some((four, Relationship::Older(RelationBasis::Person))), "stated as what it is");
}

#[test]
fn a_label_can_use_claims_that_are_not_stored() {
    let t = TestEngine::new();
    let build = BuildId([5; 32]);
    let from_a_patch = VersionClaim {
        build,
        fact: VersionFact::Number("3.1".into()),
        source: MetadataSource::Person,
        confidence: Confidence::Official,
        contributor: None,
        recorded_unix: 1,
    };
    let claims = [from_a_patch.received_from(DeviceId([3; 32]))];
    let label = super::label_with(t.inner(), None, build, &claims).unwrap();
    assert_eq!(label.title.as_deref(), Some("V3.1"));
    let (id, builds) = item(&t, &[1]);
    let known = super::label_with(t.inner(), Some(id), builds[0], &claims).unwrap();
    assert_eq!(known.title, None, "claims about another build say nothing");
    assert_eq!(t.engine.versions(id).unwrap().len(), 1);
}

#[test]
fn only_versions_that_are_entirely_here_can_be_offered() {
    let t = TestEngine::new();
    let (id, builds) = item(&t, &[1, 2]);
    let here = || super::measure::complete_here(t.inner(), &crate::items::find(t.inner(), id).unwrap()).unwrap();
    assert_eq!(here(), [builds[1]]);
    // Listed as kept, but part of it is gone.
    t.inner().db.keep_version(id, builds[0], false).unwrap();
    assert_eq!(here(), [builds[1]]);
    // With the file it lacked back in the folder it is whole again, and now
    // the installed one is not: a local change is never offered.
    tree(1).write_to(&t.path("App"));
    crate::items::observe::compare(t.inner(), id).unwrap();
    assert_eq!(here(), [builds[0]]);
    fs::remove_dir_all(t.path("App")).unwrap();
    assert_eq!(here(), []);
}

/// Background work can announce at any moment that the store has changed. What
/// others are offered must not become empty because of that.
#[test]
fn what_can_be_offered_does_not_depend_on_what_is_remembered() {
    let t = TestEngine::new();
    let (id, builds) = item(&t, &[1]);
    let item = crate::items::find(t.inner(), id).unwrap();
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                t.inner().versions.forget();
            }
        });
        let offered = |_| super::measure::complete_here(t.inner(), &item).unwrap();
        let all: Vec<_> = (0..300).map(offered).collect();
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(all.iter().all(|offered| *offered == [builds[0]]));
    });
}

#[test]
fn what_can_be_collected_at_any_moment_is_not_shown_as_available() {
    let t = TestEngine::new();
    let (id, builds) = item(&t, &[1]);
    let offered = tree(2);
    let other = offer(&t, id, &offered, &[friend(&t, "Alex", 1, false)]);
    let store = t.inner().store().unwrap().clone();
    let blobs = offered.blobs(TEST_CHUNKING);
    let chunks: Vec<BlobRef> = offered
        .manifest(TEST_CHUNKING)
        .files
        .iter()
        .flat_map(|file| &file.chunks)
        .map(|chunk| BlobRef { hash: chunk.hash, len: chunk.len })
        .collect();
    let availability = || {
        t.inner().versions.forget();
        let compared = t.compared(id).into_iter().find(|version| version.build == other).expect("listed");
        assert_eq!(compared.download_bytes, Some(0));
        compared.availability
    };
    // Stored for nobody, as between a version being dropped and the next
    // collection.
    for chunk in &chunks {
        store.put(chunk, &blobs.read(chunk).unwrap()).unwrap();
    }
    store.flush().unwrap();
    assert_eq!(availability(), Availability::Unavailable);
    // Held by a download that may be given up.
    let transaction = TransactionId::new();
    store.add_owner_blobs(Owner::Transaction(transaction), &chunks).unwrap();
    assert_eq!(availability(), Availability::Unavailable);
    // Kept for another item, which knows nothing of this one.
    store.add_owner_blobs(Owner::Version { collection: CollectionId::new(), build: other }, &chunks).unwrap();
    assert_eq!(availability(), Availability::Unavailable);
    store.add_owner_blobs(Owner::Version { collection: id, build: builds[0] }, &chunks).unwrap();
    assert_eq!(availability(), Availability::Offline);
}
