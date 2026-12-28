//! Benchmarks. Run them one at a time in release mode:
//!
//! `cargo test -p udm-manifest --release --test throughput -- --ignored --nocapture --test-threads=1`
//!
//! `UDM_BENCH_ROOT` chooses the drive; the default is the temporary folder.
//! Every line gives the best and the median of several runs. "Cold" runs have
//! had the files removed from the system's file cache first.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::hint::black_box;
use std::io::Write;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use tempfile::TempDir;
use udm_core::testkit::random_bytes;
use udm_core::{
    BlobRef, BlobSource, ChunkRef, ChunkingParams, ContentHash, FileAttributes, FileEntry, Manifest, OpContext,
    RelPath, TrackedScope, chunk_reader,
};
use udm_manifest::{
    FolderBlobs, ScanOptions, SqliteScanCache, check, diff, file_list, looks_unchanged, scan, similarity,
};

fn base() -> PathBuf {
    std::env::var_os("UDM_BENCH_ROOT").map_or_else(std::env::temp_dir, Into::into)
}

/// Writes files with content that differs from file to file.
fn tree(count: usize, size: usize) -> (TempDir, Vec<PathBuf>) {
    let dir = tempfile::tempdir_in(base()).unwrap();
    let block = random_bytes(1, size.min(16 * 1024 * 1024));
    let mut paths = Vec::new();
    for i in 0..count {
        let folder = dir.path().join(format!("Content/Folder{:03}", i / 200));
        if i % 200 == 0 {
            fs::create_dir_all(&folder).unwrap();
        }
        let path = folder.join(format!("file{i}.uasset"));
        let mut file = File::create(&path).unwrap();
        let mut left = size;
        while left > 0 {
            let part = left.min(block.len());
            file.write_all(&((i << 32) + left).to_le_bytes()).unwrap();
            file.write_all(&block[8..part]).unwrap();
            left -= part;
        }
        // Otherwise the system is still busy writing while the first runs are timed.
        if size >= 1 << 20 {
            file.sync_all().unwrap();
        }
        paths.push(path);
    }
    (dir, paths)
}

/// Opening a file for direct access drops what the system has cached of it.
fn make_cold(paths: &[PathBuf]) {
    const NO_BUFFERING: u32 = 0x2000_0000;
    for path in paths {
        File::open(path).unwrap().metadata().unwrap();
        OpenOptions::new().read(true).write(true).open(path).unwrap().sync_all().unwrap();
        OpenOptions::new().read(true).custom_flags(NO_BUFFERING).open(path).unwrap();
    }
}

fn measure(what: &str, bytes: usize, files: usize, runs: usize, mut before: impl FnMut(), mut run: impl FnMut()) {
    let mut times: Vec<f64> = (0..runs)
        .map(|_| {
            before();
            let start = Instant::now();
            run();
            start.elapsed().as_secs_f64()
        })
        .collect();
    times.sort_by(f64::total_cmp);
    let (best, median) = (times[0], times[runs / 2]);
    let speed = |time: f64| bytes as f64 / time / 1e9;
    println!(
        "{what:48} best {best:7.3} s {:6.2} GB/s {:7.1} us/file | median {median:7.3} s {:6.2} GB/s",
        speed(best),
        best * 1e6 / files as f64,
        speed(median)
    );
}

/// `run` is called with the numbers below `count`, spread over all cores.
fn on_all_cores(count: usize, run: impl Fn(usize) + Sync) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().unwrap().get() {
            scope.spawn(|| {
                while let index = next.fetch_add(1, Ordering::Relaxed)
                    && index < count
                {
                    run(index);
                }
            });
        }
    });
}

/// What the parts of a scan could reach on their own.
#[test]
#[ignore = "a benchmark"]
fn limits() {
    const PART: usize = 1 << 20;
    const PARTS: usize = 256;
    let data = random_bytes(1, PART * PARTS);
    let part = |index: usize| &data[index * PART..][..PART];
    let hash = |index| _ = black_box(ContentHash::of(part(index)));
    let params = ChunkingParams::DEFAULT;
    let (strict, loose) = fastcdc::v2020::select_masks(params.avg as usize, fastcdc::v2020::Normalization::Level1);
    let split = |index| {
        let mut rest = part(index);
        while !rest.is_empty() {
            let (min, avg, max) = (params.min as usize, params.avg as usize, params.max as usize);
            rest = &rest[fastcdc::v2020::cut(rest, min, avg, max, strict, loose, strict << 1, loose << 1).1..];
        }
    };
    let shared = |index| chunk_reader(part(index), params, |e| panic!("{e}"), |c, _| Ok(_ = black_box(c))).unwrap();
    let total = PART * PARTS;
    measure("BLAKE3, one thread", total, 1, 5, || {}, || (0..PARTS).for_each(hash));
    measure("BLAKE3, all cores", total, 1, 9, || {}, || on_all_cores(PARTS, hash));
    measure("FastCDC, one thread", total, 1, 5, || {}, || (0..PARTS).for_each(split));
    measure("FastCDC, all cores", total, 1, 9, || {}, || on_all_cores(PARTS, split));
    measure("udm_core::chunk_reader, one thread", total, 1, 5, || {}, || (0..PARTS).for_each(shared));
    measure(
        "zstd level 3, one thread, random data",
        total,
        1,
        3,
        || {},
        || {
            (0..PARTS).for_each(|index| _ = black_box(zstd::encode_all(part(index), 3).unwrap()));
        },
    );

    const SIZE: usize = 2 << 30;
    let (_dir, paths) = tree(1, SIZE);
    let read = |threads: usize| {
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    let file = OpenOptions::new().read(true).custom_flags(0x0800_0000).open(&paths[0]).unwrap();
                    let mut buffer = vec![0; PART];
                    while let at = next.fetch_add(PART, Ordering::Relaxed)
                        && at < SIZE
                    {
                        file.seek_read(&mut buffer, at as u64).unwrap();
                    }
                });
            }
        });
    };
    measure("reading 2 GB, cached, one thread", SIZE, 1, 5, || {}, || read(1));
    measure("reading 2 GB, cached, 20 threads", SIZE, 1, 5, || {}, || read(20));
    measure("reading 2 GB, cold, one thread", SIZE, 1, 3, || make_cold(&paths), || read(1));
    measure("reading 2 GB, cold, 20 threads", SIZE, 1, 3, || make_cold(&paths), || read(20));
}

fn bench_tree(name: &str, count: usize, size: usize) {
    let (dir, paths) = tree(count, size);
    let root: &Path = dir.path();
    let total = count * size;
    let scope = TrackedScope::everything().compile().unwrap();
    let home = tempfile::tempdir_in(base()).unwrap();
    let ctx = OpContext::detached();
    let options = ScanOptions { scope: &scope, chunking: ChunkingParams::DEFAULT, cache: None };
    let measure = |what: &str, runs, before: &dyn Fn(), run: &mut dyn FnMut()| {
        measure(&format!("{name}: {what}"), total, count, runs, before, run);
    };
    let nothing = || {};
    let mut manifest = scan(root, &options, &ctx).unwrap().manifest;
    measure("scan", 7, &nothing, &mut || manifest = scan(root, &options, &ctx).unwrap().manifest);
    if size >= 1 << 20 {
        let cold = || make_cold(&paths);
        measure("scan, cold", 3, &cold, &mut || _ = scan(root, &options, &ctx).unwrap());
        measure("check, cold", 3, &cold, &mut || _ = check(root, &manifest, &scope, &ctx).unwrap());
        scan(root, &options, &ctx).unwrap();
    }
    measure("check", 7, &nothing, &mut || assert!(check(root, &manifest, &scope, &ctx).unwrap().is_intact()));

    let chunks: Vec<BlobRef> =
        manifest.files.iter().flat_map(|f| &f.chunks).map(|c| BlobRef { hash: c.hash, len: c.len }).collect();
    let blobs = FolderBlobs::new(root, Arc::new(manifest.clone())).unwrap();
    let serve = |index: usize| _ = black_box(blobs.read(&chunks[index]).unwrap());
    if size >= 1 << 20 {
        measure("serving every chunk, one thread", 3, &nothing, &mut || (0..chunks.len()).for_each(serve));
    }
    measure("serving every chunk, all cores", 5, &nothing, &mut || on_all_cores(chunks.len(), serve));
    drop(blobs);

    std::thread::sleep(std::time::Duration::from_millis(2100));
    let db = home.path().join("c.db");
    let clear = || _ = fs::remove_file(&db);
    measure("scan filling the cache", 5, &clear, &mut || {
        let cache = SqliteScanCache::open(&db).unwrap();
        assert_eq!(
            scan(root, &ScanOptions { cache: Some(&cache), ..options }, &ctx).unwrap().stats.read_files,
            count as u64
        );
    });
    let cache = SqliteScanCache::open(&db).unwrap();
    let options = ScanOptions { cache: Some(&cache), ..options };
    measure("rescan from cache", 7, &nothing, &mut || {
        let again = scan(root, &options, &ctx).unwrap();
        assert_eq!(again.stats.read_files, 0);
        assert!(diff(&manifest, &again.manifest).is_empty());
    });
    measure("looks_unchanged", 7, &nothing, &mut || assert!(looks_unchanged(root, &manifest, &cache).unwrap()));
}

/// Work on manifests alone: 200,000 files with a million chunks.
#[test]
#[ignore = "a benchmark"]
fn manifests() {
    const FILES: u64 = 200_000;
    let version = |number: u64| {
        let entry = |i: u64| {
            // One file in ten differs from version to version, one in ten moves.
            let seed = if i.is_multiple_of(10) { i + (number << 32) } else { i };
            let folder = if i % 10 == 1 { number * 1000 } else { 0 } + i / 200;
            let chunk = |c: u64| ChunkRef { hash: ContentHash::of(&(seed * 5 + c).to_le_bytes()), len: 65_536 };
            FileEntry {
                path: RelPath::parse(&format!("Game/Content/Folder{folder}/asset{i}.uasset")).unwrap(),
                size: 5 * 65_536,
                hash: ContentHash::of(&seed.to_le_bytes()),
                attributes: FileAttributes::default(),
                chunks: (0..5).map(chunk).collect(),
            }
        };
        Manifest::new(ChunkingParams::DEFAULT, (0..FILES).map(entry).collect(), vec![]).unwrap()
    };
    let (old, new) = (version(1), Arc::new(version(2)));
    let home = tempfile::tempdir_in(base()).unwrap();
    let list = home.path().join("list.udmlist");
    let encoded = udm_core::codec::encode_manifest(&new).unwrap().len();
    let files = FILES as usize;
    measure(
        "Manifest::new",
        0,
        files,
        5,
        || {},
        || {
            _ = Manifest::new(new.chunking, new.files.clone(), vec![]).unwrap();
        },
    );
    measure("diff", 0, files, 5, || {}, || assert_eq!(diff(&old, &new).moved.len(), files / 10));
    measure("similarity", 0, files, 5, || {}, || assert!(similarity(&old, &new) > 0.7));
    measure("FolderBlobs::new", 0, files, 5, || {}, || _ = FolderBlobs::new(home.path(), new.clone()).unwrap());
    measure(
        "file_list::write",
        encoded,
        files,
        5,
        || {},
        || {
            file_list::write(&list, &new, &[], &BTreeMap::new()).unwrap();
        },
    );
    println!("{encoded} bytes encoded, {} stored", fs::metadata(&list).unwrap().len());
    measure("file_list::read", encoded, files, 5, || {}, || assert_eq!(file_list::read(&list).unwrap().manifest, *new));
}

#[test]
#[ignore = "writes and scans several GB"]
fn scan_throughput() {
    bench_tree("2 GB in 1 file", 1, 2 << 30);
    bench_tree("2 GB in 32 files", 32, 64 << 20);
    bench_tree("2 GB in 512 files", 512, 4 << 20);
    bench_tree("256 MB in 16384 files", 16384, 16 << 10);
}
