mod support;

use std::fs::{self, File};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use support::scan_scoped;
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{CancelToken, ChunkingParams, Error, ErrorKind, OpContext, Progress, RelPath, TrackedScope};
use udm_manifest::{
    CacheEntry, ScanCache, ScanOptions, ScanRecord, ScanResult, SqliteScanCache, looks_unchanged, scan,
};
use udm_platform::FileStamp;

/// Longer than the window in which timestamps are not trusted.
fn settle() {
    std::thread::sleep(Duration::from_millis(2100));
}

fn tree() -> Tree {
    Tree::new()
        .file("a", random_bytes(1, 50_000))
        .file("sub/b", random_bytes(2, 70_000))
        .file("sub/run.log", "log")
        .file("Saved/Logs/x", "x")
}

fn scope() -> TrackedScope {
    TrackedScope { only: None, exclude: vec!["**/*.log".into(), "Saved/Logs".into()] }
}

fn cached(root: &Path, cache: &SqliteScanCache) -> ScanResult {
    scan_scoped(root, &scope(), Some(cache)).unwrap()
}

fn open(dir: &Path) -> SqliteScanCache {
    SqliteScanCache::open(&dir.join("cache.db")).unwrap()
}

#[test]
fn unchanged_files_are_not_read_again_and_edits_are_noticed() {
    let dir = tree().materialize();
    let home = tempfile::tempdir().unwrap();
    let cache = open(home.path());

    // Just written: read, but not remembered.
    assert_eq!(cached(dir.path(), &cache).stats.read_files, 2);
    assert_eq!(cached(dir.path(), &cache).stats.read_files, 2);
    settle();
    let first = cached(dir.path(), &cache);
    let second = cached(dir.path(), &cache);
    assert_eq!(second.stats.read_files, 0);
    assert_eq!(second.manifest, first.manifest);
    assert_eq!(second.manifest, scan_scoped(dir.path(), &scope(), None).unwrap().manifest);
    drop(cache);
    assert_eq!(cached(dir.path(), &open(home.path())).stats.read_files, 0, "it persists");

    // Same size and the old modification time put back.
    let cache = open(home.path());
    let path = dir.path().join("a");
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    fs::write(&path, random_bytes(3, 50_000)).unwrap();
    File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    let edited = cached(dir.path(), &cache);
    assert_eq!(edited.stats.read_files, 1);
    assert_ne!(edited.manifest.build_id(), first.manifest.build_id());

    // Other chunk sizes need other chunks.
    let compiled = scope().compile().unwrap();
    let other = ScanOptions { scope: &compiled, chunking: ChunkingParams::DEFAULT, cache: Some(&cache) };
    assert_eq!(scan(dir.path(), &other, &OpContext::detached()).unwrap().stats.read_files, 2);
}

#[test]
fn looks_unchanged_from_metadata_alone() {
    let dir = tree().materialize();
    let home = tempfile::tempdir().unwrap();
    let cache = open(home.path());
    settle();
    let manifest = cached(dir.path(), &cache).manifest;
    let looks = || looks_unchanged(dir.path(), &manifest, &cache).unwrap();
    assert!(looks());
    fs::write(dir.path().join("Saved/Logs/later"), "ignored folder").unwrap();
    assert!(looks());
    fs::write(dir.path().join("new"), "new").unwrap();
    assert!(!looks());
    fs::remove_file(dir.path().join("new")).unwrap();
    assert!(looks());
    fs::write(dir.path().join("sub/b"), random_bytes(2, 70_000)).unwrap();
    assert!(!looks(), "rewritten, even with equal content");
    fs::remove_file(dir.path().join("sub/b")).unwrap();
    assert!(!looks());

    let unknown = tempfile::tempdir().unwrap();
    assert!(!looks_unchanged(unknown.path(), &manifest, &cache).unwrap());
}

#[test]
fn looks_unchanged_for_named_files() {
    let dir = Tree::new().file("game.exe", "x").file("unrelated", "y").materialize();
    let home = tempfile::tempdir().unwrap();
    let cache = open(home.path());
    let only = ["game.exe", "patch.dll"].map(|p| RelPath::parse(p).unwrap()).to_vec();
    settle();
    let manifest =
        scan_scoped(dir.path(), &TrackedScope { only: Some(only), exclude: vec![] }, Some(&cache)).unwrap().manifest;
    fs::write(dir.path().join("another"), "z").unwrap();
    assert!(looks_unchanged(dir.path(), &manifest, &cache).unwrap());
    fs::write(dir.path().join("patch.dll"), "appeared").unwrap();
    assert!(!looks_unchanged(dir.path(), &manifest, &cache).unwrap());
}

#[test]
fn damaged_and_foreign_caches_are_replaced_and_bad_rows_ignored() {
    let dir = tree().materialize();
    let home = tempfile::tempdir().unwrap();
    let db = home.path().join("cache.db");
    settle();
    let expected = cached(dir.path(), &open(home.path())).manifest;

    let raw = || rusqlite::Connection::open(&db).unwrap();
    // A changed byte of the stored hash must not end up in a manifest. Neither
    // that nor a value of the wrong type may affect other rows.
    for damage in ["CAST(substr(data, 1, 60) || x'00' || substr(data, 62) AS BLOB)", "'text'"] {
        let changed = raw().execute(&format!("UPDATE files SET data = {damage} WHERE path = 'a'"), []).unwrap();
        assert_eq!(changed, 1);
        let again = cached(dir.path(), &open(home.path()));
        assert_eq!((again.stats.read_files, &again.manifest), (1, &expected));
    }

    raw().pragma_update(None, "user_version", 99).unwrap();
    assert_eq!(cached(dir.path(), &open(home.path())).stats.read_files, 2);

    for garbage in [b"not a database at all".to_vec(), random_bytes(5, 100_000)] {
        fs::write(&db, garbage).unwrap();
        let result = cached(dir.path(), &open(home.path()));
        assert_eq!((result.stats.read_files, &result.manifest), (2, &expected));
    }
}

#[test]
fn forgets_removed_files_and_folders() {
    let (one, two) = (tree().materialize(), tree().materialize());
    let home = tempfile::tempdir().unwrap();
    let cache = open(home.path());
    settle();
    cached(one.path(), &cache);
    cached(two.path(), &cache);
    let count = || -> i64 {
        rusqlite::Connection::open(home.path().join("cache.db"))
            .unwrap()
            .query_row("SELECT count(*) FROM files", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(count(), 4);
    fs::remove_file(one.path().join("a")).unwrap();
    cached(one.path(), &cache);
    assert_eq!(count(), 3);
    assert_eq!(cache.prune(&[two.path().to_owned()]).unwrap(), 1);
    assert_eq!(count(), 2);
    assert!(cache.record(one.path()).is_none());
    assert!(cache.record(two.path()).is_some());
    assert_eq!(cached(two.path(), &cache).stats.read_files, 0);
}

#[test]
fn a_scan_served_from_the_cache_still_notices_new_files() {
    let dir = tree().materialize();
    let home = tempfile::tempdir().unwrap();
    let cache = open(home.path());
    settle();
    cached(dir.path(), &cache);
    let new = dir.path().join("sub").join("new");
    let sink = move |progress: Progress| {
        // Reported once the content of every file is known.
        if progress.done_items > 0 {
            fs::write(&new, "new").unwrap();
        }
    };
    let scope = scope().compile().unwrap();
    let options = ScanOptions { scope: &scope, chunking: TEST_CHUNKING, cache: Some(&cache) };
    let result = scan(dir.path(), &options, &OpContext::new(Arc::new(sink), CancelToken::new()));
    assert_eq!(result.unwrap_err().kind(), ErrorKind::SourceChanged);
}

/// Fails at everything and counts the attempts.
#[derive(Default)]
struct BrokenCache(AtomicUsize);

impl ScanCache for BrokenCache {
    fn recall(
        &self,
        _: &Path,
        _: ChunkingParams,
        _: &[(&RelPath, FileStamp)],
        _: &mut dyn FnMut(usize, udm_manifest::Remembered),
    ) {
    }
    fn store(&self, _: &Path, _: ChunkingParams, _: &[CacheEntry]) -> udm_core::Result<()> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Err(Error::new(ErrorKind::Database, "broken"))
    }
    fn finish(&self, _: &Path, _: &[&RelPath], _: &ScanRecord) -> udm_core::Result<()> {
        Err(Error::new(ErrorKind::Database, "broken"))
    }
    fn record(&self, _: &Path) -> Option<ScanRecord> {
        None
    }
}

#[test]
fn a_broken_cache_does_not_fail_a_scan() {
    // Enough files for several batches.
    let tree = (0..9000).fold(Tree::new(), |tree, i| tree.file(&format!("{}/{i}", i % 50), "x"));
    let dir = tree.materialize();
    settle();
    let cache = BrokenCache::default();
    let result = scan_scoped(dir.path(), &TrackedScope::everything(), Some(&cache)).unwrap();
    assert_eq!(result.manifest, tree.manifest(TEST_CHUNKING));
    assert!(cache.0.into_inner() < 3, "it is not asked again and again");
    assert!(!looks_unchanged(dir.path(), &result.manifest, &BrokenCache::default()).unwrap());
}

#[test]
fn an_excluded_link_does_not_make_a_folder_look_changed() {
    let outside = Tree::new().file("x", "x").materialize();
    let dir = Tree::new().file("a", "a").file("logs/old", "x").materialize();
    support::junction(&dir.path().join("logs").join("latest"), outside.path());
    support::junction(&dir.path().join("latest"), outside.path());
    let home = tempfile::tempdir().unwrap();
    let cache = open(home.path());
    let scope = TrackedScope { only: None, exclude: vec!["latest".into(), "logs".into()] };
    settle();
    let result = scan_scoped(dir.path(), &scope, Some(&cache)).unwrap();
    assert!(result.unsupported.is_empty());
    assert!(looks_unchanged(dir.path(), &result.manifest, &cache).unwrap());
}
