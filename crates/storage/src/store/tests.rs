use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use proptest::prelude::*;
use udm_core::package::Package;
use udm_core::scope::TrackedScope;
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{
    BlobRef, BlobSink, BlobSource, BuildId, CancelToken, CollectionId, ContentHash, ErrorKind, InstallationId,
    Manifest, OpContext, PackageId, TransactionId,
};

use super::*;
use crate::retention::RetentionPolicy;
use crate::{Collection, Installation};

/// So small that a few chunks fill a pack.
pub(super) const SMALL_PACK: u64 = 20_000;

pub(super) struct Fixture {
    pub store: Arc<ChunkStore>,
    pub db: Database,
    /// Last, because Windows deletes no files that are open.
    pub dir: tempfile::TempDir,
}

impl Fixture {
    pub fn new() -> Self {
        Self::with_packs(pack::TARGET)
    }

    pub fn with_packs(target: u64) -> Self {
        Self::at(tempfile::tempdir().unwrap(), target)
    }

    fn at(dir: tempfile::TempDir, target: u64) -> Self {
        let db = Database::open(&dir.path().join("udm.db")).unwrap();
        let store = Arc::new(ChunkStore::open_with(&dir.path().join("history"), &db, target).unwrap());
        Self { dir, db, store }
    }

    /// As after a restart: nothing kept in memory survives.
    pub fn reopen(self) -> Self {
        let Self { dir, db, store } = self;
        let target = store.appender.target;
        drop(store);
        drop(db);
        Self::at(dir, target)
    }

    pub fn collection(&self) -> CollectionId {
        let id = CollectionId::new();
        let value =
            Collection { id, name: "Game".into(), retention: RetentionPolicy::LatestOnly, following: None, created: 1 };
        self.db.save_collection(&value).unwrap();
        id
    }

    pub fn pack_files(&self) -> Vec<PathBuf> {
        let folder = self.store.folder();
        pack::list(&folder).unwrap().into_iter().map(|(n, _)| pack::path(&folder, n)).collect()
    }

    fn usage(&self, collection: CollectionId) -> CollectionUsage {
        self.store.usage().unwrap().collections.remove(&collection).unwrap_or_default()
    }

    pub fn collect(&self) -> GcReport {
        self.store.collect_garbage(false, &OpContext::detached()).unwrap()
    }
}

pub(super) fn blob(bytes: &[u8]) -> BlobRef {
    BlobRef { hash: ContentHash::of(bytes), len: bytes.len() as u32 }
}

pub(super) fn put(sink: &dyn BlobSink, bytes: &[u8]) -> BlobRef {
    let reference = blob(bytes);
    sink.put(&reference, bytes).unwrap();
    reference
}

/// Puts every chunk of a tree.
fn put_tree(sink: &dyn BlobSink, tree: &Tree) -> Manifest {
    let manifest = tree.manifest(TEST_CHUNKING);
    let blobs = tree.blobs(TEST_CHUNKING);
    for chunk in manifest.files.iter().flat_map(|f| &f.chunks) {
        let reference = BlobRef { hash: chunk.hash, len: chunk.len };
        sink.put(&reference, &blobs.read(&reference).unwrap()).unwrap();
    }
    manifest
}

fn chunks(manifest: &Manifest) -> Vec<BlobRef> {
    manifest.files.iter().flat_map(|f| f.chunks.iter().map(|c| BlobRef { hash: c.hash, len: c.len })).collect()
}

#[test]
fn stores_compressed_and_raw_chunks_and_reads_them_after_reopening() {
    let fixture = Fixture::new();
    let text = vec![b'a'; 60_000];
    let noise = random_bytes(1, 60_000);
    let (a, b, empty) = (put(&*fixture.store, &text), put(&*fixture.store, &noise), put(&*fixture.store, b""));
    assert_eq!(fixture.store.read(&a).unwrap(), text, "readable before the flush");
    put(&*fixture.store, &text);
    fixture.store.set_owner_blobs(Owner::Cache, &[a, b, empty]).unwrap();
    let on_disk = fixture.store.total_bytes().unwrap();
    assert!(on_disk > 60_000 && on_disk < 61_000, "text compresses, noise is stored once: {on_disk}");

    let fixture = fixture.reopen();
    for (reference, expected) in [(a, &text[..]), (b, &noise[..]), (empty, &[][..])] {
        assert!(fixture.store.contains(&reference));
        assert_eq!(fixture.store.read(&reference).unwrap(), expected);
    }
    let absent = blob(b"never stored");
    assert!(!fixture.store.contains(&absent));
    assert_eq!(fixture.store.read(&absent).unwrap_err().kind(), ErrorKind::MissingData);
    let huge = BlobRef { hash: a.hash, len: u32::MAX };
    assert_eq!(fixture.store.read(&huge).unwrap_err().kind(), ErrorKind::LimitExceeded);
    assert_eq!(fixture.store.put(&a, b"other bytes").unwrap_err().kind(), ErrorKind::Corrupted);
    assert_eq!(fixture.pack_files().len(), 1, "the pack is continued after reopening");
}

#[test]
fn one_folder_has_one_user_and_one_database() {
    let fixture = Fixture::new();
    let folder = fixture.store.folder();
    let again = ChunkStore::open(&folder, &fixture.db).map(drop);
    assert_eq!(again.unwrap_err().kind(), ErrorKind::Busy);

    put(&*fixture.store, b"something");
    fixture.store.flush().unwrap();
    drop(fixture.store);
    let other = Database::open(&fixture.dir.path().join("other.db")).unwrap();
    assert_eq!(ChunkStore::open(&folder, &other).map(drop).unwrap_err().kind(), ErrorKind::Conflict);

    // Nor are packs adopted whose mark was lost.
    fs::write(folder.join(LOCK_FILE), "").unwrap();
    assert_eq!(ChunkStore::open(&folder, &other).map(drop).unwrap_err().kind(), ErrorKind::Conflict);
    drop(other);

    fs::rename(&folder, fixture.dir.path().join("unplugged")).unwrap();
    let missing = ChunkStore::open(&folder, &fixture.db).map(drop);
    assert_eq!(missing.unwrap_err().kind(), ErrorKind::NotFound);
    assert!(!folder.exists(), "no empty store is created in its place");
}

#[test]
fn a_crash_before_the_index_commit_leaves_only_dead_bytes() {
    let fixture = Fixture::new();
    let kept = put(&*fixture.store, &random_bytes(1, 50_000));
    fixture.store.set_owner_blobs(Owner::Cache, &[kept]).unwrap();
    // Written to the pack, never flushed: the process "dies" here.
    let lost = put(&*fixture.store, &random_bytes(2, 200_000));
    assert_eq!(fixture.store.read(&lost).unwrap().len(), 200_000);
    let fixture = fixture.reopen();

    assert!(!fixture.store.contains(&lost));
    assert_eq!(fixture.store.read(&kept).unwrap(), random_bytes(1, 50_000));
    let owned = fixture.store.set_owner_blobs(Owner::Cache, &[kept, lost]);
    assert_eq!(owned.unwrap_err().kind(), ErrorKind::MissingData);
    let report = fixture.collect();
    assert_eq!(report.freed_bytes, 200_000);
    assert_eq!(fixture.store.read(&kept).unwrap(), random_bytes(1, 50_000));
}

#[test]
fn concurrent_puts_store_each_chunk_once() {
    let fixture = Fixture::new();
    let data: Vec<Vec<u8>> = (0..64).map(|seed| random_bytes(seed, 8_000)).collect();
    std::thread::scope(|scope| {
        for thread in 0..8 {
            let (store, data) = (&*fixture.store, &data);
            scope.spawn(move || {
                for i in 0..data.len() {
                    put(store, &data[(i + thread * 7) % data.len()]);
                    if i % 20 == thread {
                        store.flush().unwrap();
                    }
                }
            });
        }
    });
    let blobs: Vec<BlobRef> = data.iter().map(|d| blob(d)).collect();
    fixture.store.set_owner_blobs(Owner::Cache, &blobs).unwrap();
    assert_eq!(fixture.store.total_bytes().unwrap(), pack::HEADER + 64 * 8_000);
    for (reference, bytes) in blobs.iter().zip(&data) {
        assert_eq!(&fixture.store.read(reference).unwrap(), bytes);
    }
}

#[test]
fn damaged_bytes_are_detected_and_repaired_by_the_next_put() {
    let fixture = Fixture::new();
    let noise = random_bytes(1, 40_000);
    let text = vec![b'z'; 40_000];
    let (a, b) = (put(&*fixture.store, &noise), put(&*fixture.store, &text));
    fixture.store.set_owner_blobs(Owner::Cache, &[a, b]).unwrap();
    let pack = fixture.pack_files().remove(0);
    let mut bytes = fs::read(&pack).unwrap();
    let length = bytes.len();
    bytes[pack::HEADER as usize + 100] ^= 1;
    bytes[length - 3] ^= 1;
    fs::write(&pack, &bytes).unwrap();

    for reference in [a, b] {
        assert_eq!(fixture.store.read(&reference).unwrap_err().kind(), ErrorKind::Corrupted);
        assert!(!fixture.store.contains(&reference), "damaged data is not reported as available");
    }
    put(&*fixture.store, &noise);
    fixture.store.flush().unwrap();
    assert_eq!(fixture.store.read(&a).unwrap(), noise);

    // A pack cut short.
    let file = fs::OpenOptions::new().write(true).open(&pack).unwrap();
    file.set_len(pack::HEADER + 10).unwrap();
    assert_eq!(fixture.store.read(&a).unwrap_err().kind(), ErrorKind::Corrupted);
}

#[test]
fn collection_keeps_owned_and_new_chunks_and_compacts_packs() {
    let fixture = Fixture::new();
    let collection = fixture.collection();
    let old = Owner::Version { collection, build: BuildId([1; 32]) };
    let dead: Vec<BlobRef> = (0..10).map(|s| put(&*fixture.store, &random_bytes(s, 30_000))).collect();
    let live = put(&*fixture.store, &random_bytes(100, 30_000));
    fixture.store.set_owner_blobs(old, &dead).unwrap();
    fixture.store.set_owner_blobs(Owner::Cache, &[live]).unwrap();
    let fresh = put(&*fixture.store, &random_bytes(101, 30_000));
    assert_eq!(fixture.collect().freed_bytes, 0);

    let would_free =
        |released: &[Owner]| fixture.store.collectable_bytes(released, &[], &OpContext::detached()).unwrap();
    assert_eq!((would_free(&[]), would_free(&[old])), (Some(0), Some(300_000)));
    // Too little of the pack to be worth copying the rest.
    assert_eq!(would_free(&[Owner::Cache, Owner::Transaction(TransactionId::new())]), Some(0));
    {
        let _running = fixture.store.upkeep.lock();
        assert_eq!(would_free(&[old]), None, "it does not wait for a collection or a move");
    }
    fixture.store.release_owner(old).unwrap();
    assert_eq!(would_free(&[old]), Some(300_000));
    let preview = fixture.store.collect_garbage(true, &OpContext::detached()).unwrap();
    assert_eq!((preview.freed_bytes, preview.removed_chunks, preview.rewritten_packs), (300_000, 10, 1));
    assert!(fixture.store.contains(&dead[0]), "a dry run removes nothing");

    let before = fixture.pack_files();
    let cancelled = CancelToken::new();
    cancelled.cancel();
    let ctx = OpContext::new(Arc::new(|_| {}), cancelled);
    assert_eq!(fixture.store.collect_garbage(false, &ctx).unwrap_err().kind(), ErrorKind::Cancelled);
    assert_eq!(fixture.pack_files(), before);

    assert_eq!(fixture.collect(), preview);
    assert_ne!(fixture.pack_files(), before);
    assert_eq!(fixture.store.total_bytes().unwrap(), pack::HEADER + 60_000);
    assert!(!fixture.store.contains(&dead[0]));
    assert_eq!(fixture.store.read(&live).unwrap(), random_bytes(100, 30_000));
    assert_eq!(fixture.store.read(&fresh).unwrap(), random_bytes(101, 30_000));
    let later = put(&*fixture.store, &random_bytes(102, 30_000));
    fixture.store.flush().unwrap();
    assert_eq!(fixture.store.read(&later).unwrap(), random_bytes(102, 30_000));
}

/// What `udm-network` asks of the place a download lands in.
trait Landing: BlobSource + BlobSink {}
impl<T: BlobSource + BlobSink> Landing for T {}

#[test]
fn a_sink_protects_its_chunks_and_owns_them_once_flushed() {
    let fixture = Fixture::new();
    let owner = Owner::Transaction(TransactionId::new());
    let first = fixture.store.sink(owner);
    let second = fixture.store.sink(Owner::Cache);
    let shared = put(&first, b"shared by two operations");
    put(&second, b"shared by two operations");
    put(&second, b"shared by two operations");
    first.flush().unwrap();
    // The first owner lets go before the second has claimed it.
    fixture.store.release_owner(owner).unwrap();
    assert_eq!(fixture.collect().removed_chunks, 0);
    second.flush().unwrap();
    drop((first, second));
    assert_eq!(fixture.collect().removed_chunks, 0);

    // A download that finds a chunk here already keeps it as well.
    let landing: Arc<dyn Landing> = Arc::new(fixture.store.sink(owner));
    assert!(landing.contains(&shared) && !landing.contains(&blob(b"absent")));
    assert_eq!(landing.read(&shared).unwrap(), b"shared by two operations");
    let more = put(&*landing, b"arrived first");
    landing.flush().unwrap();
    let last = put(&*landing, b"arrived second");
    landing.flush().unwrap();
    drop(landing);
    fixture.store.release_owner(Owner::Cache).unwrap();
    assert_eq!(fixture.collect().removed_chunks, 0);
    assert_eq!(
        fixture.store.transactions().unwrap(),
        [match owner {
            Owner::Transaction(id) => id,
            _ => unreachable!(),
        }]
    );
    // Somebody else replacing what the owner has does not confuse a sink.
    let sink = fixture.store.sink(owner);
    put(&sink, b"arrived third");
    sink.flush().unwrap();
    fixture.store.set_owner_blobs(owner, &[shared]).unwrap();
    assert!(sink.contains(&more) && sink.contains(&last));
    sink.flush().unwrap();
    drop(sink);
    assert_eq!(fixture.collect().removed_chunks, 1, "only the third is not needed");
    assert!(fixture.store.contains(&more) && fixture.store.contains(&last));

    let abandoned = fixture.store.sink(Owner::Cache);
    let orphan = put(&abandoned, b"never flushed");
    drop(abandoned);
    assert_eq!(fixture.collect().removed_chunks, 1);
    assert!(!fixture.store.contains(&orphan) && fixture.store.contains(&shared));
}

#[test]
fn shared_chunks_are_counted_once_and_versions_restore_from_what_is_kept() {
    let fixture = Fixture::new();
    let collection = fixture.collection();
    let v1 = Tree::new().file("data/same.bin", random_bytes(1, 100_000)).file("game.bin", random_bytes(2, 100_000));
    let v2 = Tree::new().file("data/same.bin", random_bytes(1, 100_000)).file("game.bin", random_bytes(3, 100_000));
    let (m1, m2) = (v1.manifest(TEST_CHUNKING), v2.manifest(TEST_CHUNKING));
    let (set1, set2) = (chunk_set(&m1), chunk_set(&m2));

    // Updating V1 -> V2 keeps only what V2 does not have.
    let only = |manifest: &Manifest, other: &HashSet<ContentHash>| -> Vec<BlobRef> {
        chunks(manifest).into_iter().filter(|c| !other.contains(&c.hash)).collect()
    };
    let source = v1.blobs(TEST_CHUNKING);
    let history = fixture.store.sink(Owner::Version { collection, build: m1.build_id() });
    for chunk in only(&m1, &set2) {
        history.put(&chunk, &source.read(&chunk).unwrap()).unwrap();
    }
    history.flush().unwrap();
    drop(history);
    assert!(fixture.store.missing_blobs(&m1, &set2).unwrap().is_empty(), "V1 is available offline");
    assert!(!fixture.store.missing_blobs(&m1, &HashSet::new()).unwrap().is_empty());
    assert_eq!(fixture.store.missing_blobs(&m2, &set1).unwrap(), {
        let mut unique = only(&m2, &set1);
        unique.dedup();
        unique
    });

    // Going back to V1 keeps V2's own chunks, so switching again works.
    let source = v2.blobs(TEST_CHUNKING);
    let history = fixture.store.sink(Owner::Version { collection, build: m2.build_id() });
    for chunk in only(&m2, &set1) {
        history.put(&chunk, &source.read(&chunk).unwrap()).unwrap();
    }
    history.flush().unwrap();
    drop(history);
    assert!(fixture.store.missing_blobs(&m2, &set1).unwrap().is_empty());

    // A whole version on top: its shared file costs nothing twice.
    let full = Owner::Version { collection, build: BuildId([9; 32]) };
    put_tree(&*fixture.store, &v1);
    fixture.store.set_owner_blobs(full, &chunks(&m1)).unwrap();
    let usage = fixture.usage(collection);
    assert_eq!(usage.history_bytes, 300_000);
    assert_eq!(usage.stored_bytes, 300_000);
    assert_eq!(usage.logical_bytes, 400_000);
    let of = |build| *usage.versions.iter().find(|v| v.build == build).unwrap();
    assert_eq!(of(m1.build_id()).unique_bytes, 0, "everything of it is also in the full copy");
    assert_eq!(of(BuildId([9; 32])).unique_bytes, 100_000);
    assert_eq!(of(m2.build_id()).unique_bytes, 100_000);
    let added = fixture.store.added_bytes(collection, &[BuildId([9; 32]), m1.build_id(), m2.build_id()]);
    assert_eq!(added.unwrap(), [200_000, 0, 100_000]);

    // What is not there cannot be given to anybody, and says so.
    let absent = BlobRef { hash: ContentHash::of(b"absent"), len: 6 };
    let wanted = [absent, only(&m1, &set2)[0], absent, only(&m2, &set1)[0]];
    assert_eq!(fixture.store.missing(wanted.to_vec()).unwrap(), [absent]);
    let some = Owner::Version { collection, build: BuildId([8; 32]) };
    assert!(fixture.store.add_owner_blobs(some, &wanted).is_err());
    assert_eq!(fixture.usage(collection).versions.len(), 3, "all or nothing");
    assert_eq!(fixture.store.add_stored_blobs(some, &wanted).unwrap(), [absent]);
    let given = *fixture.usage(collection).versions.iter().find(|v| v.build == BuildId([8; 32])).unwrap();
    assert_eq!(given.logical_bytes, u64::from(wanted[1].len) + u64::from(wanted[3].len));
    fixture.store.release_owner(some).unwrap();

    // A missing pack is not reported as available.
    for pack in fixture.pack_files() {
        fs::remove_file(pack).unwrap();
    }
    assert!(!fixture.store.missing_blobs(&m1, &set2).unwrap().is_empty());
}

#[test]
fn moving_copies_verifies_switches_and_cleans_up() {
    let fixture = Fixture::new();
    let data = random_bytes(5, 80_000);
    let reference = put(&*fixture.store, &data);
    fixture.store.set_owner_blobs(Owner::Cache, &[reference]).unwrap();
    let old = fixture.store.folder();
    let new = fixture.dir.path().join("elsewhere");

    let occupied = fixture.dir.path().join("occupied");
    fs::create_dir(&occupied).unwrap();
    fs::write(occupied.join("00000007.udmpack"), "someone else's").unwrap();
    let ctx = OpContext::detached();
    assert_eq!(fixture.store.move_to(&occupied, &ctx).unwrap_err().kind(), ErrorKind::Conflict);
    let cancelled = CancelToken::new();
    cancelled.cancel();
    let stopped = OpContext::new(Arc::new(|_| {}), cancelled);
    assert_eq!(fixture.store.move_to(&new, &stopped).unwrap_err().kind(), ErrorKind::Cancelled);
    assert!(pack::list(&new).unwrap().is_empty());
    assert_eq!(fixture.store.folder(), old);
    fixture.store.move_to(&old, &ctx).unwrap();
    assert_eq!(fixture.store.read(&reference).unwrap(), data);

    fixture.store.move_to(&new, &ctx).unwrap();
    assert_eq!(fixture.store.folder(), new);
    assert_eq!(fixture.store.read(&reference).unwrap(), data);
    assert!(pack::list(&old).unwrap().is_empty());
    let more = put(&*fixture.store, &random_bytes(6, 10));
    fixture.store.flush().unwrap();

    // The database remembers the new place, whatever the caller suggests.
    let fixture = fixture.reopen();
    assert_eq!(fixture.store.folder(), new);
    assert_eq!(fixture.store.read(&reference).unwrap(), data);
    assert!(fixture.store.contains(&more));
}

#[test]
fn packages_and_profiles_survive_base_updates_and_release_their_content() {
    let fixture = Fixture::new();
    let collection = fixture.collection();
    let base = Tree::new().file("a.cfg", "original").file("b.bin", random_bytes(1, 30_000));
    let modded = base.clone().file("a.cfg", "modded").file("mods/new.bin", random_bytes(2, 30_000)).without("b.bin");
    let manifest = modded.manifest(TEST_CHUNKING);
    let package = Package::from_difference("Mod".into(), &base.manifest(TEST_CHUNKING), &manifest).unwrap();

    let missing = fixture.store.add_package(collection, &package, 5);
    assert_eq!(missing.unwrap_err().kind(), ErrorKind::MissingData);
    assert!(fixture.db.package(package.id).unwrap().is_none());
    put_tree(&*fixture.store, &modded);
    fixture.store.add_package(collection, &package, 5).unwrap();
    assert_eq!(fixture.db.packages(collection).unwrap(), std::slice::from_ref(&package));

    let profile = fixture.db.create_profile(collection, "Modded", &[package.id]).unwrap();
    let copy = fixture.db.duplicate_profile(profile, "Copy").unwrap();
    fixture.db.rename_profile(copy, "Spare").unwrap();
    let unknown = fixture.db.create_profile(collection, "x", &[PackageId::new()]);
    assert_eq!(unknown.unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(fixture.db.create_profile(collection, " ", &[]).unwrap_err().kind(), ErrorKind::Malformed);
    let twice = fixture.db.set_profile_packages(profile, &[(package.id, true), (package.id, true)]);
    assert_eq!(twice.unwrap_err().kind(), ErrorKind::Malformed);
    assert_eq!(fixture.db.profiles(collection).unwrap().len(), 2);

    let installation = Installation {
        id: InstallationId::new(),
        collection,
        root: fixture.dir.path().join("game"),
        scope: TrackedScope::everything(),
        chunking: TEST_CHUNKING,
        origin: None,
        base_build: Some(manifest.build_id()),
        active_profile: Some(profile),
        applied_build: None,
        given_build: None,
        last_scan: None,
        last_check: None,
    };
    fixture.db.save_installation(&installation).unwrap();
    assert_eq!(fixture.db.delete_profile(profile).unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(fixture.db.delete_package(package.id).unwrap_err().kind(), ErrorKind::Busy);

    // An update of the base switches the add-on off and keeps it.
    fixture.db.switch_off_packages(profile, &[package.id]).unwrap();
    let entry = fixture.db.profile(profile).unwrap().unwrap().packages[0];
    assert!(!entry.enabled && entry.switched_off_by_update);
    fixture.db.set_profile_packages(profile, &[(package.id, false)]).unwrap();
    assert!(fixture.db.profile(profile).unwrap().unwrap().packages[0].switched_off_by_update);
    assert_eq!(fixture.collect().removed_chunks, 0, "a switched-off add-on keeps its content");

    fixture.db.set_installed_state(installation.id, installation.base_build, None, None, None).unwrap();
    fixture.db.delete_profile(profile).unwrap();
    assert!(fixture.db.package(package.id).unwrap().is_some(), "deleting a profile keeps add-ons");
    fixture.db.delete_package(package.id).unwrap();
    assert!(fixture.db.profile(copy).unwrap().unwrap().packages.is_empty());
    assert!(fixture.collect().removed_chunks > 0);
}

#[test]
fn an_addon_for_protected_files_is_kept_but_never_enabled() {
    let fixture = Fixture::new();
    let collection = fixture.collection();
    let files = Tree::new().file("steam_api64.dll", random_bytes(1, 5_000));
    let manifest = put_tree(&*fixture.store, &files);
    let package = Package::from_overlay("x".into(), &Manifest::empty(TEST_CHUNKING), &manifest).unwrap();
    assert!(!package.protected_paths().is_empty());
    fixture.store.add_package(collection, &package, 1).unwrap();
    assert_eq!(fixture.db.package_ids(collection).unwrap(), [package.id]);
    let refused = fixture.db.create_profile(collection, "P", &[package.id]);
    assert_eq!(refused.unwrap_err().kind(), ErrorKind::ProtectedComponent);
    assert!(fixture.db.profiles(collection).unwrap().is_empty());
    let profile = fixture.db.create_profile(collection, "P", &[]).unwrap();
    let refused = fixture.db.set_profile_packages(profile, &[(package.id, true)]);
    assert_eq!(refused.unwrap_err().kind(), ErrorKind::ProtectedComponent);
    fixture.db.set_profile_packages(profile, &[(package.id, false)]).unwrap();
}

#[test]
fn usage_says_what_each_thing_takes_and_what_removing_it_frees() {
    let fixture = Fixture::new();
    let (collection, store) = (fixture.collection(), &fixture.store);
    let chunk = |n: u64| put(&**store, &random_bytes(n, 1_000 * (n as usize + 1)));
    let blobs: Vec<BlobRef> = (0..5).map(chunk).collect();
    let version = |n: u8| Owner::Version { collection, build: BuildId([n; 32]) };
    let work = Owner::Transaction(TransactionId::new());
    store.set_owner_blobs(version(1), &[blobs[0], blobs[1]]).unwrap();
    store.set_owner_blobs(version(2), &[blobs[1], blobs[2]]).unwrap();
    store.set_owner_blobs(Owner::ProfileOriginals(collection), &[blobs[2], blobs[3]]).unwrap();
    store.set_owner_blobs(work, &[blobs[3], blobs[4], blobs[4]]).unwrap();
    let files = Tree::new().file("x", random_bytes(3, 4_000));
    let package = put_tree(&**store, &files);
    let package = Package::from_overlay("x".into(), &Manifest::empty(TEST_CHUNKING), &package).unwrap();
    store.add_package(collection, &package, 1).unwrap();

    let usage = store.usage().unwrap();
    assert_eq!(usage.temporary_bytes, 5_000, "what only unfinished work needs");
    let of = &usage.collections[&collection];
    assert_eq!((of.logical_bytes, of.history_bytes), (3_000 + 5_000, 6_000));
    assert_eq!((of.stored_bytes, of.versions[0].unique_bytes, of.versions[1].unique_bytes), (14_000, 1_000, 0));
    assert_eq!((of.packages[0].package, of.packages[0].stored_bytes), (package.id, 4_000));
    assert_eq!(of.profile_bytes, 8_000);

    assert_eq!(store.freed_by_releasing(&[version(1)], &[]).unwrap(), 1_000);
    assert_eq!(store.freed_by_releasing(&[version(1), version(2)], &[]).unwrap(), 3_000);
    let everything = [version(1), version(2), Owner::ProfileOriginals(collection), Owner::Package(package.id), work];
    assert_eq!(store.freed_by_releasing(&everything, &[]).unwrap(), 19_000);
    everything.iter().for_each(|owner| store.release_owner(*owner).unwrap());
    // The add-on's content was split into chunks of its own.
    assert_eq!(fixture.collect().freed_bytes, 19_000 + pack::HEADER);
}

#[test]
fn the_store_is_refused_inside_a_batch() {
    let fixture = Fixture::new();
    let kept = put(&*fixture.store, b"x");
    let kinds = fixture
        .db
        .batch(|| {
            let store = &fixture.store;
            assert!(!store.contains(&kept));
            Ok([
                store.put(&kept, b"x").unwrap_err().kind(),
                store.read(&kept).unwrap_err().kind(),
                store.flush().unwrap_err().kind(),
                store.set_owner_blobs(Owner::Cache, &[kept]).unwrap_err().kind(),
                store.collect_garbage(false, &OpContext::detached()).unwrap_err().kind(),
                store.move_to(&fixture.dir.path().join("moved"), &OpContext::detached()).unwrap_err().kind(),
            ])
        })
        .unwrap();
    assert_eq!(kinds, [ErrorKind::Internal; 6]);
    assert!(fixture.store.contains(&kept));
}

#[test]
fn a_shortened_newest_pack_is_not_continued() {
    let fixture = Fixture::new();
    let blobs: Vec<BlobRef> = (0..3).map(|n| put(&*fixture.store, &random_bytes(n, 1_000))).collect();
    fixture.store.set_owner_blobs(Owner::Cache, &blobs).unwrap();
    let pack = fixture.pack_files().remove(0);
    fs::OpenOptions::new().write(true).open(&pack).unwrap().set_len(1_500).unwrap();
    // Nor does it matter that something cleaned up the lock file.
    let folder = fixture.store.folder();
    let Fixture { dir, db, store } = fixture;
    drop((store, db));
    fs::remove_file(folder.join(LOCK_FILE)).unwrap();
    let fixture = Fixture::at(dir, pack::TARGET);
    let new = put(&*fixture.store, &random_bytes(9, 3_000));
    fixture.store.flush().unwrap();
    assert_eq!(fixture.pack_files().len(), 2, "places that were given out once are not used again");
    assert_eq!(fixture.store.read(&new).unwrap(), random_bytes(9, 3_000));
    assert_eq!(fixture.store.read(&blobs[0]).unwrap(), random_bytes(0, 1_000));
    assert!(!fixture.store.contains(&blobs[2]));
}

#[test]
fn removing_a_collection_releases_everything_it_owned() {
    let fixture = Fixture::new();
    let collection = fixture.collection();
    let tree = Tree::new().file("mods/x", random_bytes(3, 20_000));
    let manifest = put_tree(&*fixture.store, &tree);
    let package = Package::from_overlay("x".into(), &Manifest::empty(TEST_CHUNKING), &manifest).unwrap();
    fixture.store.add_package(collection, &package, 1).unwrap();
    fixture.store.set_owner_blobs(Owner::ProfileOriginals(collection), &chunks(&manifest)).unwrap();
    fixture.db.keep_version(collection, manifest.build_id(), true).unwrap();
    let version = Owner::Version { collection, build: manifest.build_id() };
    fixture.store.set_owner_blobs(version, &chunks(&manifest)).unwrap();
    assert_eq!(fixture.usage(collection).stored_bytes, 20_000);

    fixture.db.forget_kept_version(collection, manifest.build_id()).unwrap();
    assert!(fixture.usage(collection).versions.is_empty());
    assert_eq!(fixture.usage(collection).profile_bytes, 20_000);
    fixture.db.remove_collection(collection).unwrap();
    assert!(fixture.collect().removed_chunks > 0);
    assert_eq!(fixture.store.total_bytes().unwrap(), 0);
}

#[derive(Debug, Clone)]
enum Operation {
    Set(usize, Vec<usize>),
    Add(usize, Vec<usize>),
    Release(usize),
    Put(usize),
    Collect,
    Restart,
}

fn operations() -> impl Strategy<Value = Vec<Operation>> {
    let some = || prop::collection::vec(0..12usize, 0..6);
    let one = prop_oneof![
        3 => (0..4usize, some()).prop_map(|(o, c)| Operation::Set(o, c)),
        1 => (0..4usize, some()).prop_map(|(o, c)| Operation::Add(o, c)),
        2 => (0..4usize).prop_map(Operation::Release),
        3 => (0..12usize).prop_map(Operation::Put),
        3 => Just(Operation::Collect),
        1 => Just(Operation::Restart),
    ];
    prop::collection::vec(one, 1..30)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, ..ProptestConfig::default() })]

    /// Against a model: after any history, everything owned or put since the
    /// last restart and not given up is readable, and collecting removes
    /// exactly the rest.
    #[test]
    fn collection_never_removes_what_is_needed(steps in operations()) {
        let data: Vec<Vec<u8>> = (0..12).map(|i| random_bytes(i, 3_000 + i as usize)).collect();
        let owners = [
            Owner::Cache,
            Owner::Transaction(TransactionId::new()),
            Owner::ProfileOriginals(CollectionId::new()),
            Owner::Version { collection: CollectionId::new(), build: BuildId([7; 32]) },
        ];
        let mut fixture = Fixture::with_packs(SMALL_PACK);
        fixture.db.save_lazily();
        let mut owned: HashMap<usize, HashSet<usize>> = HashMap::new();
        let (mut stored, mut unclaimed) = (HashSet::new(), HashSet::new());
        for step in steps {
            match step {
                Operation::Put(chunk) => {
                    put(&*fixture.store, &data[chunk]);
                    stored.insert(chunk);
                    unclaimed.insert(chunk);
                }
                Operation::Set(owner, wanted) | Operation::Add(owner, wanted) if wanted.iter().any(|c| !stored.contains(c)) => {
                    let blobs: Vec<BlobRef> = wanted.iter().map(|&c| blob(&data[c])).collect();
                    let result = fixture.store.set_owner_blobs(owners[owner], &blobs);
                    prop_assert_eq!(result.unwrap_err().kind(), ErrorKind::MissingData);
                }
                Operation::Set(owner, wanted) => {
                    let blobs: Vec<BlobRef> = wanted.iter().map(|&c| blob(&data[c])).collect();
                    fixture.store.set_owner_blobs(owners[owner], &blobs).unwrap();
                    wanted.iter().for_each(|c| { unclaimed.remove(c); });
                    owned.insert(owner, wanted.into_iter().collect());
                }
                Operation::Add(owner, wanted) => {
                    let blobs: Vec<BlobRef> = wanted.iter().map(|&c| blob(&data[c])).collect();
                    fixture.store.add_owner_blobs(owners[owner], &blobs).unwrap();
                    wanted.iter().for_each(|c| { unclaimed.remove(c); });
                    owned.entry(owner).or_default().extend(wanted);
                }
                Operation::Release(owner) => {
                    fixture.store.release_owner(owners[owner]).unwrap();
                    owned.remove(&owner);
                }
                Operation::Collect => {
                    fixture.collect();
                    stored.retain(|c| unclaimed.contains(c) || owned.values().any(|set| set.contains(c)));
                }
                Operation::Restart => {
                    fixture.store.flush().unwrap();
                    fixture = fixture.reopen();
                    fixture.db.save_lazily();
                    unclaimed.clear();
                }
            }
            for (chunk, bytes) in data.iter().enumerate() {
                if stored.contains(&chunk) {
                    prop_assert_eq!(&fixture.store.read(&blob(bytes)).unwrap(), bytes);
                } else {
                    prop_assert!(!fixture.store.contains(&blob(bytes)));
                }
            }
        }
    }
}
