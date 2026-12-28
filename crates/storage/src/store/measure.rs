//! Reproducible measurements, not checks. Run one with
//! `cargo test -p udm-storage --release -- --ignored --nocapture <name>`.
//!
//! `UDM_BENCH_DIR` chooses the drive (default: the temporary folder) and
//! `UDM_BENCH_GIB` the amount of data (default: 2).

use std::fs::OpenOptions;
use std::os::windows::fs::FileExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use udm_core::manifest::{ChunkRef, FileEntry};
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{BlobRef, BlobSink, BlobSource, BuildId, CollectionId, ContentHash, Manifest, OpContext};

use super::*;
use crate::retention::RetentionPolicy;
use crate::{Collection, Database};

const CHUNK: usize = 64 * 1024;

struct Bench {
    store: ChunkStore,
    db: Database,
    collection: CollectionId,
    /// Last, because Windows deletes no files that are open.
    dir: tempfile::TempDir,
}

fn folder() -> tempfile::TempDir {
    match std::env::var_os("UDM_BENCH_DIR") {
        Some(dir) => tempfile::tempdir_in(dir).unwrap(),
        None => tempfile::tempdir().unwrap(),
    }
}

impl Bench {
    fn new() -> Self {
        let dir = folder();
        let db = Database::open(&dir.path().join("udm.db")).unwrap();
        let store = ChunkStore::open(&dir.path().join("history"), &db).unwrap();
        let id = CollectionId::new();
        let retention = RetentionPolicy::LatestOnly;
        db.save_collection(&Collection { id, name: "x".into(), retention, following: None, created: 0 }).unwrap();
        Self { dir, db, store, collection: id }
    }

    fn version(&self, n: u8) -> Owner {
        Owner::Version { collection: self.collection, build: BuildId([n; 32]) }
    }
}

fn gib() -> usize {
    std::env::var("UDM_BENCH_GIB").ok().and_then(|v| v.parse().ok()).unwrap_or(2)
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(8, |n| n.get())
}

/// Runs `work` for every index below `count`, handed out in order.
fn parallel(threads: usize, count: usize, work: impl Fn(usize, &mut Vec<u8>) + Sync) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut buffer = Vec::new();
                loop {
                    match next.fetch_add(1, Ordering::Relaxed) {
                        index if index < count => work(index, &mut buffer),
                        _ => break,
                    }
                }
            });
        }
    });
}

fn report(what: &str, bytes: usize, took: Duration) {
    println!("{what:<44} {:>8.0} MiB/s   {took:?}", bytes as f64 / f64::from(1 << 20) / took.as_secs_f64());
}

fn timed<T>(what: &str, work: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let value = work();
    println!("{what:<44} {:?}", start.elapsed());
    value
}

/// Half noise, half repeated text, roughly like game data; a counter makes
/// every chunk different.
fn template() -> Vec<u8> {
    random_bytes(1, CHUNK / 2).into_iter().chain(vec![b'x'; CHUNK / 2]).collect()
}

fn fill(template: &[u8], index: usize, buffer: &mut Vec<u8>) {
    buffer.clear();
    buffer.extend_from_slice(template);
    buffer[..8].copy_from_slice(&(index as u64).to_le_bytes());
}

fn reference(bytes: &[u8]) -> BlobRef {
    BlobRef { hash: ContentHash::of(bytes), len: bytes.len() as u32 }
}

/// What the machine can do, to hold the other numbers against.
#[test]
#[ignore = "a measurement"]
fn limits() {
    let count = gib() * (1 << 30) / CHUNK;
    let template = template();
    for threads in [1, threads()] {
        let count = if threads == 1 { count / 8 } else { count };
        let run = |what: &str, work: &(dyn Fn(&mut Vec<u8>) + Sync)| {
            let start = Instant::now();
            parallel(threads, count, |i, buffer| {
                fill(&template, i, buffer);
                work(buffer);
            });
            report(&format!("{what}, {threads} threads"), count * CHUNK, start.elapsed());
        };
        run("fill only", &|b| {
            std::hint::black_box(b);
        });
        run("hash", &|b| {
            std::hint::black_box(ContentHash::of(b));
        });
        run("hash + compress", &|b| {
            std::hint::black_box(ContentHash::of(b));
            codec::encode(b, |_, d| Ok(std::hint::black_box(d.len()))).unwrap();
        });
        let packed = codec::encode(&template, |c, d| Ok((c, d.to_vec()))).unwrap();
        let start = Instant::now();
        parallel(threads, count, |_, _| {
            let fill = |into: &mut [u8]| {
                into.copy_from_slice(&packed.1);
                Ok::<_, ()>(())
            };
            let bytes = codec::decode_with(packed.0, packed.1.len(), CHUNK, fill).unwrap().unwrap();
            std::hint::black_box(ContentHash::of(&bytes));
        });
        report(&format!("decompress + hash, {threads} threads"), count * CHUNK, start.elapsed());
    }
    let dir = folder();
    for block in [32 << 10, 1 << 20, 8 << 20] {
        disk(dir.path(), block);
    }
}

/// One file as large as what [`throughput`] stores, written and read by one
/// thread.
fn disk(folder: &Path, block: usize) {
    let total = gib() << 29;
    let mut data = random_bytes(3, block);
    let path = folder.join("raw");
    let file = OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
    let start = Instant::now();
    for at in (0..total).step_by(block) {
        file.seek_write(&data, at as u64).unwrap();
    }
    report(&format!("disk: write, {} KiB blocks", block >> 10), total, start.elapsed());
    file.sync_data().unwrap();
    report(&format!("disk: write + fsync, {} KiB blocks", block >> 10), total, start.elapsed());
    let start = Instant::now();
    for at in (0..total).step_by(block) {
        file.seek_read(&mut data, at as u64).unwrap();
    }
    report(&format!("disk: cached read, {} KiB blocks", block >> 10), total, start.elapsed());
    drop(file);
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "a measurement"]
fn throughput() {
    let count = gib() * (1 << 30) / CHUNK;
    let bytes = count * CHUNK;
    let threads = threads();
    let template = template();
    let bench = Bench::new();
    let store = &bench.store;
    // Right next to the rest, because the disk may be busy with other things.
    disk(bench.dir.path(), 1 << 20);
    let refs: Vec<Mutex<BlobRef>> =
        (0..count).map(|_| Mutex::new(BlobRef { hash: ContentHash([0; 32]), len: 0 })).collect();
    let start = Instant::now();
    parallel(threads, count, |index, buffer| {
        fill(&template, index, buffer);
        let blob = reference(buffer);
        store.put(&blob, buffer).unwrap();
        *refs[index].lock() = blob;
    });
    report("put", bytes, start.elapsed());
    store.flush().unwrap();
    report("put + flush", bytes, start.elapsed());
    disk(bench.dir.path(), 1 << 20);
    let refs: Vec<BlobRef> = refs.into_iter().map(Mutex::into_inner).collect();

    let start = Instant::now();
    parallel(threads, count, |index, buffer| {
        fill(&template, index, buffer);
        store.put(&refs[index], buffer).unwrap();
    });
    report("put of stored chunks", bytes, start.elapsed());
    let version = bench.version(1);
    timed(&format!("own {count} chunks"), || store.set_owner_blobs(version, &refs).unwrap());
    let start = Instant::now();
    parallel(threads, count, |index, _| drop(store.read(&refs[index]).unwrap()));
    report("read", bytes, start.elapsed());
    let start = Instant::now();
    parallel(1, count / 4, |index, _| drop(store.read(&refs[index]).unwrap()));
    report("read, 1 thread", bytes / 4, start.elapsed());

    disk(bench.dir.path(), 1 << 20);
    // Every second chunk goes, so that every pack has to be rewritten.
    let half: Vec<BlobRef> = refs.iter().copied().step_by(2).collect();
    store.set_owner_blobs(Owner::Cache, &half).unwrap();
    store.release_owner(version).unwrap();
    let start = Instant::now();
    let done = store.collect_garbage(false, &OpContext::detached()).unwrap();
    report(&format!("rewrite packs, {} MiB freed", done.freed_bytes >> 20), bytes / 2, start.elapsed());
}

/// Only the index, at the size of a large history: chunks so small that their
/// content hardly matters.
#[test]
#[ignore = "a measurement"]
fn a_million_chunks() {
    let count = 1_000_000usize;
    let bench = Bench::new();
    let store = &bench.store;
    let refs: Vec<BlobRef> = (0..count as u64).map(|i| reference(&i.to_le_bytes())).collect();
    timed("put + flush, all threads", || {
        parallel(threads(), count, |i, _| store.put(&refs[i], &(i as u64).to_le_bytes()).unwrap());
        store.flush().unwrap();
    });
    timed("put again, 1 thread", || {
        parallel(1, count, |i, _| store.put(&refs[i], &(i as u64).to_le_bytes()).unwrap());
    });
    let chunks = refs.iter().map(|r| ChunkRef { hash: r.hash, len: r.len }).collect();
    let file = FileEntry { chunks, ..Tree::new().file("x", "x").manifest(TEST_CHUNKING).files.remove(0) };
    let list = Manifest { files: vec![file], ..Manifest::empty(TEST_CHUNKING) };
    let missing = timed("is a version available?", || store.missing_blobs(&list, &HashSet::new()).unwrap());
    assert!(missing.is_empty());
    let version = bench.version(1);
    timed("own all", || store.set_owner_blobs(version, &refs).unwrap());
    timed("own all by another", || store.set_owner_blobs(Owner::Cache, &refs).unwrap());
    timed("usage", || store.usage().unwrap());
    timed("collect, dry run", || store.collect_garbage(true, &OpContext::detached()).unwrap());
    println!("database: {} MiB", bench.db.size_on_disk() >> 20);
    let path = bench.db.path().to_owned();
    timed("open the database once more", || Database::open(&path).unwrap());
    timed("release both", || {
        store.release_owner(version).unwrap();
        store.release_owner(Owner::Cache).unwrap();
    });
    timed("collect all", || {
        let done = store.collect_garbage(false, &OpContext::detached()).unwrap();
        assert_eq!(done.removed_chunks, count as u64);
    });
}

/// Six thousand statements about the order of versions, in no useful order.
#[test]
#[ignore = "a measurement"]
fn a_long_history() {
    use udm_core::version::{BuildRelation, RelationBasis, RelationKind};
    let bench = Bench::new();
    let build = |n: usize| BuildId(ContentHash::of(&n.to_le_bytes()).0);
    let relations: Vec<BuildRelation> = (0..6_000usize)
        .map(|i| i * 3_571 % 6_000)
        .map(|n| BuildRelation {
            subject: build(n + 1),
            kind: RelationKind::NewerThan,
            object: build(n),
            basis: RelationBasis::ReleaseHistory,
            contributor: None,
            recorded_unix: (n * 7_919 % 6_000) as i64,
        })
        .collect();
    let rejected = timed("store 6000 relations", || bench.db.relate_all(bench.collection, relations).unwrap());
    assert!(rejected.is_empty());
    let (graph, _) = timed("load them", || bench.db.version_graph(bench.collection).unwrap());
    timed("compare the first with the last", || graph.relationship(build(6_000), build(0)));
}
