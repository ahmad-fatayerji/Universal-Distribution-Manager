//! What a safety copy asks of the store: gathering what a version needs bit by
//! bit, and handing it over in one step.

use udm_core::testkit::random_bytes;
use udm_core::{BuildId, CollectionId, ErrorKind, InstallationId, TransactionId};

use super::tests::{Fixture, blob, put};
use super::*;
use crate::{Installation, SafetyCopy};

fn build(n: u8) -> BuildId {
    BuildId([n; 32])
}

impl Fixture {
    /// An item with `installed`, of which a copy is wanted.
    fn item(&self, installed: BuildId) -> (CollectionId, InstallationId) {
        let (collection, id) = (self.collection(), InstallationId::new());
        let installation = Installation {
            id,
            collection,
            root: self.dir.path().join(id.to_string()),
            scope: udm_core::scope::TrackedScope::default(),
            chunking: udm_core::testkit::TEST_CHUNKING,
            origin: None,
            base_build: Some(installed),
            active_profile: None,
            applied_build: Some(installed),
            given_build: None,
            last_scan: None,
            last_check: None,
        };
        self.db.save_installation(&installation).unwrap();
        self.db.set_keep_copy(collection, true).unwrap();
        (collection, id)
    }

    /// Gathers these blocks for a copy.
    fn gather(&self, collection: CollectionId, build: BuildId, blobs: &[BlobRef]) -> TransactionId {
        let by = TransactionId::new();
        assert_eq!(self.store.sink(Owner::Transaction(by)).claim(blobs).unwrap(), []);
        self.db.gather_safety_copy(collection, build, by).unwrap();
        by
    }

    /// An item with two finished copies and one that is not.
    pub fn copied_item(&self) -> CollectionId {
        let (collection, installation) = self.item(build(1));
        for n in 1..=2 {
            self.db.set_installed_state(installation, Some(build(n)), None, Some(build(n)), None).unwrap();
            self.gather(collection, build(n), &[]);
            assert!(self.db.finish_safety_copy(collection, build(n)).unwrap());
        }
        let gathering = Some((build(3), self.gather(collection, build(3), &[])));
        let copy = SafetyCopy { keep: true, copied: Some(build(2)), before: Some(build(1)), gathering };
        assert_eq!(self.db.safety_copy(collection).unwrap(), copy);
        collection
    }

    fn kept(&self, collection: CollectionId) -> Vec<(BuildId, bool)> {
        self.db.kept_versions(collection).unwrap().iter().map(|kept| (kept.build, kept.pinned)).collect()
    }
}

#[test]
fn a_sink_claims_what_is_stored_and_tells_what_is_not() {
    let fixture = Fixture::with_packs(tests::SMALL_PACK);
    let blobs: Vec<BlobRef> = (0..9).map(|n| put(&*fixture.store, &random_bytes(n, 3_000))).collect();
    let owner = Owner::Transaction(TransactionId::new());
    let sink = fixture.store.sink(owner);
    let absent = [blob(b"never stored"), blob(b"neither")];
    // In parts, some of them more than once.
    let mut lacking = Vec::new();
    for part in [&blobs[..4], &absent[..1], &blobs[2..], &absent[1..], &blobs[..4], &[]] {
        lacking.extend(sink.claim(part).unwrap());
    }
    assert_eq!(lacking, absent);
    let freed = |needed: &[BlobRef]| {
        let (store, ctx) = (&fixture.store, udm_core::OpContext::detached());
        let packs = store.collectable_bytes(&[owner], needed, &ctx).unwrap().unwrap();
        (store.owned_bytes(owner).unwrap(), store.freed_by_releasing(&[owner], needed).unwrap(), packs >= 9_000)
    };
    assert_eq!(freed(&[]), (27_000, 27_000, true));
    assert_eq!(freed(&blobs[..6]), (27_000, 9_000, true));
    assert_eq!(freed(&blobs), (27_000, 0, false));
    // What was put but not flushed is claimed as well, and what follows a claim
    // is added to it.
    let more = put(&sink, b"just arrived");
    assert_eq!(sink.claim(&[more]).unwrap(), []);
    put(&sink, b"and another");
    sink.flush().unwrap();
    drop(sink);
    let fixture = fixture.reopen();
    assert_eq!(fixture.collect().removed_chunks, 0);
    fixture.store.release_owner(owner).unwrap();
    assert_eq!(fixture.collect().removed_chunks, 11);
}

#[test]
fn a_finished_copy_is_a_kept_version_from_one_moment_to_the_next() {
    let fixture = Fixture::new();
    let (db, store) = (&fixture.db, &fixture.store);
    let (collection, installation) = fixture.item(build(1));
    let one = put(&**store, b"of version 1");
    assert!(!db.finish_safety_copy(collection, build(1)).unwrap(), "nothing was gathered");
    let by = fixture.gather(collection, build(1), &[one]);
    assert_eq!(db.gathering_copies().unwrap(), [by]);

    // Nothing at all happens when it is no longer wanted.
    db.set_keep_copy(collection, false).unwrap();
    assert!(!db.finish_safety_copy(collection, build(1)).unwrap(), "turned off");
    db.set_keep_copy(collection, true).unwrap();
    assert!(!db.finish_safety_copy(collection, build(2)).unwrap(), "something else is installed");
    assert!(!db.finish_safety_copy(CollectionId::new(), build(1)).unwrap(), "removed");
    // Nor when what was gathered has gone.
    store.release_owner(Owner::Transaction(by)).unwrap();
    assert_eq!(db.finish_safety_copy(collection, build(1)).unwrap_err().kind(), ErrorKind::MissingData);
    let copy = SafetyCopy { keep: true, gathering: Some((build(1), by)), ..SafetyCopy::default() };
    assert_eq!((fixture.kept(collection), db.safety_copy(collection).unwrap()), (vec![], copy));

    fixture.gather(collection, build(1), &[one]);
    db.keep_version(collection, build(1), true).unwrap();
    assert!(db.finish_safety_copy(collection, build(1)).unwrap());
    assert_eq!((fixture.kept(collection), store.transactions().unwrap()), (vec![(build(1), true)], vec![]));
    assert_eq!((fixture.collect().removed_chunks, db.gathering_copies().unwrap()), (0, vec![]));

    // The next version replaces it as the copy, and it is remembered as the one
    // before. The same one once more changes neither.
    db.set_installed_state(installation, Some(build(2)), None, Some(build(2)), None).unwrap();
    let two = put(&**store, b"of version 2");
    for _ in 0..2 {
        fixture.gather(collection, build(2), &[one, two]);
        assert!(db.finish_safety_copy(collection, build(2)).unwrap());
        let copy = SafetyCopy { keep: true, copied: Some(build(2)), before: Some(build(1)), gathering: None };
        assert_eq!(db.safety_copy(collection).unwrap(), copy);
    }
    db.forget_kept_version(collection, build(1)).unwrap();
    assert_eq!(fixture.collect().removed_chunks, 0, "version 2 needs both");

    // A copy that is no longer whole, or gone, is none.
    db.retire_safety_copy(collection).unwrap();
    db.retire_safety_copy(collection).unwrap();
    let retired = SafetyCopy { keep: true, before: Some(build(2)), ..SafetyCopy::default() };
    assert_eq!(db.safety_copy(collection).unwrap(), retired);
    fixture.gather(collection, build(2), &[one, two]);
    assert!(db.finish_safety_copy(collection, build(2)).unwrap());
    let copy = SafetyCopy { keep: true, copied: Some(build(2)), ..SafetyCopy::default() };
    assert_eq!(db.safety_copy(collection).unwrap(), copy, "a version does not come before itself");
    db.forget_kept_version(collection, build(2)).unwrap();
    assert_eq!(db.safety_copy(collection).unwrap(), SafetyCopy { copied: None, ..copy });
}

#[test]
fn what_was_gathered_for_another_version_goes_when_the_next_one_has_taken_its_part() {
    let fixture = Fixture::new();
    let (collection, _) = fixture.item(build(2));
    let blobs = [b"of version 1", b"of both     "].map(|bytes| put(&*fixture.store, bytes));
    let first = fixture.gather(collection, build(1), &blobs);
    let second = fixture.gather(collection, build(2), &blobs[1..]);
    assert_ne!(first, second);
    assert_eq!(fixture.store.transactions().unwrap(), [second]);
    assert_eq!(fixture.collect().removed_chunks, 1);
}

#[test]
fn a_copy_that_is_off_can_be_given_up_whole_or_halfway() {
    let fixture = Fixture::new();
    let (db, store) = (&fixture.db, &fixture.store);
    let (collection, installation) = fixture.item(build(1));
    let gather = || fixture.gather(collection, build(1), &[put(&**store, b"of version 1")]);
    let by = gather();
    db.forget_safety_copy(collection, true).unwrap();
    assert_eq!(store.transactions().unwrap(), [by], "not while it is on");
    db.set_keep_copy(collection, false).unwrap();
    db.forget_safety_copy(collection, true).unwrap();
    assert_eq!(fixture.collect().removed_chunks, 1);

    for pinned in [false, true] {
        db.set_keep_copy(collection, true).unwrap();
        gather();
        assert!(db.finish_safety_copy(collection, build(1)).unwrap());
        db.keep_version(collection, build(1), pinned).unwrap();
        db.set_keep_copy(collection, false).unwrap();
        db.forget_safety_copy(collection, true).unwrap();
        assert_eq!(fixture.collect().removed_chunks, 1);
        assert_eq!(fixture.kept(collection), if pinned { vec![(build(1), true)] } else { vec![] });
        assert_eq!(db.safety_copy(collection).unwrap(), SafetyCopy::default());
    }

    // Once it is not the installed version, it is one like any other.
    db.set_keep_copy(collection, true).unwrap();
    gather();
    assert!(db.finish_safety_copy(collection, build(1)).unwrap());
    gather();
    db.set_keep_copy(collection, false).unwrap();
    db.forget_safety_copy(collection, false).unwrap();
    let copy = SafetyCopy { copied: Some(build(1)), ..SafetyCopy::default() };
    assert_eq!((db.safety_copy(collection).unwrap(), store.transactions().unwrap()), (copy, vec![]));
    db.set_installed_state(installation, Some(build(2)), None, Some(build(2)), None).unwrap();
    db.set_keep_copy(collection, false).unwrap();
    db.forget_safety_copy(collection, true).unwrap();
    assert_eq!((fixture.kept(collection).len(), fixture.collect().removed_chunks), (1, 0));
}

#[test]
fn what_another_collection_keeps_does_not_last_for_this_one() {
    let fixture = Fixture::new();
    let store = &fixture.store;
    let (here, there) = (fixture.collection(), fixture.collection());
    let blobs: Vec<BlobRef> = (0..5).map(|n| put(&**store, &random_bytes(n, 100))).collect();
    let owners = [
        Owner::Version { collection: here, build: build(1) },
        Owner::ProfileOriginals(here),
        Owner::Version { collection: there, build: build(1) },
        Owner::Transaction(TransactionId::new()),
    ];
    for (owner, blob) in owners.iter().zip(&blobs) {
        store.set_owner_blobs(*owner, &[*blob]).unwrap();
    }
    let passing = |collection| {
        let mut passing = store.passing(&store.lasting(collection).unwrap(), blobs.clone()).unwrap();
        passing.sort_by_key(|blob| blobs.iter().position(|other| other == blob));
        passing
    };
    assert_eq!(passing(here), &blobs[2..]);
    assert_eq!(passing(there), [blobs[0], blobs[1], blobs[3], blobs[4]]);
}
