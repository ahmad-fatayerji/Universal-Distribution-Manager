//! Times whole updates of synthetic folders, phase by phase, next to what the
//! machine can do at best.
//!
//! ```sh
//! cargo run --release -p udm-transactions --example bench -- <folder> <scenario> [rounds] [history]
//! ```
//!
//! `folder` must be on the drive to measure; everything is created in a
//! temporary folder inside it and deleted afterwards. Scenarios are `limits`,
//! `tiny`, `small`, `medium`, `large`, `several`, `moves`, `replaced` and `wide`.

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use udm_core::testkit::random_bytes;
use udm_core::{
    CancelToken, ChunkingParams, ContentHash, FileAttributes, FileEntry, Hasher, Manifest, MemoryBlobs, OpContext,
    Phase, Progress, RelPath, TransactionId, chunk_reader,
};
use udm_transactions::{Apply, ConflictPolicy, apply};

const MIB: usize = 1 << 20;

/// `count` files of `size` bytes in folders of 100. The new version differs in
/// `edits` places of 1 KiB per file, or in what else `change` says.
struct Scenario {
    count: usize,
    size: usize,
    edits: usize,
    change: Change,
    /// Further files that both versions list and the update never looks at.
    bystanders: usize,
}

#[derive(PartialEq)]
enum Change {
    Edits,
    /// The folders have other names.
    Paths,
    /// The files have nothing in common.
    Everything,
}

fn scenario(name: &str) -> Option<Scenario> {
    Some(match name {
        "tiny" => Scenario { count: 8000, size: 400, edits: 1, change: Change::Edits, bystanders: 0 },
        "small" => Scenario { count: 8000, size: 32 << 10, edits: 1, change: Change::Edits, bystanders: 0 },
        "medium" => Scenario { count: 400, size: 4 * MIB, edits: 8, change: Change::Edits, bystanders: 0 },
        "large" => Scenario { count: 1, size: 2048 * MIB, edits: 64, change: Change::Edits, bystanders: 0 },
        "moves" => Scenario { count: 8000, size: 32 << 10, edits: 0, change: Change::Paths, bystanders: 0 },
        "several" => Scenario { count: 8, size: 256 * MIB, edits: 16, change: Change::Edits, bystanders: 0 },
        "wide" => Scenario { count: 10, size: 32 << 10, edits: 1, change: Change::Edits, bystanders: 1_000_000 },
        "replaced" => Scenario { count: 1, size: 512 * MIB, edits: 0, change: Change::Everything, bystanders: 0 },
        _ => return None,
    })
}

fn entry(path: &str, bytes: &[u8], mut each: impl FnMut(&[u8])) -> FileEntry {
    let mut chunks = Vec::new();
    let visit = |chunk, data: &[u8]| {
        chunks.push(chunk);
        each(data);
        Ok(())
    };
    chunk_reader(bytes, ChunkingParams::DEFAULT, |e| panic!("{e}"), visit).unwrap();
    FileEntry {
        path: RelPath::parse(path).unwrap(),
        size: bytes.len() as u64,
        hash: ContentHash::of(bytes),
        attributes: FileAttributes::default(),
        chunks,
    }
}

struct Prepared {
    base: Manifest,
    target: Manifest,
    blobs: MemoryBlobs,
}

fn prepare(root: &Path, scenario: &Scenario) -> Prepared {
    let (mut old, mut new) = (Vec::new(), Vec::new());
    let blobs = MemoryBlobs::new();
    for file in 0..scenario.count {
        let path = format!("data/{:03}/{file}.bin", file / 100);
        let mut bytes = random_bytes(file as u64, scenario.size);
        fs::create_dir_all(root.join(&path).parent().unwrap()).unwrap();
        fs::write(root.join(&path), &bytes).unwrap();
        old.push(entry(&path, &bytes, |_| {}));
        let known: std::collections::HashSet<ContentHash> = old[file].chunks.iter().map(|c| c.hash).collect();
        for edit in 0..scenario.edits {
            let at = scenario.size / scenario.edits * edit;
            let edited = &mut bytes[at..scenario.size.min(at + 1024)];
            edited.copy_from_slice(&random_bytes((file * 1000 + edit) as u64 + 1_000_000, edited.len()));
        }
        if scenario.change == Change::Everything {
            bytes = random_bytes(file as u64 + 1_000_000, scenario.size);
        }
        let path = if scenario.change == Change::Paths { path.replace("data/", "moved/") } else { path };
        new.push(entry(&path, &bytes, |data| {
            if !known.contains(&ContentHash::of(data)) {
                blobs.insert(data);
            }
        }));
    }
    for number in 0..scenario.bystanders {
        let bytes = random_bytes(number as u64 + 2_000_000, 64);
        let path = format!("other/Folder {:05}/file number {number}.dat", number / 100);
        let file = entry(&path, &bytes, |_| {});
        old.push(file.clone());
        new.push(file);
    }
    let manifest = |files| Manifest::new(ChunkingParams::DEFAULT, files, Vec::new()).unwrap();
    Prepared { base: manifest(old), target: manifest(new), blobs }
}

fn run(folder: &Path, name: &str, scenario: &Scenario, history: bool) {
    let dir = tempfile::tempdir_in(folder).unwrap();
    let Prepared { base, target, blobs } = prepare(dir.path(), scenario);
    let plan = udm_delta::plan(&base, &target).unwrap();
    let phases: Arc<Mutex<Vec<(Phase, Instant)>>> = Arc::default();
    let seen = phases.clone();
    let sink = move |progress: Progress| {
        let mut seen = seen.lock().unwrap();
        if seen.last().is_none_or(|(phase, _)| *phase != progress.phase) {
            seen.push((progress.phase, Instant::now()));
        }
    };
    let ctx = OpContext::new(Arc::new(sink), CancelToken::new());
    let kept = MemoryBlobs::new();
    let start = Instant::now();
    let report = apply(
        Apply {
            id: TransactionId::new(),
            root: dir.path(),
            installed: Some(&base),
            base: &base,
            target: &target,
            plan: &plan,
            blobs: &blobs,
            history: history.then_some(&kept as _),
            conflicts: ConflictPolicy::Stop,
        },
        &ctx,
    )
    .unwrap();
    let total = start.elapsed();
    let mut line = format!("{name:8} {:6.2} s total", total.as_secs_f64());
    let marks = phases.lock().unwrap();
    let ends = marks.iter().skip(1).map(|(_, at)| *at).chain([start + total]);
    line += &format!(" | before {:.2}", marks[0].1.duration_since(start).as_secs_f64());
    for ((phase, from), to) in marks.iter().zip(ends) {
        line += &format!(" | {phase:?} {:.2}", to.duration_since(*from).as_secs_f64());
    }
    let mib = (report.bytes_written as f64 / MIB as f64) / total.as_secs_f64();
    println!(
        "{line} | {mib:.0} MiB/s, {} files, {} moved, kept {}",
        report.files_written,
        report.files_moved,
        kept.len()
    );
}

fn timed(what: &str, bytes: usize, work: impl FnOnce()) {
    let start = Instant::now();
    work();
    let spent = start.elapsed().max(Duration::from_nanos(1));
    println!("{what:44} {:8.3} s {:8.0} MiB/s", spent.as_secs_f64(), (bytes / MIB) as f64 / spent.as_secs_f64());
}

fn on_threads(count: usize, work: impl Fn(usize) + Sync) {
    std::thread::scope(|scope| {
        for thread in 0..count {
            let work = &work;
            scope.spawn(move || work(thread));
        }
    });
}

/// What the same amount of data costs without any engine.
fn limits(folder: &Path) {
    let dir = tempfile::tempdir_in(folder).unwrap();
    let block = random_bytes(1, 64 * MIB);
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    timed("BLAKE3, one thread, 2 GiB in 1 MiB blocks", 2048 * MIB, || {
        let mut hasher = Hasher::new();
        (0..32).for_each(|_| block.chunks(MIB).for_each(|part| _ = hasher.update(part)));
        assert_ne!(hasher.finish(), ContentHash::of(b""));
    });
    timed("BLAKE3, all threads, 1 GiB each", cores * 1024 * MIB, || {
        on_threads(cores, |_| {
            let mut hasher = Hasher::new();
            (0..16).for_each(|_| block.chunks(MIB).for_each(|part| _ = hasher.update(part)));
            assert_ne!(hasher.finish(), ContentHash::of(b""));
        });
    });
    let large = dir.path().join("large");
    timed("write one 2 GiB file and flush it", 2048 * MIB, || {
        use std::io::Write;
        let mut file = fs::File::create(&large).unwrap();
        (0..32).for_each(|_| block.chunks(MIB).for_each(|part| file.write_all(part).unwrap()));
        file.sync_all().unwrap();
    });
    timed("read it back from the cache", 2048 * MIB, || {
        use std::io::Read;
        let mut buffer = vec![0u8; MIB];
        let mut file = fs::File::open(&large).unwrap();
        while file.read(&mut buffer).unwrap() > 0 {}
    });
    // One folder per hundred files, and each folder left to one thread.
    let data = &block[..32 << 10];
    for threads in [1, 8, cores] {
        let folder = |stage: &str, group: usize| dir.path().join(format!("{threads}-{stage}")).join(group.to_string());
        let files = |stage: &'static str| {
            move |group: usize| (0..100).map(move |file: usize| folder(stage, group).join(file.to_string()))
        };
        let (from, to) = (files("from"), files("to"));
        for group in 0..80 {
            fs::create_dir_all(folder("from", group)).unwrap();
            fs::create_dir_all(folder("to", group)).unwrap();
        }
        let each = |what: &str, work: &(dyn Fn(usize) + Sync)| {
            timed(&format!("{what} 8000 x 32 KiB, {threads} threads"), 250 * MIB, || {
                on_threads(threads, |thread| (thread..80).step_by(threads).for_each(work));
            });
        };
        each("create", &|group| from(group).for_each(|path| fs::write(path, data).unwrap()));
        each("open and read", &|group| {
            from(group).for_each(|path| assert_eq!(fs::read(path).unwrap().len(), data.len()));
        });
        each("rename", &|group| from(group).zip(to(group)).for_each(|(from, to)| fs::rename(from, to).unwrap()));
        each("flush one by one", &|group| {
            to(group).for_each(|path| fs::OpenOptions::new().write(true).open(path).unwrap().sync_all().unwrap());
        });
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = "bench <folder> <limits|tiny|small|medium|large|several|moves|replaced|wide> [rounds] [history]";
    let (folder, name) = (Path::new(args.first().expect(usage)), args.get(1).expect(usage));
    if name == "limits" {
        return limits(folder);
    }
    let rounds = args.get(2).map_or(3, |n| n.parse().expect(usage));
    let history = args.iter().any(|a| a == "history");
    let scenario = scenario(name).expect(usage);
    for _ in 0..rounds {
        run(folder, name, &scenario, history);
    }
}
