//! What `plan` and `refine` promise.

mod common;

use proptest::prelude::*;
use udm_core::plan::DeltaCodec;
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{
    CancelToken, ChunkingParams, ErrorKind, FilePlan, Manifest, MemoryBlobs, OpContext, Progress, RelPath, Segment,
    UpdatePlan,
};
use udm_delta::{Effort, FileSignature, OldData, SignatureSet, plan, refine};
use udm_platform::SafeRoot;

fn files_in(folder: &std::path::Path) -> SafeRoot {
    SafeRoot::open(folder).unwrap()
}

fn planned(old: &Tree, new: &Tree) -> (UpdatePlan, Manifest, Manifest) {
    let (base, target) = (old.manifest(TEST_CHUNKING), new.manifest(TEST_CHUNKING));
    let plan = plan(&base, &target).unwrap();
    plan.validate(&base, &target).unwrap();
    (plan, base, target)
}

fn path(text: &str) -> RelPath {
    RelPath::parse(text).unwrap()
}

#[test]
fn identical_content_needs_nothing() {
    let tree = Tree::new().file("a", random_bytes(1, 50_000)).file("empty", "").dir("folder");
    let (plan, ..) = planned(&tree, &tree);
    assert!(plan.is_noop());
    assert_eq!((plan.stats.unchanged_files, plan.stats.unchanged_bytes, plan.stats.needed_blobs), (2, 50_000, 0));
}

#[test]
fn whole_files_are_copied_preferring_a_source_that_goes_away() {
    let data = random_bytes(1, 30_000);
    let old = Tree::new().file("a/kept", data.clone()).file("z/removed", data.clone());
    let new = Tree::new().file("a/kept", data.clone()).file("moved", data.clone()).file("second", data.clone());
    let (plan, ..) = planned(&old, &new);
    let copy = |to: &str| FilePlan::CopyOf { path: path(to), source: path("z/removed") };
    assert_eq!(plan.files, [copy("moved"), copy("second")]);
    let stats = &plan.stats;
    assert_eq!((stats.moved_files, stats.added_files, stats.removed_files), (1, 1, 0));
    assert_eq!((stats.reused_bytes, stats.staging_bytes, stats.needed_bytes), (60_000, 60_000, 0));
}

#[test]
fn an_insertion_reuses_long_runs_and_needs_little() {
    let old_data = random_bytes(2, 400_000);
    let mut new_data = old_data.clone();
    new_data.splice(100_000..100_000, random_bytes(3, 10));
    let (old, new) = (Tree::new().file("big", old_data), Tree::new().file("big", new_data));
    let (plan, _, target) = planned(&old, &new);
    let FilePlan::Assemble { segments, .. } = &plan.files[0] else { panic!("{plan:?}") };
    assert!(segments.len() <= 4, "adjacent ranges are coalesced: {segments:?}");
    assert!(plan.stats.needed_bytes < 40_000);
    assert_eq!(plan.stats.reused_bytes + plan.stats.needed_bytes, plan.stats.staging_bytes);
    assert_eq!(plan.stats.modified_files, 1);
    common::rebuild(&old, &plan, &target, &new.blobs(TEST_CHUNKING));
}

#[test]
fn data_is_taken_from_anywhere_in_the_base_and_distinct_blobs_count_once() {
    let (one, two, fresh) = (random_bytes(1, 80_000), random_bytes(2, 80_000), random_bytes(3, 80_000));
    let old = Tree::new().file("one", one.clone()).file("two", two.clone());
    let new = Tree::new()
        .file("two", one.clone())
        .file("x", [fresh.clone(), two.clone()].concat())
        .file("y", fresh.clone())
        .file("z", [&fresh[..], b"!"].concat());
    let (plan, _, target) = planned(&old, &new);
    assert!(plan.stats.needed_bytes < 120_000, "{:?}", plan.stats);
    common::rebuild(&old, &plan, &target, &new.blobs(TEST_CHUNKING));
}

#[test]
fn differently_chunked_manifests_reuse_whole_files_only() {
    let data = random_bytes(1, 200_000);
    let old = Tree::new().file("same", data.clone()).file("changed", data.clone());
    let new = Tree::new().file("renamed", data.clone()).file("changed", [&data[..], b"x"].concat());
    let base = old.manifest(TEST_CHUNKING);
    let coarse = ChunkingParams::with_average(16 * 1024);
    let target = new.manifest(coarse);
    let plan = plan(&base, &target).unwrap();
    plan.validate(&base, &target).unwrap();
    assert!(matches!(&plan.files[0], FilePlan::Assemble { segments, .. }
        if segments.iter().all(|s| matches!(s, Segment::Blob(_)))));
    assert!(matches!(plan.files[1], FilePlan::CopyOf { .. }));
    common::rebuild(&old, &plan, &target, &new.blobs(coarse));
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
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn any_plan_rebuilds_the_target(old in tree(), new in tree()) {
        let (first, base, target) = planned(&old, &new);
        prop_assert_eq!(&first, &plan(&base, &target).unwrap());
        common::rebuild(&old, &first, &target, &new.blobs(TEST_CHUNKING));
    }
}

/// Edits spread through a file: nearly every chunk differs, but little is new.
fn scattered(data: &[u8], every: usize) -> Vec<u8> {
    let mut out = data.to_vec();
    out.iter_mut().step_by(every).for_each(|b| *b ^= 0x55);
    out
}

struct Versions {
    old: Tree,
    new: Tree,
}

fn versions() -> Versions {
    let data = random_bytes(7, 600_000);
    let old = Tree::new().file("data/big.pak", data.clone()).file("gone/moved.bin", random_bytes(8, 300_000));
    let new = Tree::new()
        .file("data/big.pak", scattered(&data, 3000))
        .file("new/moved.bin", scattered(&random_bytes(8, 300_000), 2500))
        .file("fresh", random_bytes(9, 100_000));
    Versions { old, new }
}

fn signatures(tree: &Tree) -> SignatureSet {
    let mut set = SignatureSet::new();
    for (name, bytes) in &tree.0 {
        let signature = FileSignature::compute(&bytes[..], bytes.len() as u64, &OpContext::detached()).unwrap();
        set.insert(path(name), signature);
    }
    set
}

fn refined(v: &Versions, old: OldData, effort: Effort) -> (UpdatePlan, MemoryBlobs, Manifest) {
    let (plan, base, target) = planned(&v.old, &v.new);
    let blobs = v.new.blobs(TEST_CHUNKING);
    let new_dir = v.new.materialize();
    let ctx = OpContext::detached();
    let refined = refine(plan, &base, &target, &files_in(new_dir.path()), old, effort, &blobs, &ctx).unwrap();
    refined.validate(&base, &target).unwrap();
    (refined, blobs, target)
}

/// Path, source, codec and size of every delta.
fn deltas(plan: &UpdatePlan) -> Vec<(&str, &str, DeltaCodec, u32)> {
    let delta = |file| match file {
        &FilePlan::Delta { ref path, ref source, codec, ref delta, .. } => {
            Some((path.as_str(), source.as_str(), codec, delta.len))
        }
        _ => None,
    };
    plan.files.iter().filter_map(delta).collect()
}

#[test]
fn deltas_replace_blobs_with_either_kind_of_old_data() {
    let v = versions();
    let old_dir = v.old.materialize();
    let set = signatures(&v.old);
    let (unrefined, ..) = planned(&v.old, &v.new);
    for effort in [Effort::Balanced, Effort::Maximum] {
        let (plan, blobs, target) = refined(&v, OldData::Files(&files_in(old_dir.path())), effort);
        let found = deltas(&plan);
        assert_eq!(found.len(), 2, "{plan:?}");
        assert_eq!(found[1].1, "gone/moved.bin", "found under its old name");
        // What remains is almost only the file that is new.
        assert!(plan.stats.needed_bytes < 103_000, "{:?}", plan.stats);
        assert!(plan.stats.needed_bytes < unrefined.stats.needed_bytes / 4);
        common::rebuild(&v.old, &plan, &target, &blobs);
    }
    // Signatures cannot help with edits closer together than their blocks.
    let (plan, blobs, target) = refined(&v, OldData::Signatures(&set), Effort::Balanced);
    assert!(deltas(&plan).iter().all(|d| d.2 == DeltaCodec::Rolling));
    common::rebuild(&v.old, &plan, &target, &blobs);
    let (plan, ..) = refined(&v, OldData::None, Effort::Maximum);
    assert_eq!(plan, unrefined);
}

/// Reformatted text shifts after every few characters, which leaves nothing long
/// enough to copy. That is what the prefix codec is for.
#[test]
fn both_codecs_are_used_where_they_are_the_smaller_one() {
    let text = |separator: &str| -> Vec<u8> {
        let word = |i: u64| udm_core::ContentHash::of(&i.to_le_bytes()).to_string()[..12].to_owned();
        (0..9000).map(word).collect::<Vec<_>>().join(separator).into_bytes()
    };
    let binary = random_bytes(3, 200_000);
    let old = Tree::new().file("binary", binary.clone()).file("text", text(","));
    let new = Tree::new().file("binary", scattered(&binary, 700)).file("text", text(", "));
    let v = Versions { old, new };
    let dir = v.old.materialize();
    let (plan, blobs, target) = refined(&v, OldData::Files(&files_in(dir.path())), Effort::Balanced);
    let codecs: Vec<_> = deltas(&plan).iter().map(|d| (d.0, d.2)).collect();
    assert_eq!(codecs, [("binary", DeltaCodec::Rolling), ("text", DeltaCodec::ZstdPrefix)], "{:?}", deltas(&plan));
    common::rebuild(&v.old, &plan, &target, &blobs);
}

/// The same library in two folders, changed in both.
#[test]
fn the_same_change_in_several_places_is_one_delta() {
    let data = random_bytes(4, 300_000);
    let changed = scattered(&data, 5000);
    let old = Tree::new().file("a/lib", data.clone()).file("b/lib", data).file("c/lib", random_bytes(5, 300_000));
    let new = Tree::new().file("a/lib", changed.clone()).file("b/lib", changed.clone()).file("c/lib", changed);
    let v = Versions { old, new };
    let dir = v.old.materialize();
    // The third one started from something else, and still needs the blobs.
    let (plan, ..) = refined(&v, OldData::Files(&files_in(dir.path())), Effort::Balanced);
    assert_eq!(deltas(&plan).len(), 0);

    let without =
        |tree: &Tree| Tree(tree.0.iter().filter(|(p, _)| *p != "c/lib").map(|(p, b)| (p.clone(), b.clone())).collect());
    let v = Versions { old: without(&v.old), new: without(&v.new) };
    let dir = v.old.materialize();
    let (plan, blobs, target) = refined(&v, OldData::Files(&files_in(dir.path())), Effort::Balanced);
    let found = deltas(&plan);
    assert_eq!(found.iter().map(|d| (d.0, d.1)).collect::<Vec<_>>(), [("a/lib", "a/lib"), ("b/lib", "b/lib")]);
    assert_eq!(plan.stats.needed_blobs, 1, "{:?}", plan.stats);
    common::rebuild(&v.old, &plan, &target, &blobs);
}

/// Several megabytes of close edits: many parts, made on many threads.
#[test]
fn large_files_are_worked_on_in_parts_with_one_result() {
    let data = random_bytes(5, 9 << 20);
    let mut changed = scattered(&data[..5 << 20], 3000);
    changed.extend_from_slice(&random_bytes(6, 1 << 20));
    changed.extend_from_slice(&data[5 << 20..]);
    let small = |generation: u64| -> Vec<(String, Vec<u8>)> {
        let content = |i: u64| [random_bytes(100 + i, 20_000), random_bytes(i * 1000 + generation, 900)].concat();
        (0..60).map(|i| (format!("small/{i}"), content(i))).collect()
    };
    let with_small = |generation, big: Vec<u8>| {
        small(generation).into_iter().fold(Tree::new().file("big", big), |tree, (path, data)| tree.file(&path, data))
    };
    let v = Versions { old: with_small(1, data), new: with_small(2, changed) };
    let dir = v.old.materialize();
    let set = signatures(&v.old);
    let files = files_in(dir.path());
    for folder in [true, false] {
        let old = || if folder { OldData::Files(&files) } else { OldData::Signatures(&set) };
        let (plan, blobs, target) = refined(&v, old(), Effort::Balanced);
        common::rebuild(&v.old, &plan, &target, &blobs);
        assert_eq!(refined(&v, old(), Effort::Balanced).0, plan, "the same every time");
        // The new megabyte, and the new bytes of the small files.
        let new_data = (1 << 20) + 60 * 900;
        assert!(!folder || plan.stats.needed_bytes < new_data + 60_000, "{:?}", plan.stats);
        // In some of the small files, a single small chunk changed.
        assert!(deltas(&plan).len() > 20, "{:?}", plan.stats);
        assert!(!folder || deltas(&plan)[0].0 == "big");
    }
}

/// Only changed chunks and what they replaced are read: damage elsewhere, on
/// either side, goes unnoticed here and is the business of the final check.
#[test]
fn unchanged_parts_of_large_files_are_not_read() {
    let data = random_bytes(5, 2 << 20);
    let mut changed = data.clone();
    for at in (1_000_000..1_050_000).step_by(9000) {
        changed.splice(at..at, *b"inserted");
    }
    let v = Versions { old: Tree::new().file("f", data), new: Tree::new().file("f", changed) };
    let set = signatures(&v.old);
    let (plan, base, target) = planned(&v.old, &v.new);
    let (old_dir, new_dir) = (v.old.materialize(), v.new.materialize());
    let damage = |dir: &std::path::Path, at: usize| {
        let mut bytes = std::fs::read(dir.join("f")).unwrap();
        bytes[at] ^= 1;
        std::fs::write(dir.join("f"), bytes).unwrap();
    };
    let (old_files, new_files) = (files_in(old_dir.path()), files_in(new_dir.path()));
    let run = |old| {
        let blobs = MemoryBlobs::new();
        let ctx = OpContext::detached();
        refine(plan.clone(), &base, &target, &new_files, old, Effort::Balanced, &blobs, &ctx).map(|p| (p, blobs))
    };
    damage(old_dir.path(), 10);
    damage(new_dir.path(), 2_000_000);
    for old in [OldData::Files(&old_files), OldData::Signatures(&set)] {
        let (plan, blobs) = run(old).unwrap();
        assert_eq!(deltas(&plan).len(), 1);
        common::rebuild(&v.old, &plan, &target, &blobs);
    }
    // Where it matters, damage is noticed.
    damage(old_dir.path(), 1_000_000);
    assert_eq!(deltas(&run(OldData::Files(&old_files)).unwrap().0).len(), 0);
    damage(new_dir.path(), 1_000_000);
    for old in [OldData::Files(&old_files), OldData::Signatures(&set)] {
        assert_eq!(run(old).map(|_| ()).unwrap_err().kind(), ErrorKind::SourceChanged);
    }
}

#[test]
fn signature_deltas_handle_shifts() {
    let data = random_bytes(7, 900_000);
    let mut changed = data.clone();
    // Frequent small insertions defeat the chunks but not the blocks.
    for i in (0..20).rev() {
        changed.splice(i * 45_000..i * 45_000, *b"new");
    }
    let v = Versions { old: Tree::new().file("f", data), new: Tree::new().file("f", changed) };
    let set = signatures(&v.old);
    let (plan, blobs, target) = refined(&v, OldData::Signatures(&set), Effort::Balanced);
    assert!(matches!(plan.files[0], FilePlan::Delta { codec: DeltaCodec::Rolling, .. }), "{plan:?}");
    assert!(plan.stats.needed_bytes < 60_000, "{:?}", plan.stats);
    common::rebuild(&v.old, &plan, &target, &blobs);
}

#[test]
fn blobs_shared_with_other_files_are_not_counted_as_savings() {
    let data = random_bytes(1, 200_000);
    let added = random_bytes(2, 200_000);
    let old = Tree::new().file("a", data.clone());
    // `copy` still needs every blob that a delta for `a` would replace.
    let new = Tree::new().file("a", added.clone()).file("copy", [added, b"tail".to_vec()].concat());
    let v = Versions { old, new };
    let dir = v.old.materialize();
    let (plan, blobs, target) = refined(&v, OldData::Files(&files_in(dir.path())), Effort::Balanced);
    assert!(plan.files.iter().all(|f| matches!(f, FilePlan::Assemble { .. })), "{plan:?}");
    common::rebuild(&v.old, &plan, &target, &blobs);
}

#[test]
fn a_wrong_old_folder_is_not_used_and_a_changed_target_is_refused() {
    let v = versions();
    let wrong = Tree::new().file("data/big.pak", "something else").materialize();
    let (plan, ..) = refined(&v, OldData::Files(&files_in(wrong.path())), Effort::Balanced);
    assert!(plan.files.iter().all(|f| !matches!(f, FilePlan::Delta { .. })));

    let (plan, base, target) = planned(&v.old, &v.new);
    let old_dir = v.old.materialize();
    let new_dir = v.new.materialize();
    let big = new_dir.path().join("data/big.pak");
    let mut bytes = std::fs::read(&big).unwrap();
    bytes[5] ^= 1;
    std::fs::write(&big, bytes).unwrap();
    let out = MemoryBlobs::new();
    let run = |ctx: &OpContext, old| {
        refine(plan.clone(), &base, &target, &files_in(new_dir.path()), old, Effort::Fast, &out, ctx)
    };
    // Fast only looks at files with at least 1 MiB of blobs.
    assert!(run(&OpContext::detached(), OldData::Files(&files_in(old_dir.path()))).is_ok());
    let balanced = |old| {
        refine(
            plan.clone(),
            &base,
            &target,
            &files_in(new_dir.path()),
            old,
            Effort::Balanced,
            &out,
            &OpContext::detached(),
        )
    };
    let old_files = files_in(old_dir.path());
    let error = balanced(OldData::Files(&old_files)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SourceChanged);
    let set = signatures(&v.old);
    assert_eq!(balanced(OldData::Signatures(&set)).unwrap_err().kind(), ErrorKind::SourceChanged);

    let cancel = CancelToken::new();
    cancel.cancel();
    let ctx = OpContext::new(std::sync::Arc::new(|_| {}), cancel);
    let error = refine(
        plan.clone(),
        &base,
        &target,
        &files_in(new_dir.path()),
        OldData::Signatures(&set),
        Effort::Balanced,
        &out,
        &ctx,
    );
    assert_eq!(error.unwrap_err().kind(), ErrorKind::Cancelled);
}

/// A large file with `edits` busy regions that are far apart.
fn edited_regions(size: usize, edits: usize) -> Versions {
    let old = random_bytes(7, size);
    let mut new = old.clone();
    for edit in (0..edits).rev() {
        let at = (edit * 2 + 1) * size / (edits * 2);
        let mut region = scattered(&old[at..at + 100_000], 900);
        // Moves everything after it.
        region.splice(50_000..50_000, random_bytes(edit as u64, 3000));
        new.splice(at..at + 100_000, region);
    }
    Versions { old: Tree::new().file("f", old), new: Tree::new().file("f", new) }
}

fn regions_are_found(v: &Versions, edits: u64) {
    let dir = v.old.materialize();
    let (plan, blobs, target) = refined(v, OldData::Files(&files_in(dir.path())), Effort::Balanced);
    // The inserted bytes and a little for each of the scattered ones.
    assert!(plan.stats.needed_bytes < edits * 4500, "{:?}", plan.stats);
    common::rebuild(&v.old, &plan, &target, &blobs);
}

#[test]
fn regions_far_apart_are_searched_where_they_were() {
    regions_are_found(&edited_regions(20 << 20, 4), 4);
}

#[test]
#[ignore = "writes 600 MiB and needs a release build"]
fn files_beyond_every_memory_limit_are_handled() {
    regions_are_found(&edited_regions(300 << 20, 60), 60);
    // Changed from end to end, and too large to be held in memory.
    let old = random_bytes(8, 200 << 20);
    let new = scattered(&old, 5000);
    let v = Versions { old: Tree::new().file("f", old), new: Tree::new().file("f", new) };
    let dir = v.old.materialize();
    for effort in [Effort::Fast, Effort::Balanced] {
        let (plan, blobs, target) = refined(&v, OldData::Files(&files_in(dir.path())), effort);
        assert!(plan.stats.needed_bytes < 2 << 20, "{:?}", plan.stats);
        common::rebuild(&v.old, &plan, &target, &blobs);
    }
}

/// A file that is new from end to end is given up on, not searched to the end.
#[test]
fn hopeless_files_are_given_up() {
    let v = Versions {
        old: Tree::new().file("f", random_bytes(1, 1 << 20)),
        new: Tree::new().file("f", random_bytes(2, 60 << 20)),
    };
    let set = signatures(&v.old);
    let (plan, base, target) = planned(&v.old, &v.new);
    let dir = v.new.materialize();
    // The part that is never looked at may even be missing.
    let file = std::fs::OpenOptions::new().write(true).open(dir.path().join("f")).unwrap();
    file.set_len(50 << 20).unwrap();
    drop(file);
    let out = MemoryBlobs::new();
    let run = |ctx: &OpContext| {
        refine(plan.clone(), &base, &target, &files_in(dir.path()), OldData::Signatures(&set), Effort::Fast, &out, ctx)
    };
    // Parts that were already under way may reach the missing end.
    match run(&OpContext::detached()) {
        Ok(refined) => assert_eq!(refined, plan),
        Err(error) => assert_eq!(error.kind(), ErrorKind::SourceChanged),
    }
    assert!(out.is_empty());
}

#[test]
fn refining_stops_when_cancelled_under_way() {
    let many = |generation: u64| {
        let content = |i: u64| [random_bytes(i, 20_000), random_bytes(i * 1000 + generation, 900)].concat();
        (0..400).fold(Tree::new(), |tree, i| tree.file(&format!("f{i}"), content(i)))
    };
    let v = Versions { old: many(1), new: many(2) };
    let (plan, base, target) = planned(&v.old, &v.new);
    let (old_dir, new_dir) = (v.old.materialize(), v.new.materialize());
    let cancel = CancelToken::new();
    let reports = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (stop, seen) = (cancel.clone(), reports.clone());
    let sink = move |progress: Progress| {
        seen.store(progress.done_items, std::sync::atomic::Ordering::SeqCst);
        stop.cancel();
    };
    let ctx = OpContext::new(std::sync::Arc::new(sink), cancel);
    let old = OldData::Files(&files_in(old_dir.path()));
    let result =
        refine(plan, &base, &target, &files_in(new_dir.path()), old, Effort::Balanced, &MemoryBlobs::new(), &ctx);
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Cancelled);
    assert!(reports.load(std::sync::atomic::Ordering::SeqCst) < 200, "most files were never compared");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn any_refined_plan_rebuilds_the_target(old in tree(), new in tree(), edits in 1usize..40, coarse in any::<bool>()) {
        // Every file both trees have is edited, so that there is something to do.
        let edit = |(path, bytes): (&String, &Vec<u8>)| {
            let bytes = old.0.get(path).unwrap_or(bytes);
            (path.clone(), scattered(bytes, 200 * edits))
        };
        let new = Tree(new.0.iter().map(edit).collect());
        let chunking = if coarse { ChunkingParams::with_average(64 << 10) } else { TEST_CHUNKING };
        // Different chunk sizes on both sides leave the whole file to be matched.
        let (base, target) = (old.manifest(chunking), new.manifest(TEST_CHUNKING));
        let plan = plan(&base, &target).unwrap();
        let (old_dir, new_dir) = (old.materialize(), new.materialize());
        let set = signatures(&old);
        for old_data in [OldData::Files(&files_in(old_dir.path())), OldData::Signatures(&set)] {
            let blobs = new.blobs(TEST_CHUNKING);
            let ctx = OpContext::detached();
            let refined =
                refine(plan.clone(), &base, &target, &files_in(new_dir.path()), old_data, Effort::Balanced, &blobs, &ctx).unwrap();
            refined.validate(&base, &target).unwrap();
            prop_assert!(refined.stats.needed_bytes <= plan.stats.needed_bytes);
            common::rebuild(&old, &refined, &target, &blobs);
        }
    }
}
