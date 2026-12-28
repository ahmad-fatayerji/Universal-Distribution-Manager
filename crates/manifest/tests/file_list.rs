use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use proptest::prelude::*;
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::version::{MetadataSource, VersionFact};
use udm_core::{BuildId, Confidence, ContentHash, ErrorKind, Manifest, VersionClaim};
use udm_manifest::file_list::{self, FileList};

fn manifest() -> Manifest {
    Tree::new().file("a", random_bytes(1, 100_000)).file("b/c", "c").dir("d").manifest(TEST_CHUNKING)
}

fn claim(build: BuildId, confidence: Confidence) -> VersionClaim {
    VersionClaim {
        build,
        fact: VersionFact::Number("1.2".into()),
        source: MetadataSource::Release,
        confidence,
        contributor: None,
        recorded_unix: 5,
    }
}

fn written(dir: &Path) -> (Vec<u8>, Manifest) {
    let manifest = manifest();
    let path = dir.join("list.udmlist");
    let sections = BTreeMap::from([("signatures".to_owned(), vec![7u8; 10_000])]);
    let claims = [claim(manifest.build_id(), Confidence::Official)];
    file_list::write(&path, &manifest, &claims, &sections).unwrap();
    (fs::read(path).unwrap(), manifest)
}

fn read_bytes(dir: &Path, bytes: &[u8]) -> udm_core::Result<FileList> {
    let path = dir.join("input.udmlist");
    fs::write(&path, bytes).unwrap();
    file_list::read(&path)
}

#[test]
fn round_trips_and_never_grants_official_status() {
    let dir = tempfile::tempdir().unwrap();
    let (bytes, manifest) = written(dir.path());
    let list = read_bytes(dir.path(), &bytes).unwrap();
    assert_eq!(list.manifest, manifest);
    assert_eq!(list.claims, [claim(manifest.build_id(), Confidence::UserConfirmed)]);
    assert_eq!(list.sections["signatures"], vec![7u8; 10_000]);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2, "no temporary file is left");

    // Writing over an existing list replaces it.
    file_list::write(&dir.path().join("list.udmlist"), &manifest, &[], &BTreeMap::new()).unwrap();
    assert!(file_list::read(&dir.path().join("list.udmlist")).unwrap().claims.is_empty());
}

#[test]
fn refuses_to_write_what_it_would_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x");
    let manifest = manifest();
    let wrong = [claim(BuildId([1; 32]), Confidence::Estimate)];
    assert!(file_list::write(&path, &manifest, &wrong, &BTreeMap::new()).is_err());
    for id in ["manifest", "", "Upper", &"x".repeat(33)] {
        let sections = BTreeMap::from([(id.to_owned(), vec![])]);
        assert!(file_list::write(&path, &manifest, &[], &sections).is_err(), "{id:?}");
    }
    // Never touched, so this takes no real memory.
    let half = || vec![0u8; 600 * 1024 * 1024];
    let sections = BTreeMap::from([("a".to_owned(), half()), ("b".to_owned(), half())]);
    let error = file_list::write(&path, &manifest, &[], &sections).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    assert!(!path.exists());
}

/// Builds a file with one section, declaring whatever the test wants.
fn forged(id: &str, raw_len: u64, content: &[u8]) -> Vec<u8> {
    forged_parts(&[(id, raw_len, content)])
}

fn forged_parts(parts: &[(&str, u64, &[u8])]) -> Vec<u8> {
    let mut stored = Vec::new();
    let mut table = Vec::new();
    for (id, raw_len, content) in parts {
        let packed = zstd::encode_all(*content, 3).unwrap();
        table.push((*id, *raw_len, packed.len() as u64, ContentHash::of(content)));
        stored.extend(packed);
    }
    let header = postcard::to_stdvec(&table).unwrap();
    let mut out = b"UDMLIST\0\x01\x00".to_vec();
    out.extend((header.len() as u32).to_le_bytes());
    out.extend(&header);
    out.extend(ContentHash::of(&header).0);
    out.extend(stored);
    out
}

#[test]
fn hostile_files_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let kind = |bytes: &[u8]| read_bytes(dir.path(), bytes).unwrap_err().kind();
    assert_eq!(kind(b""), ErrorKind::Malformed);
    assert_eq!(kind(&random_bytes(1, 500)), ErrorKind::Malformed);
    let (good, _) = written(dir.path());
    for len in (0..good.len()).step_by(61) {
        assert!(read_bytes(dir.path(), &good[..len]).is_err(), "truncated to {len}");
    }
    let mut longer = good.clone();
    longer.push(0);
    assert_eq!(kind(&longer), ErrorKind::Malformed);
    let mut newer = good.clone();
    newer[8] = 9;
    assert_eq!(kind(&newer), ErrorKind::Unsupported);
    let mut huge_header = good.clone();
    huge_header[10..14].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(kind(&huge_header), ErrorKind::LimitExceeded);

    // Expands far beyond what it declares.
    let bomb = vec![0u8; 8 * 1024 * 1024];
    assert_eq!(kind(&forged("manifest", 100, &bomb)), ErrorKind::Malformed);
    // Declares an absurd size.
    assert_eq!(kind(&forged("manifest", u64::MAX, b"x")), ErrorKind::LimitExceeded);
    assert_eq!(kind(&forged("other", 1 << 40, b"x")), ErrorKind::LimitExceeded);
    // Each part is allowed, but together they would fill the memory.
    let half = 600 * 1024 * 1024;
    assert_eq!(kind(&forged_parts(&[("a", half, b"x"), ("b", half, b"x")])), ErrorKind::LimitExceeded);
    assert_eq!(kind(&forged_parts(&[("a", 1, b"x"), ("a", 1, b"x")])), ErrorKind::Malformed);
    // Well formed container without the required parts.
    assert_eq!(kind(&forged("other", 1, b"x")), ErrorKind::Malformed);
    assert_eq!(kind(&forged("manifest", 1, b"x")), ErrorKind::Malformed);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]
    #[test]
    fn damage_never_yields_a_different_list(at in any::<prop::sample::Index>(), bit in 0u8..8) {
        let dir = tempfile::tempdir().unwrap();
        let (mut bytes, manifest) = written(dir.path());
        let at = at.index(bytes.len());
        bytes[at] ^= 1 << bit;
        if let Ok(list) = read_bytes(dir.path(), &bytes) {
            prop_assert_eq!(list.manifest, manifest);
        }
    }
}

#[test]
fn summary_is_readable_json() {
    let manifest = manifest();
    let summary: serde_json::Value = serde_json::from_str(&file_list::summary_json(&manifest)).unwrap();
    assert_eq!(summary["files"], 2);
    assert_eq!(summary["total_bytes"], 100_001);
    assert_eq!(summary["build_id"], manifest.build_id().to_string());
    assert_eq!(summary["entries"][1]["path"], "b/c");
}
