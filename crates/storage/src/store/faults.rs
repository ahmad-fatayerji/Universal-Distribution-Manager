//! What a crash, a power loss or a failing disk leaves behind, and everything
//! at once from many threads.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use udm_core::testkit::random_bytes;
use udm_core::{BlobRef, BlobSink, BlobSource, ErrorKind, OpContext, TransactionId};

use super::tests::{Fixture, SMALL_PACK, put};
use super::*;
use crate::SafetyCopy;
use crate::repo::rows;

type Watcher = Box<dyn FnMut(&'static str) -> Result<()> + Send>;

/// Lets a test look at the store, or make it fail, at the places it announces.
#[derive(Default)]
pub(super) struct Probe {
    watcher: Mutex<Option<Watcher>>,
    /// How much of each pack is known to be on the disk.
    durable: Mutex<HashMap<u32, u64>>,
}

impl Probe {
    /// The watcher is taken out while it runs, so that what it does to the
    /// store is not watched and cannot wait for itself.
    pub fn reached(&self, place: &'static str) -> Result<()> {
        let Some(mut watch) = self.watcher.lock().take() else { return Ok(()) };
        let result = watch(place);
        self.watcher.lock().get_or_insert(watch);
        result
    }

    pub fn saved(&self, pack: u32, length: u64) {
        self.durable.lock().insert(pack, length);
    }

    fn watch(&self, watcher: impl FnMut(&'static str) -> Result<()> + Send + 'static) {
        *self.watcher.lock() = Some(Box::new(watcher));
    }
}

/// How the running system is cut off.
#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    /// The process dies. What it wrote is there.
    Killed,
    /// Packs keep only what was flushed to the disk.
    PowerCut,
    /// The same, but the files already had their new length, without the data.
    PowerCutLeavingZeros,
}

fn copy_folder(from: &Path, to: &Path, end: End, durable: &HashMap<u32, u64>) {
    fs::create_dir_all(to).unwrap();
    // The lock file cannot be read while the store is running.
    for (number, length) in pack::list(from).unwrap() {
        let copy = pack::path(to, number);
        fs::copy(pack::path(from, number), &copy).unwrap();
        let kept = match end {
            End::Killed => length,
            _ => durable.get(&number).copied().unwrap_or(0).min(length),
        };
        let file = OpenOptions::new().write(true).open(&copy).unwrap();
        file.set_len(kept).unwrap();
        if end == End::PowerCutLeavingZeros {
            file.set_len(length).unwrap();
        }
    }
}

/// A copy of everything on the disk at this moment, opened again.
fn after_crash(dir: &Path, copy: &Path, end: End, durable: &HashMap<u32, u64>) -> (Database, Result<ChunkStore>) {
    fs::create_dir_all(copy).unwrap();
    for file in ["udm.db", "udm.db-wal"] {
        fs::copy(dir.join(file), copy.join(file)).unwrap();
    }
    for folder in ["history", "moved"].into_iter().filter(|f| dir.join(f).is_dir()) {
        copy_folder(&dir.join(folder), &copy.join(folder), end, durable);
    }
    let db = Database::open(&copy.join("udm.db")).unwrap();
    db.save_lazily();
    let id = db.read(|c| meta(c, "store_id")).unwrap().unwrap();
    let (old, new) = (dir.to_str().unwrap(), copy.to_str().unwrap());
    db.write(|tx| {
        execute(tx, "UPDATE meta SET value = replace(value, ?1, ?2) WHERE key = 'store_folder'", [old, new])?;
        execute(tx, "UPDATE store_leftovers SET folder = replace(folder, ?1, ?2)", [old, new])
    })
    .unwrap();
    for folder in ["history", "moved"].into_iter().filter(|f| copy.join(f).is_dir()) {
        fs::write(copy.join(folder).join(LOCK_FILE), &id).unwrap();
    }
    let store = ChunkStore::open_with(&copy.join("history"), &db, SMALL_PACK);
    (db, store)
}

/// Every owned chunk by its id.
fn owned_chunks(db: &Database) -> Vec<BlobRef> {
    db.read(|c| {
        let mut ids = refs::IdSet::default();
        for owner in rows(c, "SELECT id FROM owners", [], |r| r.get::<_, i64>(0))? {
            owners::owned(c, owner, |entry| {
                ids.insert(entry.id);
            })?;
        }
        let all = rows(c, "SELECT id, hash, len FROM blobs", [], |r| {
            Ok((index::chunk_id(r, 0)?, BlobRef { hash: ContentHash(r.get(1)?), len: r.get(2)? }))
        })?;
        Ok(all.into_iter().filter(|(id, _)| ids.contains(*id)).map(|(_, blob)| blob).collect())
    })
    .unwrap()
}

fn check_complete(db: &Database, store: &ChunkStore, always: &[BlobRef], what: &str) {
    let owned = owned_chunks(db);
    for blob in always {
        assert!(owned.contains(blob), "{what}: a chunk is no longer owned");
    }
    for blob in &owned {
        store.read(blob).unwrap_or_else(|e| panic!("{what}: an owned chunk is lost: {e}"));
    }
}

#[test]
fn every_crash_leaves_everything_owned_intact() {
    let fixture = Fixture::with_packs(SMALL_PACK);
    let (dir, store) = (fixture.dir.path().to_owned(), &fixture.store);
    let chunk = |n: u64| random_bytes(n, 2_000 + n as usize);
    let always: Vec<BlobRef> = (0..10).map(|n| put(&**store, &chunk(n))).collect();
    store.set_owner_blobs(Owner::Cache, &always).unwrap();

    let snapshots = tempfile::tempdir().unwrap();
    let (places, probe) = (Arc::new(Mutex::new(HashMap::new())), store.probe.clone());
    let (seen, expected) = (places.clone(), always.clone());
    store.probe.watch(move |place| {
        let count = {
            let mut seen = seen.lock();
            let count = seen.entry(place).or_insert(0);
            *count += 1;
            *count
        };
        // Copying takes a while, and the first times say the most.
        if count > 3 {
            return Ok(());
        }
        let durable = probe.durable.lock().clone();
        for end in [End::Killed, End::PowerCut, End::PowerCutLeavingZeros] {
            let what = format!("{end:?} at {place} {count}");
            let (db, store) = after_crash(&dir, &snapshots.path().join(&what), end, &durable);
            let store = store.unwrap_or_else(|e| panic!("{what}: {e}"));
            check_complete(&db, &store, &expected, &what);
            // And everything works again: new data goes where nothing is, and
            // whatever the crash left over is found.
            let new = put(&store, what.as_bytes());
            store.add_owner_blobs(Owner::Cache, &[new]).unwrap();
            store.collect_garbage(false, &OpContext::detached()).unwrap();
            check_complete(&db, &store, &expected, &what);
            assert_eq!(store.read(&new).unwrap(), what.as_bytes());
            let known = db.read(|c| rows(c, "SELECT DISTINCT pack FROM blobs", [], |r| r.get::<_, u32>(0))).unwrap();
            let there: Vec<u32> = pack::list(&store.folder()).unwrap().iter().map(|p| p.0).collect();
            assert!(there.iter().all(|n| known.contains(n)), "{what}: unused packs are left");
        }
        Ok(())
    });

    let work = Owner::Transaction(TransactionId::new());
    let sink = store.sink(work);
    for n in 100..130 {
        put(&sink, &chunk(n));
    }
    sink.flush().unwrap();
    drop(sink);
    let some: Vec<BlobRef> = (100..130).step_by(3).map(|n| tests::blob(&chunk(n))).collect();
    store.set_owner_blobs(work, &some).unwrap();
    let report = fixture.collect();
    assert!(report.rewritten_packs > 0, "{report:?}");
    store.move_to(&fixture.dir.path().join("moved"), &OpContext::detached()).unwrap();
    put(&**store, &chunk(200));
    store.flush().unwrap();

    *store.probe.watcher.lock() = None;
    check_complete(&fixture.db, store, &always, "without a crash");
    let places = places.lock();
    for place in ["save pack", "written", "saved", "recorded", "delete pack", "pack copied", "all copied", "switched"] {
        assert!(places.contains_key(place), "nothing happened at {place}");
    }
}

fn disk_full() -> Error {
    Error::io("could not save", "pack")(io::Error::from(io::ErrorKind::StorageFull))
}

#[test]
fn a_failed_flush_is_reported_until_it_succeeds() {
    let fixture = Fixture::with_packs(SMALL_PACK);
    let store = &fixture.store;
    let owner = Owner::Transaction(TransactionId::new());
    let sink = store.sink(owner);
    let blobs: Vec<BlobRef> = (0..3).map(|n| put(&sink, &random_bytes(n, 3_000))).collect();
    store.probe.watch(|place| if place == "written" { Err(disk_full()) } else { Ok(()) });
    for _ in 0..2 {
        assert_eq!(sink.flush().unwrap_err().kind(), ErrorKind::InsufficientSpace);
        assert!(owned_chunks(&fixture.db).is_empty());
        assert!(blobs.iter().all(|b| store.contains(b)), "what was put is still there for the next attempt");
    }
    *store.probe.watcher.lock() = None;
    sink.flush().unwrap();
    assert_eq!(owned_chunks(&fixture.db).len(), 3);
}

#[test]
fn after_a_failed_save_to_disk_nothing_more_is_promised() {
    let fixture = Fixture::with_packs(SMALL_PACK);
    let store = &fixture.store;
    let kept = put(&**store, &random_bytes(1, 3_000));
    store.set_owner_blobs(Owner::Cache, &[kept]).unwrap();
    let lost = put(&**store, &random_bytes(2, 3_000));
    store.probe.watch(|place| if place == "save pack" { Err(disk_full()) } else { Ok(()) });
    assert!(store.flush().is_err());
    // The system reports such a failure once. The data may be gone all the same.
    *store.probe.watcher.lock() = None;
    assert_eq!(store.flush().unwrap_err().kind(), ErrorKind::Io);
    assert_eq!(store.put(&kept, &random_bytes(1, 3_000)).unwrap_err().kind(), ErrorKind::Io);
    assert_eq!(store.add_owner_blobs(Owner::Cache, &[lost]).unwrap_err().kind(), ErrorKind::Io);
    assert_eq!(store.read(&kept).unwrap(), random_bytes(1, 3_000), "reading still works");
}

#[test]
fn a_failed_move_or_cleanup_can_be_repeated() {
    let fixture = Fixture::with_packs(SMALL_PACK);
    let (store, ctx) = (&fixture.store, OpContext::detached());
    let blobs: Vec<BlobRef> = (0..30).map(|n| put(&**store, &random_bytes(n, 3_000))).collect();
    store.set_owner_blobs(Owner::Cache, &blobs).unwrap();
    let (old, new) = (store.folder(), fixture.dir.path().join("moved"));
    for place in ["pack copied", "all copied"] {
        store.probe.watch(move |at| if at == place { Err(disk_full()) } else { Ok(()) });
        assert!(store.move_to(&new, &ctx).is_err());
        assert_eq!(store.folder(), old);
        assert!(pack::list(&new).unwrap().is_empty(), "copies are removed after failing at {place}");
        assert!(blobs.iter().all(|b| store.read(b).is_ok()));
    }

    let few: Vec<BlobRef> = blobs.iter().copied().step_by(4).collect();
    store.set_owner_blobs(Owner::Cache, &few).unwrap();
    store.probe.watch(|place| if place == "delete pack" { Err(disk_full()) } else { Ok(()) });
    assert!(store.collect_garbage(false, &ctx).is_err());
    *store.probe.watcher.lock() = None;
    assert!(few.iter().all(|b| store.read(b).is_ok()));
    fixture.collect();
    assert!(few.iter().all(|b| store.read(b).is_ok()));
    let live: u64 = few.iter().map(|b| u64::from(b.len)).sum();
    assert!(store.total_bytes().unwrap() < live * 3 / 2, "both attempts' leftovers are gone");
    store.move_to(&new, &ctx).unwrap();
    assert!(few.iter().all(|b| store.read(b).is_ok()));
    assert!(pack::list(&old).unwrap().is_empty());
}

#[test]
fn a_cut_or_vanished_pack_costs_only_what_was_in_it() {
    let fixture = Fixture::with_packs(SMALL_PACK);
    let data: Vec<Vec<u8>> = (0..30).map(|n| random_bytes(n, 3_000)).collect();
    let blobs: Vec<BlobRef> = data.iter().map(|d| put(&*fixture.store, d)).collect();
    // The first and the last of the six in each pack are needed.
    let needed: Vec<BlobRef> = (0..30).filter(|n| matches!(n % 6, 0 | 5)).map(|n| blobs[n]).collect();
    fixture.store.set_owner_blobs(Owner::Cache, &needed).unwrap();
    let packs = fixture.pack_files();
    assert_eq!(packs.len(), 5);
    OpenOptions::new().write(true).open(&packs[0]).unwrap().set_len(13_000).unwrap();
    fs::remove_file(&packs[1]).unwrap();
    let mut bytes = fs::read(&packs[2]).unwrap();
    bytes[pack::HEADER as usize + 10] ^= 1;
    fs::write(&packs[2], bytes).unwrap();

    let fixture = fixture.reopen();
    let store = &fixture.store;
    let refused = store.set_owner_blobs(Owner::Cache, &needed);
    assert_eq!(refused.unwrap_err().kind(), ErrorKind::MissingData);
    // Cleaning up neither fails nor copies damaged data to a healthy place.
    let report = fixture.collect();
    assert_eq!((report.removed_chunks, report.rewritten_packs), (20, 4), "{report:?}");
    let intact: Vec<bool> = needed.iter().map(|b| store.read(b).is_ok()).collect();
    assert_eq!(intact, [true, false, false, false, false, true, true, true, true, true]);
    for (blob, bytes) in blobs.iter().zip(&data) {
        // What was lost is known to be lost, and can be stored again.
        assert_eq!(store.contains(blob), store.read(blob).is_ok());
        store.put(blob, bytes).unwrap();
    }
    store.set_owner_blobs(Owner::Cache, &blobs).unwrap();
    assert!(blobs.iter().zip(&data).all(|(blob, bytes)| store.read(blob).unwrap() == *bytes));
}

#[test]
fn a_store_that_is_gone_for_good_can_be_started_over() {
    let fixture = Fixture::with_packs(SMALL_PACK);
    let data = random_bytes(1, 3_000);
    let copied = fixture.copied_item();
    let old = put(&*fixture.store, &data);
    fixture.store.set_owner_blobs(Owner::Cache, &[old]).unwrap();
    let fresh = fixture.dir.path().join("fresh");
    let busy = ChunkStore::start_over(&fresh, &fixture.db).map(drop);
    assert_eq!(busy.unwrap_err().kind(), ErrorKind::Busy);
    let Fixture { dir: _dir, db, store } = fixture;
    let folder = store.folder();
    drop(store);
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(ChunkStore::open(&folder, &db).map(drop).unwrap_err().kind(), ErrorKind::NotFound);

    let store = ChunkStore::start_over(&fresh, &db).unwrap();
    assert_eq!(store.folder(), fresh);
    assert!(!store.contains(&old) && store.usage().unwrap() == StoreUsage::default());
    let copy = SafetyCopy { keep: true, ..SafetyCopy::default() };
    assert_eq!(db.safety_copy(copied).unwrap(), copy, "it is wanted, and to be made again");
    store.put(&old, &data).unwrap();
    store.set_owner_blobs(Owner::Cache, &[old]).unwrap();
    drop(store);
    assert_eq!(ChunkStore::open(&folder, &db).unwrap().read(&old).unwrap(), data);
}

#[test]
fn everything_at_once_loses_nothing() {
    everything_at_once(12);
}

#[test]
#[ignore = "the same for longer: up to a minute on a slow disk"]
fn everything_at_once_loses_nothing_for_long() {
    everything_at_once(150);
}

/// Puts, reads, changes of owners, collections and moves, all at the same time.
fn everything_at_once(count: usize) {
    let fixture = Fixture::with_packs(SMALL_PACK);
    fixture.db.save_lazily();
    let store = &fixture.store;
    let data: Vec<(BlobRef, Vec<u8>)> = (0..60u64)
        .map(|n| random_bytes(n, 1_000 + 40 * n as usize))
        .map(|bytes| (tests::blob(&bytes), bytes))
        .collect();
    let folders: [PathBuf; 2] = [store.folder(), fixture.dir.path().join("moved")];
    let (stop, rounds) = (AtomicBool::new(false), AtomicU64::new(0));
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..6usize)
            .map(|worker| {
                let (data, rounds) = (&data, &rounds);
                scope.spawn(move || {
                    let owner = Owner::Transaction(TransactionId::new());
                    for round in 0..count {
                        // Chunks overlap between workers, which race to store,
                        // own and give up the same ones.
                        let mine: Vec<_> = (0..12).map(|i| &data[(worker * 5 + round * 7 + i * 3) % 60]).collect();
                        let sink = store.sink(owner);
                        for (blob, bytes) in &mine {
                            if round % 3 != 0 || !sink.contains(blob) {
                                sink.put(blob, bytes).unwrap();
                            }
                            assert_eq!(&sink.read(blob).unwrap(), bytes, "right after putting it");
                        }
                        sink.flush().unwrap();
                        drop(sink);
                        for (blob, bytes) in &mine {
                            assert_eq!(&store.read(blob).unwrap(), bytes, "while it is owned");
                        }
                        store.release_owner(owner).unwrap();
                        rounds.fetch_add(1, Ordering::Relaxed);
                    }
                })
            })
            .collect();
        let upkeep = scope.spawn(|| {
            let (mut done, ctx) = (0usize, OpContext::detached());
            while !stop.load(Ordering::Relaxed) || done < 4 {
                store.collect_garbage(done.is_multiple_of(5), &ctx).unwrap();
                if done.is_multiple_of(3) {
                    store.move_to(&folders[(done / 3 + 1) % 2], &ctx).unwrap();
                }
                done += 1;
            }
        });
        let results: Vec<_> = workers.into_iter().map(|w| w.join()).collect();
        stop.store(true, Ordering::Relaxed);
        upkeep.join().unwrap();
        results.into_iter().for_each(|r| r.unwrap());
    });
    assert_eq!(rounds.into_inner(), 6 * count as u64);
    fixture.collect();
    assert_eq!(store.total_bytes().unwrap(), 0, "nothing is owned any more");
}

#[test]
fn what_a_collection_moves_is_not_taken_for_lost() {
    let fixture = Fixture::with_packs(SMALL_PACK);
    let store = &fixture.store;
    let kept = put(&**store, &random_bytes(1, 3_000));
    store.set_owner_blobs(Owner::Cache, &[kept]).unwrap();

    // What copying a chunk does, between the two looks of `missing`.
    let (db, folder) = (fixture.db.clone(), store.folder());
    let mut moved = false;
    store.probe.watch(move |place| {
        if place == "packs listed" && !std::mem::replace(&mut moved, true) {
            let (pack, length) = *pack::list(&folder).unwrap().last().unwrap();
            let file = OpenOptions::new().write(true).open(pack::path(&folder, pack)).unwrap();
            file.set_len(length + 4_000).unwrap();
            db.write(|tx| execute(tx, "UPDATE blobs SET start = ?1", [length as i64])).unwrap();
        }
        Ok(())
    });
    assert_eq!(store.missing(vec![kept]).unwrap(), []);
}
