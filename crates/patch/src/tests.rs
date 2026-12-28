//! Files that are wrong on purpose but carry correct checksums, as a hostile
//! sender would make them.

use std::fs;

use udm_core::codec::encode_framed;
use udm_core::{BlobRef, ContentHash, ErrorKind};
use udm_delta::{Effort, compress};

use crate::addon::PackageFile;
use crate::container::Opened;
use crate::layout::{ADDON_MAGIC, BlockRecord, PRELUDE_BYTES, Prelude, Table};

/// A container with the given payload, table and claimed metadata length.
fn forged(payload: &[u8], meta: &[u8], raw_len: u64, features: u32) -> Vec<u8> {
    let prelude = Prelude {
        features,
        meta_offset: (PRELUDE_BYTES + payload.len()) as u64,
        meta_len: meta.len() as u64,
        meta_raw_len: raw_len,
        meta_hash: ContentHash::of(meta),
    };
    [&prelude.encode(ADDON_MAGIC)[..], payload, meta].concat()
}

fn open(bytes: &[u8]) -> udm_core::Result<Opened> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f");
    fs::write(&path, bytes).unwrap();
    Opened::open(&path, ADDON_MAGIC)
}

fn kind_of(bytes: &[u8]) -> ErrorKind {
    open(bytes).err().expect("refused").kind()
}

#[test]
fn claims_about_the_metadata_are_bounded_before_allocating() {
    assert_eq!(kind_of(&forged(&[], b"tiny", u64::MAX, 1)), ErrorKind::LimitExceeded);
    assert_eq!(kind_of(&forged(&[], b"tiny", 1 << 30, 1)), ErrorKind::LimitExceeded);
    // A megabyte cannot make the reader set aside gigabytes.
    assert_eq!(kind_of(&forged(&[], &vec![0; 1 << 20], 17 << 20, 1)), ErrorKind::LimitExceeded);
    assert_eq!(kind_of(&forged(&[], b"not zstd", 1000, 1)), ErrorKind::Malformed);
    let bomb = compress::compress(&vec![0; 1 << 20], Effort::Fast).unwrap().unwrap();
    assert_eq!(kind_of(&forged(&[], &bomb, 100, 1)), ErrorKind::Malformed);
    assert_eq!(kind_of(&forged(&[], b"x", 1, 1 << 9)), ErrorKind::Unsupported);
}

#[test]
fn wrong_metadata_records_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f");
    for meta in [b"rubbish".to_vec(), encode_framed(*b"UDMAMETA", 1, &(u64::MAX, u64::MAX)).unwrap()] {
        fs::write(&path, forged(&[], &meta, meta.len() as u64, 0)).unwrap();
        assert!(PackageFile::open(&path).is_err());
    }
}

#[test]
fn impossible_tables_are_refused() {
    let payload = [7u8; 100];
    let hash = ContentHash::of(&payload);
    let blob = |len| BlobRef { hash, len };
    let block = |stored_len, raw_len, blobs| BlockRecord { stored_len, raw_len, blobs, hash };
    let good = forged(&payload, b"", 0, 0);
    let index = |blocks: Vec<BlockRecord>, blobs: Vec<BlobRef>| {
        let opened = open(&good).unwrap();
        Table { blocks, blobs }.index(&opened.prelude).map(|_| ())
    };
    index(vec![block(100, 100, 1)], vec![blob(100)]).unwrap();
    let cases = [
        ("expands beyond reason", vec![block(100, 200 << 20, 1)], vec![blob(200 << 20)]),
        ("larger than any blob", vec![block(100, u32::MAX, 1)], vec![blob(u32::MAX)]),
        ("shrinks", vec![block(100, 99, 1)], vec![blob(99)]),
        ("beyond the payload", vec![block(101, 101, 1)], vec![blob(101)]),
        ("payload left over", vec![block(99, 99, 1)], vec![blob(99)]),
        ("blob past its block", vec![block(100, 100, 1)], vec![blob(101)]),
        ("block not filled", vec![block(100, 100, 1)], vec![blob(99)]),
        ("more blobs than listed", vec![block(100, 100, 2)], vec![blob(100)]),
        ("unused blobs", vec![block(100, 100, 1)], vec![blob(100), blob(1)]),
        ("duplicate", vec![block(100, 100, 2)], vec![blob(50), blob(50)]),
        ("empty block", vec![block(100, 100, 0)], vec![blob(100)]),
    ];
    for (name, blocks, blobs) in cases {
        assert!(index(blocks, blobs).is_err(), "{name}");
    }
}
