//! A patch made from a base manifest and a target folder rebuilds the target.

#[path = "../../delta/tests/common/mod.rs"]
mod common;

use std::fs;
use std::os::windows::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use proptest::prelude::*;
use tempfile::TempDir;
use udm_core::package::Package;
use udm_core::plan::DeltaCodec;
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::version::{Confidence, MetadataSource, VersionFact};
use udm_core::{BlobSource, BuildId, CancelToken, ErrorKind, FilePlan, Manifest, OpContext, Progress, VersionClaim};
use udm_delta::{Effort, FileSignature, OldData, SignatureSet};
use udm_patch::{PackageFile, PatchFile, PatchInputs, PatchReport, create, export_package};
use udm_platform::SafeRoot;

struct Made {
    dir: TempDir,
    path: PathBuf,
    report: PatchReport,
}

fn manifest(tree: &Tree) -> Manifest {
    tree.manifest(TEST_CHUNKING)
}

fn files_in(folder: &Path) -> SafeRoot {
    SafeRoot::open(folder).unwrap()
}

fn inputs<'a>(
    base: &'a Manifest,
    target: &'a Manifest,
    target_files: &'a SafeRoot,
    old: OldData<'a>,
) -> PatchInputs<'a> {
    PatchInputs {
        base,
        target,
        target_files,
        old,
        effort: Effort::Balanced,
        claims: Vec::new(),
        release: None,
        collection: None,
    }
}

/// Only the base manifest and the target folder exist on the sender.
fn make(old: &Tree, new: &Tree) -> Made {
    let (base, target) = (manifest(old), manifest(new));
    let folder = new.materialize();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("update.udmpatch");
    let new_files = files_in(folder.path());
    let inputs = inputs(&base, &target, &new_files, OldData::None);
    let report = create(inputs, &path, &OpContext::detached()).unwrap();
    assert_eq!(report.bytes, fs::metadata(&path).unwrap().len());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "no temporary file stays behind");
    Made { dir, path, report }
}

/// Opens the patch and applies it to a folder holding `local`.
fn apply(path: &Path, local: &Tree) -> (Tree, udm_core::UpdatePlan) {
    let patch = PatchFile::open(path).unwrap();
    patch.verify(&OpContext::detached()).unwrap();
    let local_manifest = manifest(local);
    let plan = patch.plan_for(&local_manifest).unwrap();
    (common::rebuild(local, &plan, patch.target(), &patch), plan)
}

fn files(tree: &Tree) -> Tree {
    Tree(tree.0.iter().filter(|(p, _)| !p.ends_with('/')).map(|(p, b)| (p.clone(), b.clone())).collect())
}

fn check(old: &Tree, new: &Tree) -> Made {
    let made = make(old, new);
    let (result, plan) = apply(&made.path, old);
    assert_eq!(result, files(new));
    assert_eq!(plan.stats, made.report.stats);
    made
}

fn version(n: u64) -> Tree {
    let mut big = random_bytes(1, 500_000);
    for edit in 0..n {
        big.splice(edit as usize * 90_000..edit as usize * 90_000, random_bytes(100 + edit, 500));
    }
    let tree = Tree::new()
        .file("data/big.bin", big)
        .file("notes.txt", format!("version {n}\n").repeat(3000))
        .file(&format!("only/v{n}"), random_bytes(n, 10_000))
        .file("same", random_bytes(9, 40_000));
    tree.dir("empty")
}

#[test]
fn a_direct_update_and_a_downgrade_across_many_versions() {
    let (one, five) = (version(1), version(5));
    let up = check(&one, &five);
    assert!(up.report.stats.needed_bytes < 120_000, "{:?}", up.report.stats);
    check(&five, &one);
    let patch = PatchFile::open(&up.path).unwrap();
    assert_eq!(patch.header().base, manifest(&one).build_id());
    assert_eq!(patch.header().target, manifest(&five).build_id());
    assert_eq!(patch.target(), &manifest(&five));
}

/// Windows keeps files marked as temporary in memory for as long as it can, and
/// backup and synchronisation programs skip them.
#[test]
fn a_finished_patch_is_an_ordinary_file() {
    let made = make(&version(1), &version(2));
    let attributes = fs::metadata(&made.path).unwrap().file_attributes();
    assert_eq!(attributes & 0x100, 0, "FILE_ATTRIBUTE_TEMPORARY is set");
}

#[test]
fn the_instructions_name_what_the_patch_builds_and_removes() {
    let made = make(&Tree::new().file("gone", "g").file("same", "s"), &Tree::new().file("new", "n").file("same", "s"));
    let patch = PatchFile::open(&made.path).unwrap();
    let plan = patch.base_plan();
    let paths = |paths: Vec<&udm_core::RelPath>| paths.iter().map(|path| path.to_string()).collect::<Vec<_>>();
    assert_eq!(paths(plan.files.iter().map(udm_core::FilePlan::path).collect()), ["new"]);
    assert_eq!(paths(plan.removals.iter().map(|removal| &removal.path).collect()), ["gone"]);
}

#[test]
fn identical_content_packs_nothing() {
    let tree = version(2);
    let made = check(&tree, &tree);
    assert_eq!((made.report.payload_bytes, made.report.stats.needed_blobs), (0, 0));
    assert!(PatchFile::open(&made.path).unwrap().plan_for(&manifest(&tree)).unwrap().is_noop());
}

#[test]
fn an_insertion_into_a_large_file_stays_small() {
    let data = random_bytes(3, 3_000_000);
    let mut changed = data.clone();
    changed.splice(10..10, *b"a few new bytes");
    let made = check(&Tree::new().file("f", data), &Tree::new().file("f", changed));
    assert!(made.report.bytes < 40_000, "{}", made.report.bytes);
}

#[test]
fn a_file_that_needs_the_data_of_a_moved_one() {
    let (a, b) = (random_bytes(1, 200_000), random_bytes(2, 200_000));
    let old = Tree::new().file("a", a.clone()).file("b", b.clone());
    let new = Tree::new().file("moved/a", a.clone()).file("b", [&a[50_000..], &b[..]].concat()).file("a", b);
    let made = check(&old, &new);
    assert!(made.report.payload_bytes < 40_000, "{}", made.report.payload_bytes);
}

#[test]
fn a_different_base_is_accepted_only_when_the_data_suffices() {
    let shared = random_bytes(5, 300_000);
    let added = random_bytes(6, 100_000);
    let old = Tree::new().file("f", shared.clone());
    let new = Tree::new().file("f", [&shared[..], &added].concat());
    let made = make(&old, &new);
    let patch = PatchFile::open(&made.path).unwrap();

    // The same content under another name, plus files of the recipient's own.
    let similar = Tree::new().file("elsewhere", shared.clone()).file("extra", "x");
    let (result, plan) = apply(&made.path, &similar);
    assert_eq!(result, files(&new));
    assert_eq!(plan.removals.len(), 2);

    let (result, plan) = apply(&made.path, &new);
    assert_eq!(result, files(&new));
    assert!(plan.is_noop());

    let unrelated = Tree::new().file("f", random_bytes(7, 300_000));
    let error = patch.plan_for(&manifest(&unrelated)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::IncompatibleBase);
    // Somebody with another source learns exactly what to look for there.
    let plan = patch.plan_with_others(&manifest(&unrelated)).unwrap();
    let (here, elsewhere): (Vec<_>, Vec<_>) = plan.needed_blobs().into_iter().partition(|blob| patch.contains(blob));
    let bytes = |blobs: Vec<udm_core::BlobRef>| blobs.iter().map(|blob| u64::from(blob.len)).sum::<u64>();
    let (here, elsewhere) = (bytes(here), bytes(elsewhere));
    assert_eq!(here + elsewhere, 400_000);
    assert!(here >= 90_000 && elsewhere >= 200_000, "{here} {elsewhere}");
}

fn scattered(data: &[u8], every: usize) -> Vec<u8> {
    let mut out = data.to_vec();
    out.iter_mut().step_by(every).for_each(|b| *b ^= 0x55);
    out
}

#[test]
fn deltas_travel_in_the_patch_and_serve_a_renamed_base_file() {
    let data = random_bytes(1, 700_000);
    let old = Tree::new().file("f", data.clone());
    let new = Tree::new().file("f", scattered(&data, 3000));
    let (base, target) = (manifest(&old), manifest(&new));
    let (old_dir, new_dir) = (old.materialize(), new.materialize());
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("d.udmpatch");
    let old_files = files_in(old_dir.path());
    let new_files = files_in(new_dir.path());
    let request = inputs(&base, &target, &new_files, OldData::Files(&old_files));
    let report = create(request, &path, &OpContext::detached()).unwrap();
    assert_eq!(report.delta_files, 1);
    assert!(report.bytes < 20_000, "{}", report.bytes);
    assert_eq!(apply(&path, &old).0, new);

    let renamed = Tree::new().file("g", data);
    let (result, plan) = apply(&path, &renamed);
    assert_eq!(result, new);
    assert!(matches!(&plan.files[0], FilePlan::Delta { source, .. } if source.as_str() == "g"));
    let other = manifest(&Tree::new().file("f", "different"));
    assert_eq!(PatchFile::open(&path).unwrap().plan_for(&other).unwrap_err().kind(), ErrorKind::IncompatibleBase);
}

#[test]
fn signature_deltas_work_without_the_old_bytes() {
    let data = random_bytes(2, 900_000);
    let mut changed = data.clone();
    for i in (0..20).rev() {
        changed.splice(i * 45_000..i * 45_000, *b"new");
    }
    let old = Tree::new().file("f", data.clone());
    let new = Tree::new().file("f", changed);
    let mut set = SignatureSet::new();
    let signature = FileSignature::compute(&data[..], data.len() as u64, &OpContext::detached()).unwrap();
    set.insert("f".parse().unwrap(), signature);
    let (base, target) = (manifest(&old), manifest(&new));
    let new_dir = new.materialize();
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("s.udmpatch");
    let new_files = files_in(new_dir.path());
    let request = inputs(&base, &target, &new_files, OldData::Signatures(&set));
    let report = create(request, &path, &OpContext::detached()).unwrap();
    assert_eq!(report.delta_files, 1);
    let (result, plan) = apply(&path, &old);
    assert_eq!(result, new);
    assert!(matches!(plan.files[0], FilePlan::Delta { codec: DeltaCodec::Rolling, .. }));
}

/// Repetitive metadata compresses beyond what a reader accepts, so it has to be
/// stored as it is.
#[test]
fn metadata_that_compresses_too_well_can_still_be_opened() {
    let mut target = manifest(&Tree::new().file("zeros", [0]));
    let chunk = target.files[0].chunks[0];
    target.files[0].chunks = vec![chunk; 300_000];
    target.files[0].size = 300_000;
    let raw = 300_000 * 33;
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("z.udmpatch");
    let report =
        create(inputs(&target, &target, &files_in(out.path()), OldData::None), &path, &OpContext::detached()).unwrap();
    assert!(report.bytes >= raw);
    assert_eq!(PatchFile::open(&path).unwrap().target(), &target);
}

/// The slowest setting, and files that take every path: whole, in parts, by
/// signature, and as blobs.
#[test]
fn every_effort_round_trips_with_either_kind_of_old_data() {
    let big = random_bytes(1, 5 << 20);
    let mut changed = scattered(&big[..4 << 20], 9000);
    changed.splice(1 << 20..1 << 20, random_bytes(2, 70_000));
    let lines = |word: &str| (0..20_000).flat_map(|i| format!("{word} {i}\n").into_bytes()).collect::<Vec<u8>>();
    let old = Tree::new().file("big", big).file("text", lines("line")).file("gone", "x");
    let new = Tree::new().file("big", changed).file("text", lines("Line")).file("new", random_bytes(3, 50_000));
    let (base, target) = (manifest(&old), manifest(&new));
    let (old_dir, new_dir) = (old.materialize(), new.materialize());
    let out = tempfile::tempdir().unwrap();
    let mut set = SignatureSet::new();
    for (path, bytes) in &old.0 {
        let signature = FileSignature::compute(&bytes[..], bytes.len() as u64, &OpContext::detached()).unwrap();
        set.insert(path.parse().unwrap(), signature);
    }
    let mut sizes = Vec::new();
    for effort in [Effort::Fast, Effort::Balanced, Effort::Maximum] {
        for old_data in [OldData::Files(&files_in(old_dir.path())), OldData::Signatures(&set), OldData::None] {
            let path = out.path().join(format!("{}.udmpatch", sizes.len()));
            let new_files = files_in(new_dir.path());
            let request = PatchInputs { effort, ..inputs(&base, &target, &new_files, old_data) };
            sizes.push(create(request, &path, &OpContext::detached()).unwrap().bytes);
            assert_eq!(apply(&path, &old).0, new);
        }
    }
    assert!(sizes[3] < 200_000 && sizes[6] < 200_000 && sizes[5] > 1_000_000, "{sizes:?}");
}

/// Many blocks, compressible and not, and blobs larger than one block's share.
#[test]
fn a_payload_of_many_blocks() {
    let text: Vec<u8> = (0..400_000u32).flat_map(|i| format!("line {i}\n").into_bytes()).collect();
    let new = Tree::new().file("random", random_bytes(1, 9 << 20)).file("text", text).file("zeros", vec![0u8; 5 << 20]);
    let made = check(&Tree::new(), &new);
    assert!(made.report.bytes < (10 << 20), "{}", made.report.bytes);
}

#[test]
fn claims_about_other_versions_are_left_out() {
    let (old, new) = (version(1), version(2));
    let (base, target) = (manifest(&old), manifest(&new));
    let claim = |build, text: &str| VersionClaim {
        build,
        fact: VersionFact::Number(text.into()),
        source: MetadataSource::Person,
        confidence: Confidence::UserConfirmed,
        contributor: None,
        recorded_unix: 1,
    };
    let folder = new.materialize();
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("c.udmpatch");
    let new_files = files_in(folder.path());
    let mut request = inputs(&base, &target, &new_files, OldData::None);
    request.claims = vec![claim(base.build_id(), "1"), claim(BuildId([7; 32]), "x"), claim(target.build_id(), "2")];
    create(request, &path, &OpContext::detached()).unwrap();
    let header = PatchFile::open(&path).unwrap().header().clone();
    assert_eq!(header.claims, [claim(base.build_id(), "1"), claim(target.build_id(), "2")]);

    let new_files = files_in(folder.path());
    let mut request = inputs(&base, &target, &new_files, OldData::None);
    request.claims = vec![claim(base.build_id(), " ")];
    assert_eq!(create(request, &path, &OpContext::detached()).unwrap_err().kind(), ErrorKind::Malformed);
}

#[test]
fn a_changed_source_or_cancellation_leaves_the_output_alone() {
    let (old, new) = (version(1), version(3));
    let (base, target) = (manifest(&old), manifest(&new));
    let folder = new.materialize();
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("u.udmpatch");
    fs::write(&path, "previous").unwrap();
    let untouched = || {
        assert_eq!(fs::read(&path).unwrap(), b"previous");
        assert_eq!(fs::read_dir(out.path()).unwrap().count(), 1);
    };

    // Cancelled while packing is under way.
    let big = Tree::new().file("big", random_bytes(1, 20 << 20));
    let (big_target, big_folder) = (manifest(&big), big.materialize());
    let cancel = CancelToken::new();
    let stop = cancel.clone();
    let ctx = OpContext::new(
        Arc::new(move |p: Progress| {
            if p.done_bytes > 0 {
                stop.cancel();
            }
        }),
        cancel,
    );
    let new_files = files_in(big_folder.path());
    let request = inputs(&base, &big_target, &new_files, OldData::None);
    assert_eq!(create(request, &path, &ctx).unwrap_err().kind(), ErrorKind::Cancelled);
    untouched();

    let notes = folder.path().join("notes.txt");
    let original = fs::read(&notes).unwrap();
    for changed in [original[..100].to_vec(), scattered(&original, 7)] {
        fs::write(&notes, changed).unwrap();
        let new_files = files_in(folder.path());
        let request = inputs(&base, &target, &new_files, OldData::None);
        let error = create(request, &path, &OpContext::detached()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::SourceChanged, "{error}");
        untouched();
    }
    fs::remove_file(&notes).unwrap();
    let new_files = files_in(folder.path());
    let request = inputs(&base, &target, &new_files, OldData::None);
    let error = create(request, &path, &OpContext::detached()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SourceChanged, "{error}");
    untouched();
}

/// Threads that rebuild different files read from different blocks at the same
/// time, and return to blocks that others have used.
#[test]
fn many_threads_read_side_by_side() {
    let text = |seed: u64| -> Vec<u8> {
        let word = |i: u64| format!("{} ", udm_core::ContentHash::of(&(seed << 32 | i).to_le_bytes()));
        (0..12_000).flat_map(|i| word(i).into_bytes()).collect()
    };
    let new = (0..24).fold(Tree::new(), |tree, i| tree.file(&format!("f{i:02}"), text(i)));
    let made = make(&Tree::new(), &new);
    let patch = PatchFile::open(&made.path).unwrap();
    let blobs = patch.plan_for(&manifest(&Tree::new())).unwrap().needed_blobs();
    assert!(made.report.payload_bytes > 16 << 20 && blobs.len() > 1000);
    std::thread::scope(|scope| {
        for thread in 0..24 {
            let (patch, blobs) = (&patch, &blobs);
            scope.spawn(move || {
                for blob in blobs.iter().skip(thread * 40).step_by(7) {
                    assert_eq!(udm_core::ContentHash::of(&patch.read(blob).unwrap()), blob.hash);
                }
            });
        }
    });
}

/// Every read either fails or returns the true bytes.
fn probe(path: &Path, old: &Tree, expected: &Manifest) {
    let Ok(patch) = PatchFile::open(path) else { return };
    let verified = patch.verify(&OpContext::detached());
    let base = manifest(old);
    let Ok(plan) = patch.plan_for(&base) else { return };
    assert_eq!(patch.target(), expected);
    for blob in plan.needed_blobs() {
        match patch.read(&blob) {
            Ok(bytes) => assert_eq!(udm_core::ContentHash::of(&bytes), blob.hash),
            Err(error) => assert!(verified.is_err(), "{error}"),
        }
    }
}

#[test]
fn mutated_and_truncated_patches_never_return_wrong_bytes() {
    let (old, new) = (version(1), version(4));
    let made = make(&old, &new);
    let good = fs::read(&made.path).unwrap();
    let target = manifest(&new);
    let meta_offset = u64::from_le_bytes(good[16..24].try_into().unwrap()) as usize;

    // Every structural boundary, and a spread of positions between them.
    let mut places = vec![0, 7, 8, 10, 12, 16, 24, 32, 40, 71, 72, 103, 104, 105];
    places.extend([meta_offset - 1, meta_offset, meta_offset + 1, good.len() - 1]);
    places.extend((0..good.len()).step_by(good.len() / 150));
    places.sort_unstable();

    // Files that just changed are slow to open, as the virus scanner reads them
    // first. So this uses a few files at the same time, and changes them in place.
    let attack = |bad: &Path, places: &[usize]| {
        fs::write(bad, &good).unwrap();
        let file = fs::OpenOptions::new().write(true).open(bad).unwrap();
        for &at in places {
            for flip in [1, 0x80] {
                file.seek_write(&[good[at] ^ flip], at as u64).unwrap();
                probe(bad, &old, &target);
            }
            file.seek_write(&good[at..=at], at as u64).unwrap();
        }
        probe(bad, &old, &target);
        file.seek_write(b"more", good.len() as u64).unwrap();
        assert!(PatchFile::open(bad).is_err());
        for &at in places.iter().rev() {
            file.set_len(at as u64).unwrap();
            assert!(PatchFile::open(bad).is_err(), "cut at {at}");
        }
    };
    std::thread::scope(|scope| {
        for (n, places) in places.chunks(places.len().div_ceil(16)).enumerate() {
            let bad = made.dir.path().join(format!("bad{n}"));
            let attack = &attack;
            scope.spawn(move || attack(&bad, places));
        }
    });
}

#[test]
fn damaged_payload_is_reported_when_read() {
    let made = make(&Tree::new(), &version(1));
    let mut bytes = fs::read(&made.path).unwrap();
    bytes[200] ^= 1;
    fs::write(&made.path, bytes).unwrap();
    let patch = PatchFile::open(&made.path).unwrap();
    let plan = patch.plan_for(&manifest(&Tree::new())).unwrap();
    assert_eq!(patch.verify(&OpContext::detached()).unwrap_err().kind(), ErrorKind::Corrupted);
    let failed: Vec<_> = plan.needed_blobs().iter().filter_map(|b| patch.read(b).err()).collect();
    assert!(!failed.is_empty() && failed.iter().all(|e| e.kind() == ErrorKind::Corrupted));
}

#[test]
fn an_add_on_carries_the_content_of_its_files() {
    let base = Tree::new().file("keep", "keep").file("old", "old").file("gone", "gone");
    let modded = Tree::new().file("keep", "keep").file("old", random_bytes(1, 100_000)).file("added", "added");
    let package = Package::from_difference("Mod".into(), &manifest(&base), &manifest(&modded)).unwrap();
    let blobs = modded.blobs(TEST_CHUNKING);
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("mod.udmaddon");
    let ctx = OpContext::detached();
    let size = export_package(&package, &blobs, &path, &ctx).unwrap();
    assert_eq!(size, fs::metadata(&path).unwrap().len());

    let file = PackageFile::open(&path).unwrap();
    file.verify(&ctx).unwrap();
    assert_eq!(file.package(), &package);
    for change in &package.changes {
        for chunk in change.entry().iter().flat_map(|e| &e.chunks) {
            let blob = udm_core::BlobRef { hash: chunk.hash, len: chunk.len };
            assert!(file.contains(&blob));
            assert_eq!(file.read(&blob).unwrap(), blobs.read(&blob).unwrap());
        }
    }
    let absent = udm_core::BlobRef { hash: udm_core::ContentHash::of(b"keep"), len: 4 };
    assert_eq!(file.read(&absent).unwrap_err().kind(), ErrorKind::MissingData);
    // The two kinds of file are not mistaken for each other.
    assert!(PatchFile::open(&path).is_err());

    let empty = Tree::new().blobs(TEST_CHUNKING);
    let error = export_package(&package, &empty, &out.path().join("x"), &ctx).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::MissingData);
    assert_eq!(fs::read_dir(out.path()).unwrap().count(), 1);
}

/// Content assembled from a small pool of pieces, so that trees share data.
fn tree() -> impl Strategy<Value = Tree> {
    let piece = (0u64..5, 0usize..3).prop_map(|(seed, len)| random_bytes(seed, [7, 9_000, 30_000][len]));
    let file = prop::collection::vec(piece, 0..4).prop_map(|pieces| pieces.concat());
    let name = prop::sample::select(vec!["a", "b", "c", "d/a", "d/e", "f/g/h"]);
    prop::collection::btree_map(name, file, 0..6)
        .prop_map(|files| Tree(files.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn any_pair_of_trees_round_trips(old in tree(), new in tree()) {
        check(&old, &new);
    }
}
