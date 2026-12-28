use udm_core::codec::{decode_manifest, encode_manifest};
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::*;

fn sample() -> Tree {
    Tree::new()
        .file("data/big.pak", random_bytes(1, 200_000))
        .file("readme.txt", "hello")
        .file("empty.bin", "")
        .dir("Saved/Empty")
}

#[test]
fn manifest_round_trips_canonically() {
    let manifest = sample().manifest(TEST_CHUNKING);
    let bytes = encode_manifest(&manifest).unwrap();
    assert_eq!(decode_manifest(&bytes).unwrap(), manifest);
    assert_eq!(encode_manifest(&decode_manifest(&bytes).unwrap()).unwrap(), bytes);
}

#[test]
fn build_identity_depends_on_content_only() {
    let base = sample();
    let id = base.manifest(TEST_CHUNKING).build_id();
    assert_eq!(id, base.manifest(ChunkingParams::DEFAULT).build_id());
    assert_ne!(id, base.clone().file("readme.txt", "hellO").manifest(TEST_CHUNKING).build_id());
    assert_ne!(id, base.clone().without("readme.txt").file("Readme.txt", "hello").manifest(TEST_CHUNKING).build_id());
    assert_eq!(id, base.clone().without("Saved/Empty/").manifest(TEST_CHUNKING).build_id());
    let mut read_only = base.manifest(TEST_CHUNKING);
    read_only.files.iter_mut().for_each(|f| f.attributes = FileAttributes::READ_ONLY);
    assert_eq!(id, read_only.build_id());
}

/// Pins the on-disk identity. If this changes, every stored BuildId is invalid
/// and the domain string and format version must be bumped.
#[test]
fn build_identity_is_stable_across_releases() {
    let id = Tree::new().file("a", "b").manifest(ChunkingParams::DEFAULT).build_id();
    assert_matches_golden(&id.to_string());
}

fn assert_matches_golden(actual: &str) {
    assert_eq!(actual, include_str!("golden_build_id.txt").trim());
}

#[test]
fn every_corrupted_byte_is_detected() {
    let bytes = encode_manifest(&Tree::new().file("a/b", random_bytes(3, 9000)).manifest(TEST_CHUNKING)).unwrap();
    for at in 0..bytes.len() {
        let mut broken = bytes.clone();
        broken[at] ^= 0x40;
        assert!(decode_manifest(&broken).is_err(), "flip at {at} was accepted");
        assert!(decode_manifest(&bytes[..at]).is_err(), "truncation at {at} was accepted");
    }
    let mut longer = bytes;
    longer.push(0);
    assert!(decode_manifest(&longer).is_err());
}

#[test]
fn ambiguous_trees_are_rejected() {
    let entry = |path: &str| FileEntry {
        path: RelPath::parse(path).unwrap(),
        size: 0,
        hash: ContentHash::of(b""),
        attributes: FileAttributes::default(),
        chunks: vec![],
    };
    let build = |paths: &[&str]| Manifest::new(TEST_CHUNKING, paths.iter().map(|p| entry(p)).collect(), vec![]);
    assert!(build(&["a", "b/c"]).is_ok());
    assert!(build(&["a", "A"]).is_err());
    assert!(build(&["a", "a"]).is_err());
    assert!(build(&["a", "a/b"]).is_err());
    assert!(build(&["dir/a", "DIR/b"]).is_err());
    let mut lying = entry("x");
    lying.size = 5;
    assert!(Manifest::new(TEST_CHUNKING, vec![lying], vec![]).is_err());
}

#[test]
fn plans_are_checked_against_both_manifests() {
    let old = Tree::new().file("keep", "k").file("gone", "g").manifest(TEST_CHUNKING);
    let new = Tree::new().file("keep", "k").file("new", "hello").manifest(TEST_CHUNKING);
    let chunk = new.file(&"new".parse().unwrap()).unwrap().chunks[0];
    let good = UpdatePlan {
        base: old.build_id(),
        target: new.build_id(),
        files: vec![FilePlan::Assemble {
            path: "new".parse().unwrap(),
            segments: vec![Segment::Blob(BlobRef { hash: chunk.hash, len: chunk.len })],
        }],
        removals: vec![Removal { path: "gone".parse().unwrap(), expected: ContentHash::of(b"g") }],
        stats: PlanStats::default(),
    };
    good.validate(&old, &new).unwrap();
    assert!(good.validate(&new, &old).is_err());

    let mut missing_file = good.clone();
    missing_file.files.clear();
    assert!(missing_file.validate(&old, &new).is_err());

    let mut extra_removal = good.clone();
    extra_removal.removals.push(Removal { path: "keep".parse().unwrap(), expected: ContentHash::of(b"k") });
    assert!(extra_removal.validate(&old, &new).is_err());

    let mut out_of_bounds = good.clone();
    out_of_bounds.files = vec![FilePlan::Assemble {
        path: "new".parse().unwrap(),
        segments: vec![Segment::Local { source: "keep".parse().unwrap(), offset: u64::MAX, len: 5 }],
    }];
    assert!(out_of_bounds.validate(&old, &new).is_err());
}

#[test]
fn trees_survive_the_disk() {
    let tree = sample();
    assert_eq!(Tree::read_from(tree.materialize().path()), tree);
}
