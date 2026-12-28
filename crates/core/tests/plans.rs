//! The fast checks of plans and manifests against plain definitions, and what
//! they cost for very large folders.

use std::hint::black_box;
use std::time::Instant;

use proptest::prelude::*;
use udm_core::testkit::{TEST_CHUNKING, Tree};
use udm_core::*;

/// The rule, as written down for `UpdatePlan::validate`: the plan and the
/// removals together are exactly the difference between the two versions.
fn covers_the_difference(plan: &UpdatePlan, base: &Manifest, target: &Manifest) -> bool {
    let right = |path: &RelPath| {
        let wanted = target.file(path).map(|f| f.hash);
        base.file(path).map(|f| f.hash) == wanted
    };
    let planned = |path: &RelPath| plan.files.iter().any(|f| f.path() == path);
    let produced = target.files.iter().all(|f| planned(&f.path) || right(&f.path));
    let nothing_else = plan.files.iter().all(|f| target.file(f.path()).is_some());
    let gone: Vec<_> = base.files.iter().filter(|f| target.file(&f.path).is_none()).collect();
    let removed = plan.removals.len() == gone.len()
        && gone.iter().all(|f| plan.removals.iter().any(|r| r.path == f.path && r.expected == f.hash));
    produced && nothing_else && removed
}

fn tree() -> impl Strategy<Value = Tree> {
    prop::collection::btree_map("[a-d](/[a-c]x)?", 0..3u8, 0..7).prop_map(|files| {
        let names: Vec<String> = files.keys().cloned().collect();
        let usable = |name: &String| !names.iter().any(|other| other.starts_with(&format!("{name}/")));
        Tree(files.into_iter().filter(|(name, _)| usable(name)).map(|(name, byte)| (name, vec![byte; 3])).collect())
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4000))]

    #[test]
    fn only_plans_for_exactly_the_difference_are_accepted(
        base in tree(), target in tree(), stray in tree(), faults in prop::collection::vec(0..12u8, 24)
    ) {
        let (base, target) = (base.manifest(TEST_CHUNKING), target.manifest(TEST_CHUNKING));
        let stray = stray.manifest(TEST_CHUNKING);
        let mut fault = faults.into_iter().cycle().map(|f| f == 0);
        let mut faulty = || fault.next().unwrap();
        // A right plan in which, now and then, something is missing or too much.
        let file = |entry: &FileEntry| FilePlan::Assemble {
            path: entry.path.clone(),
            segments: entry.chunks.iter().map(|c| Segment::Blob(BlobRef { hash: c.hash, len: c.len })).collect(),
        };
        let mut files: Vec<_> = target
            .files
            .iter()
            .filter(|f| (base.file(&f.path).map(|b| b.hash) != Some(f.hash)) != faulty())
            .map(file)
            .collect();
        let removal = |f: &FileEntry| Removal { path: f.path.clone(), expected: f.hash };
        let mut removals: Vec<_> =
            base.files.iter().filter(|f| target.file(&f.path).is_none() != faulty()).map(removal).collect();
        if faulty() {
            files.extend(stray.files.iter().map(file));
            files.sort_by(|a, b| a.path().cmp(b.path()));
            files.dedup_by(|a, b| a.path() == b.path());
        }
        if faulty() {
            removals.extend(stray.files.iter().map(removal));
            removals.sort_by(|a, b| a.path.cmp(&b.path));
            removals.dedup_by(|a, b| a.path == b.path);
        }
        let plan = UpdatePlan {
            base: base.build_id(), target: target.build_id(), files, removals, stats: PlanStats::default(),
        };
        prop_assert_eq!(plan.validate(&base, &target).is_ok(), covers_the_difference(&plan, &base, &target));
    }
}

/// `cargo test --release -p udm-core --test plans -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn a_million_files() {
    let rounds = std::env::var("ROUNDS").map_or(5, |r| r.parse().unwrap());
    let time = |what: &str, run: &mut dyn FnMut()| {
        let mut best = f64::MAX;
        for _ in 0..rounds {
            let start = Instant::now();
            run();
            best = best.min(start.elapsed().as_secs_f64());
        }
        println!("{what:28} {:7.1} ms", best * 1e3);
    };
    let file = |i: u32, version: u32| FileEntry {
        path: RelPath::parse(&format!("Content/Maps/Area_{:03}/Tiles/{:02}/tile_{i:07}.uasset", i % 997, i % 13))
            .unwrap(),
        size: 40_000,
        hash: ContentHash::of(&[i, version].map(u32::to_le_bytes).concat()),
        attributes: FileAttributes::default(),
        chunks: vec![ChunkRef { hash: ContentHash::of(&i.to_le_bytes()), len: 40_000 }],
    };
    let manifest = |changed: u32| {
        let files = (0..1_000_000).map(|i| file(i, u32::from(i % 20 == 0) * changed)).collect();
        Manifest::new(ChunkingParams::DEFAULT, files, Vec::new()).unwrap()
    };
    let (base, target) = (manifest(0), manifest(1));
    let files: Vec<_> = target
        .files
        .iter()
        .filter(|f| base.file(&f.path).unwrap().hash != f.hash)
        .map(|f| FilePlan::Assemble {
            path: f.path.clone(),
            segments: vec![Segment::Blob(BlobRef { hash: f.chunks[0].hash, len: f.chunks[0].len })],
        })
        .collect();
    let stats = PlanStats::default();
    let plan = UpdatePlan { base: base.build_id(), target: target.build_id(), files, removals: Vec::new(), stats };
    let encoded = codec::encode_manifest(&base).unwrap();

    time("Manifest::build_id", &mut || _ = black_box(base.build_id()));
    time("Manifest::validate", &mut || base.validate().unwrap());
    time("UpdatePlan::validate", &mut || plan.validate(&base, &target).unwrap());
    time("encode_manifest", &mut || _ = black_box(codec::encode_manifest(&base).unwrap()));
    time("decode_manifest", &mut || _ = black_box(codec::decode_manifest(&encoded).unwrap()));
}
