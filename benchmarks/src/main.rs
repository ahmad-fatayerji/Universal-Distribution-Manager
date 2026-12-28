//! `cargo run --release -p udm-bench -- [MiB per version] [scenario]` prints the
//! matrix: builds each scenario on disk, makes a patch with every method,
//! rebuilds every file from the old folder and the patch and verifies the
//! hashes. The other commands look at one thing each:
//!
//! - `limits [file]`: what the machine and the libraries can do at best.
//! - `scale <files> <chunks per file>`: planning and metadata alone.
//! - `files <dir> <scenario> <MiB>` writes a scenario to `<dir>/old` and
//!   `<dir>/new`; `single <dir> <method number> [fast|balanced|maximum]` then
//!   runs one method on these or any other two folders, so that its peak memory
//!   can be measured, and on real data.
//!
//! See `docs/BENCHMARKS.md`.

mod data;
mod limits;
mod scale;

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Instant;

use rayon::prelude::*;
use udm_core::{
    BlobSource, ChunkingParams, ContentHash, Error, FileAttributes, FileEntry, FilePlan, Hasher, Manifest, OpContext,
    RelPath, Result, Segment, chunk_reader,
};
use udm_delta::{Effort, FileSignature, OldData, SignatureSet, compress};
use udm_patch::{PatchFile, PatchInputs, create};
use udm_platform::SafeRoot;

use crate::data::SCENARIOS;

#[derive(Clone, Copy)]
enum Method {
    Chunks(u32),
    Signatures,
    Prefix,
}

const METHODS: [(&str, Method); 6] = [
    ("chunks 16K", Method::Chunks(16 << 10)),
    ("chunks 64K", Method::Chunks(64 << 10)),
    ("chunks 256K", Method::Chunks(256 << 10)),
    ("chunks 1M", Method::Chunks(1 << 20)),
    ("signature delta", Method::Signatures),
    ("prefix delta", Method::Prefix),
];

fn manifest(root: &Path, paths: &[String], params: ChunkingParams) -> Result<Manifest> {
    let files = paths
        .par_iter()
        .map(|path| {
            let native = root.join(path);
            let file = File::open(&native).map_err(udm_core::Error::io("could not open", &native))?;
            let mut hasher = Hasher::new();
            let mut chunks = Vec::new();
            let mut size = 0;
            chunk_reader(file, params, udm_core::Error::io("could not read", &native), |chunk, bytes| {
                hasher.update(bytes);
                size += u64::from(chunk.len);
                chunks.push(chunk);
                Ok(())
            })?;
            Ok(FileEntry {
                path: RelPath::parse(path)?,
                size,
                hash: hasher.finish(),
                attributes: FileAttributes::default(),
                chunks,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Manifest::new(params, files, Vec::new())
}

fn signatures(root: &Path, base: &Manifest) -> Result<SignatureSet> {
    let ctx = OpContext::detached();
    let mut set = SignatureSet::new();
    for entry in &base.files {
        let native = entry.path.to_native(root);
        let file = File::open(&native).map_err(udm_core::Error::io("could not open", &native))?;
        set.insert(entry.path.clone(), FileSignature::compute(file, entry.size, &ctx)?);
    }
    Ok(set)
}

/// Rebuilds every planned file from the old folder and the patch, hashing
/// instead of writing, and checks the result.
fn rebuild(patch: &PatchFile, old: &Path, base: &Manifest) -> Result<()> {
    let plan = patch.plan_for(base)?;
    let open = |path: &RelPath| {
        let native = path.to_native(old);
        File::open(&native).map_err(udm_core::Error::io("could not open", &native))
    };
    let failed = |e: io::Error| udm_core::Error::io("could not read", old)(e);
    for file in &plan.files {
        let entry = patch.target().file(file.path()).expect("the plan was validated");
        let mut hasher = Hasher::new();
        match file {
            FilePlan::CopyOf { source, .. } => {
                io::copy(&mut open(source)?, &mut hasher).map_err(failed)?;
            }
            FilePlan::Assemble { segments, .. } => {
                let mut last: Option<(&RelPath, File)> = None;
                for segment in segments {
                    match segment {
                        Segment::Local { source, offset, len } => {
                            if last.as_ref().is_none_or(|(path, _)| *path != source) {
                                last = Some((source, open(source)?));
                            }
                            let file = &mut last.as_mut().expect("just opened").1;
                            file.seek(SeekFrom::Start(*offset)).map_err(failed)?;
                            io::copy(&mut file.take(*len), &mut hasher).map_err(failed)?;
                        }
                        Segment::Blob(blob) => {
                            hasher.update(&patch.read(blob)?);
                        }
                    }
                }
            }
            FilePlan::Delta { source, codec, delta, .. } => {
                let mut source = open(source)?;
                udm_delta::decode(*codec, &mut source, &patch.read(delta)?, entry.size, &mut hasher)?;
            }
        }
        assert_eq!(hasher.finish(), entry.hash, "{} was rebuilt wrongly", entry.path);
    }
    Ok(())
}

/// What sending every file that differs, compressed, would cost.
fn full_replacement(new: &Path, base: &Manifest, target: &Manifest) -> Result<u64> {
    let changed: Vec<&FileEntry> =
        target.files.iter().filter(|f| base.file(&f.path).is_none_or(|b| b.hash != f.hash)).collect();
    changed
        .par_iter()
        .map(|entry| {
            let native = entry.path.to_native(new);
            let bytes = fs::read(&native).map_err(udm_core::Error::io("could not read", &native))?;
            assert_eq!(ContentHash::of(&bytes), entry.hash);
            let mut total = 0;
            for part in bytes.chunks(4 << 20) {
                total += compress::compress(part, Effort::Balanced)?.map_or(part.len(), |p| p.len()) as u64;
            }
            Ok(total)
        })
        .sum()
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1 << 20)
}

struct Run {
    bytes: u64,
    delta_files: u64,
    created: f64,
    rebuilt: f64,
}

/// Makes a patch by one method, then rebuilds and verifies from it.
fn run(
    method: Method,
    effort: Effort,
    old_dir: &Path,
    new_dir: &Path,
    base: &Manifest,
    target: &Manifest,
    path: &Path,
) -> Result<Run> {
    remove_previous(path)?;
    let set;
    let (old_files, new_files) = (SafeRoot::open(old_dir)?, SafeRoot::open(new_dir)?);
    let started = Instant::now();
    let old = match method {
        Method::Chunks(_) => OldData::None,
        Method::Signatures => {
            // The recipient's share of the work is included in the time.
            set = signatures(old_dir, base)?;
            OldData::Signatures(&set)
        }
        Method::Prefix => OldData::Files(&old_files),
    };
    let inputs = PatchInputs {
        base,
        target,
        target_files: &new_files,
        old,
        effort,
        claims: Vec::new(),
        release: None,
        collection: None,
    };
    let report = create(inputs, path, &OpContext::detached())?;
    let created = started.elapsed().as_secs_f64();
    let started = Instant::now();
    rebuild(&PatchFile::open(path)?, old_dir, base)?;
    let rebuilt = started.elapsed().as_secs_f64();
    Ok(Run { bytes: report.bytes, delta_files: report.delta_files, created, rebuilt })
}

/// Makes way for the next run: `create` never replaces a file.
fn remove_previous(patch: &Path) -> Result<()> {
    match fs::remove_file(patch) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(Error::io("could not remove", patch)(e)),
        _ => Ok(()),
    }
}

fn chunking(method: Method) -> ChunkingParams {
    ChunkingParams::with_average(match method {
        Method::Chunks(average) => average,
        _ => ChunkingParams::DEFAULT.avg,
    })
}

/// The files of one scenario, written to `dir`, for [`single`].
fn files(dir: &Path, scenario: &str, size: usize) -> Result<()> {
    let (_, build) = SCENARIOS.iter().find(|(name, _)| name.contains(scenario)).expect("a known scenario");
    let (old, new) = build(size << 20);
    old.write_to(&dir.join("old"));
    new.write_to(&dir.join("new"));
    Ok(())
}

/// Paths of all files below `root`, relative to it.
fn list(root: &Path, below: &str, into: &mut Vec<String>) -> Result<()> {
    let folder = root.join(below);
    let failed = |e: io::Error| udm_core::Error::io("could not list", &folder)(e);
    for entry in fs::read_dir(&folder).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let path = format!("{below}{}", entry.file_name().to_string_lossy());
        if entry.file_type().map_err(failed)?.is_dir() {
            list(root, &format!("{path}/"), into)?;
        } else {
            into.push(path);
        }
    }
    Ok(())
}

/// One method on folders already on disk.
fn single(dir: &Path, method: usize, effort: Effort) -> Result<()> {
    let (name, method) = METHODS[method];
    let (old, new) = (dir.join("old"), dir.join("new"));
    let (mut old_paths, mut new_paths) = (Vec::new(), Vec::new());
    list(&old, "", &mut old_paths)?;
    list(&new, "", &mut new_paths)?;
    let params = chunking(method);
    let started = Instant::now();
    let (base, target) = (manifest(&old, &old_paths, params)?, manifest(&new, &new_paths, params)?);
    let scanned = started.elapsed().as_secs_f64();
    let run = run(method, effort, &old, &new, &base, &target, &dir.join("single.udmpatch"))?;
    let started = Instant::now();
    PatchFile::open(&dir.join("single.udmpatch"))?.verify(&OpContext::detached())?;
    println!(
        "{name}: scan {scanned:.2} s, create {:.2} s, rebuild {:.2} s, verify {:.2} s, patch {:.3} MiB, {} deltas",
        run.created,
        run.rebuilt,
        started.elapsed().as_secs_f64(),
        mib(run.bytes),
        run.delta_files
    );
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |at: usize, or: usize| args.get(at).and_then(|a| a.parse().ok()).unwrap_or(or);
    match args.first().map(String::as_str) {
        Some("scale") => return scale::print(number(1, 1000), number(2, 1000)),
        Some("limits") => return limits::print(args.get(1).map(Path::new)),
        Some("files") => return files(Path::new(&args[1]), &args[2], number(3, 512)),
        Some("single") => {
            let effort = match args.get(3).map(String::as_str) {
                Some("fast") => Effort::Fast,
                Some("maximum") => Effort::Maximum,
                _ => Effort::Balanced,
            };
            return single(Path::new(&args[1]), number(2, 1), effort);
        }
        _ => {}
    }
    let size = number(0, 32);
    let only = args.get(1);
    println!("{size} MiB per version, {} threads\n", rayon::current_num_threads());
    println!("| scenario | method | patch MiB | of full % | create s | rebuild s | deltas |");
    println!("| --- | --- | ---: | ---: | ---: | ---: | ---: |");
    for (name, build) in SCENARIOS {
        if only.is_some_and(|wanted| !name.contains(wanted.as_str())) {
            continue;
        }
        let (old_tree, new_tree) = build(size << 20);
        let (old_dir, new_dir) = (old_tree.materialize(), new_tree.materialize());
        let out = tempfile::tempdir().expect("a temporary folder");
        let paths = |tree: &udm_core::testkit::Tree| tree.0.keys().cloned().collect::<Vec<_>>();
        let (old_paths, new_paths) = (paths(&old_tree), paths(&new_tree));
        drop((old_tree, new_tree));

        let mut full = None;
        for (method_name, method) in METHODS {
            let params = chunking(method);
            let base = manifest(old_dir.path(), &old_paths, params)?;
            let target = manifest(new_dir.path(), &new_paths, params)?;
            let full = match full {
                Some(full) => full,
                None => {
                    let started = Instant::now();
                    let bytes = full_replacement(new_dir.path(), &base, &target)?;
                    println!(
                        "| {name} | full zstd | {:.3} | 100.0 | {:.2} | - | 0 |",
                        mib(bytes),
                        started.elapsed().as_secs_f64()
                    );
                    *full.insert(bytes)
                }
            };

            let path = out.path().join("patch.udmpatch");
            let run = run(method, Effort::Balanced, old_dir.path(), new_dir.path(), &base, &target, &path)?;
            let share = if full == 0 { 0.0 } else { 100.0 * run.bytes as f64 / full as f64 };
            println!(
                "| {name} | {method_name} | {:.3} | {share:.1} | {:.2} | {:.2} | {} |",
                mib(run.bytes),
                run.created,
                run.rebuilt,
                run.delta_files
            );
        }
    }
    Ok(())
}
