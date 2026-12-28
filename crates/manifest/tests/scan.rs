mod support;

use std::fs::{self, File};
use std::os::windows::fs::OpenOptionsExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use proptest::prelude::*;
use support::{junction, scan_all, scan_scoped};
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{CancelToken, ErrorKind, OpContext, Phase, Progress, RelPath, TrackedScope};
use udm_manifest::{ScanOptions, check, scan};

fn sample() -> Tree {
    Tree::new()
        .file("readme.txt", "hello")
        .file("empty", "")
        .file("data/big.bin", random_bytes(1, 3 * 1024 * 1024))
        .file("data/copy.bin", random_bytes(1, 3 * 1024 * 1024))
        .file("data/deep/er/x", random_bytes(2, 9000))
        // Sorts between "data" and "data/…" by bytes, unlike in a listing.
        .file("data-old", random_bytes(3, 100))
        .dir("saves")
        .dir("data/nothing/here")
}

fn paths(paths: &[RelPath]) -> Vec<&str> {
    paths.iter().map(RelPath::as_str).collect()
}

#[test]
fn matches_the_naive_scanner() {
    // One file large enough to take the parallel path.
    let tree = sample().file("huge.pak", random_bytes(9, 40 * 1024 * 1024));
    let dir = tree.materialize();
    let result = scan_all(dir.path());
    let expected = tree.manifest(TEST_CHUNKING);
    assert_eq!(result.manifest, expected);
    assert_eq!(result.stats.files, expected.files.len() as u64);
    assert_eq!(result.stats.read_bytes, expected.total_size());
    assert!(result.unsupported.is_empty());
}

#[test]
fn identity_ignores_location_times_attributes_and_excluded_files() {
    let tree = sample();
    let (a, b) = (tree.materialize(), tree.materialize());
    let b_nested = b.path().join("somewhere else/entirely");
    tree.write_to(&b_nested);
    let id = scan_all(a.path()).manifest.build_id();
    assert_eq!(scan_all(&b_nested).manifest.build_id(), id);

    let file = File::options().write(true).open(a.path().join("readme.txt")).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000)).unwrap();
    drop(file);
    let mut permissions = fs::metadata(a.path().join("data-old")).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(a.path().join("data-old"), permissions.clone()).unwrap();
    let changed = scan_all(a.path()).manifest;
    assert_eq!(changed.build_id(), id);
    assert!(changed.file(&RelPath::parse("data-old").unwrap()).unwrap().attributes.is_read_only());

    Tree::new()
        .file("run.log", "noise")
        .file("data/Saved/Logs/a.txt", "noise")
        .file("data/Saved/Logs/more/b.txt", "noise")
        .file(".udm/journal", "work")
        .write_to(a.path());
    let scope = TrackedScope { only: None, exclude: vec!["**/*.log".into(), "**/Saved/Logs".into()] };
    let result = scan_scoped(a.path(), &scope, None).unwrap();
    assert_eq!(result.excluded_files, 3);
    assert_eq!(paths(&result.excluded_examples), ["data/Saved/Logs/a.txt", "data/Saved/Logs/more/b.txt", "run.log"]);
    // "data/Saved" holds only the excluded folder, so it is an empty folder.
    assert_eq!(result.manifest.build_id(), id);
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(a.path().join("data-old"), permissions).unwrap();
}

#[test]
fn a_scope_naming_files_looks_at_nothing_else() {
    let dir = Tree::new().file("game.exe", "x").file("other.bin", "y").file("sub/z", "z").materialize();
    let only = ["game.exe", "gone.txt", "sub"].map(|p| RelPath::parse(p).unwrap()).to_vec();
    let result = scan_scoped(dir.path(), &TrackedScope { only: Some(only), exclude: vec![] }, None).unwrap();
    assert_eq!(result.manifest, Tree::new().file("game.exe", "x").manifest(TEST_CHUNKING));
    assert_eq!(result.unsupported.len(), 1, "a folder cannot be a tracked file");
}

#[test]
fn links_are_reported_and_not_followed() {
    let outside = Tree::new().file("secret", "secret").materialize();
    let dir = Tree::new().file("a", "a").file("sub/b", "b").file("z", "z").materialize();
    junction(&dir.path().join("sub").join("escape"), outside.path());
    let result = scan_all(dir.path());
    let found: Vec<_> = result.manifest.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(found, ["a", "sub/b", "z"]);
    assert_eq!(result.unsupported.len(), 1);
    assert_eq!(result.unsupported[0].0, "sub/escape");
    assert!(result.unsupported[0].1.contains("link"));

    // A root that is itself reached through a junction is the user's choice.
    let elsewhere = tempfile::tempdir().unwrap();
    let link = elsewhere.path().join("library");
    junction(&link, dir.path());
    assert_eq!(scan_all(&link).manifest, result.manifest);
}

#[test]
fn names_that_cannot_be_tracked_are_reported() {
    let dir = Tree::new().file("ok", "ok").materialize();
    // Composed and decomposed forms of the same letter: two files on NTFS.
    fs::write(dir.path().join("caf\u{e9}"), "1").unwrap();
    fs::write(dir.path().join("cafe\u{301}"), "2").unwrap();
    // A trailing dot can only be created by bypassing name normalisation.
    let real = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir(real.join("odd.")).unwrap();
    fs::write(real.join("odd.").join("inside"), "x").unwrap();

    let result = scan_all(dir.path());
    assert_eq!(result.manifest.files.len(), 2);
    let reported: Vec<_> = result.unsupported.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(reported, ["caf\u{e9}", "odd."], "{:?}", result.unsupported);
    fs::remove_dir_all(real.join("odd.")).unwrap();
}

/// Runs `action` from inside a scan, when progress satisfies `when`.
fn scan_while(
    root: &std::path::Path,
    when: impl Fn(&Progress) -> bool + Send + Sync + 'static,
    action: impl Fn(usize) + Send + Sync + 'static,
) -> udm_core::Result<udm_manifest::ScanResult> {
    let times = AtomicUsize::new(0);
    let sink = move |progress: Progress| {
        if when(&progress) {
            action(times.fetch_add(1, Ordering::SeqCst));
        }
    };
    let scope = TrackedScope::everything().compile().unwrap();
    let options = ScanOptions { scope: &scope, chunking: TEST_CHUNKING, cache: None };
    scan(root, &options, &OpContext::new(Arc::new(sink), CancelToken::new()))
}

fn read_step(progress: &Progress) -> bool {
    progress.phase == Phase::Scanning && progress.done_bytes > 0 && progress.done_items == 0
}

#[test]
fn a_file_changed_once_while_being_read_is_read_again() {
    let dir = Tree::new().file("a", random_bytes(1, 100_000)).materialize();
    let target = dir.path().join("a");
    let result = scan_while(dir.path(), read_step, move |n| {
        if n == 0 {
            fs::write(&target, random_bytes(2, 120_000)).unwrap();
        }
    })
    .unwrap();
    assert_eq!(result.manifest, Tree::new().file("a", random_bytes(2, 120_000)).manifest(TEST_CHUNKING));
}

#[test]
fn progress_does_not_count_a_repeated_read_twice() {
    for size in [100_000, 9 * 1024 * 1024] {
        let dir = Tree::new().file("a", random_bytes(1, size)).materialize();
        let target = dir.path().join("a");
        let changed = AtomicUsize::new(0);
        let last = Arc::new(std::sync::Mutex::new(None));
        let seen = last.clone();
        let sink = move |progress: Progress| {
            if read_step(&progress) && changed.fetch_add(1, Ordering::SeqCst) == 0 {
                fs::write(&target, random_bytes(2, size)).unwrap();
            }
            if progress.phase == Phase::Scanning && progress.done_items == 1 {
                *seen.lock().unwrap() = Some(progress);
            }
        };
        let scope = TrackedScope::everything().compile().unwrap();
        let options = ScanOptions { scope: &scope, chunking: TEST_CHUNKING, cache: None };
        scan(dir.path(), &options, &OpContext::new(Arc::new(sink), CancelToken::new())).unwrap();
        let last = last.lock().unwrap().take().unwrap();
        assert_eq!((last.done_bytes, last.total_bytes), (size as u64, Some(size as u64)));
    }
}

#[test]
fn a_file_that_keeps_changing_fails_the_scan() {
    let dir = Tree::new().file("busy.bin", random_bytes(1, 100_000)).materialize();
    let target = dir.path().join("busy.bin");
    let error = scan_while(dir.path(), read_step, move |n| fs::write(&target, random_bytes(n as u64, 90_000)).unwrap())
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SourceChanged);
    assert!(error.to_string().contains("busy.bin"), "{error}");
}

#[test]
fn changes_elsewhere_during_the_scan_fail_it() {
    type Change = fn(&std::path::Path);
    let changes: [(&str, Change); 4] = [
        ("a file already read is rewritten", |r| fs::write(r.join("a"), "other").unwrap()),
        ("a file is added", |r| fs::write(r.join("new"), "new").unwrap()),
        ("a file is removed", |r| fs::remove_file(r.join("a")).unwrap()),
        ("a folder is added", |r| fs::create_dir(r.join("folder")).unwrap()),
    ];
    for (name, change) in changes {
        let dir = Tree::new().file("a", "first").file("b", "second").materialize();
        let root = dir.path().to_owned();
        // Verification starts after every file has been read.
        let result = scan_while(
            dir.path(),
            |p| p.phase == Phase::Scanning && p.done_items == 2,
            move |n| {
                if n == 0 {
                    change(&root);
                }
            },
        );
        assert_eq!(result.err().map(|e| e.kind()), Some(ErrorKind::SourceChanged), "{name}");
    }
}

#[test]
fn a_writer_that_keeps_the_file_open_is_noticed() {
    use std::os::windows::fs::FileExt;
    // The second one keeps the size, and comes right after the file was written.
    for (at, text) in [(5, " and more"), (0, "FIRST")] {
        let dir = Tree::new().file("a", "first").file("b", "second").materialize();
        let writer = File::options().write(true).open(dir.path().join("a")).unwrap();
        let result = scan_while(
            dir.path(),
            |p| p.phase == Phase::Scanning && p.done_items == 2,
            move |n| {
                if n == 0 {
                    writer.seek_write(text.as_bytes(), at).unwrap();
                }
            },
        );
        assert_eq!(result.err().map(|e| e.kind()), Some(ErrorKind::SourceChanged), "{text}");
    }
}

#[test]
fn a_file_that_stays_locked_is_named() {
    let tree = Tree::new().file("a", "a").file("locked.sav", "b");
    let dir = tree.materialize();
    let _lock = File::options().read(true).share_mode(0).open(dir.path().join("locked.sav")).unwrap();
    let scope = TrackedScope::everything().compile().unwrap();
    let scanned = scan_scoped(dir.path(), &TrackedScope::everything(), None).unwrap_err();
    let checked = check(dir.path(), &tree.manifest(TEST_CHUNKING), &scope, &OpContext::detached()).unwrap_err();
    for error in [scanned, checked] {
        assert_eq!(error.kind(), ErrorKind::FileInUse);
        assert!(error.to_string().contains("locked.sav"), "{error}");
    }
}

#[test]
fn a_folder_that_cannot_be_listed_is_reported() {
    let dir = Tree::new().file("a", "a").file("private/b", "b").materialize();
    let private = dir.path().join("private");
    let everyone = |arguments: [&str; 2]| {
        let output = std::process::Command::new("icacls").arg(&private).args(arguments).output().unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    everyone(["/deny", "*S-1-1-0:(RD)"]);
    let result = scan_scoped(dir.path(), &TrackedScope::everything(), None);
    everyone(["/remove:d", "*S-1-1-0"]);
    let result = result.unwrap();
    assert_eq!(result.manifest, Tree::new().file("a", "a").manifest(TEST_CHUNKING), "not known to be empty");
    assert_eq!(result.unsupported.len(), 1);
    assert_eq!(result.unsupported[0].0, "private");
    assert!(result.unsupported[0].1.contains("could not be read"));
}

#[test]
fn progress_ends_at_the_totals() {
    let tree = sample();
    let dir = tree.materialize();
    let total = tree.manifest(TEST_CHUNKING).total_size();
    let reached = Arc::new(AtomicUsize::new(0));
    let seen = reached.clone();
    let complete = move |p: &Progress| {
        p.done_bytes == total && p.total_bytes == Some(total) && Some(p.done_items) == p.total_items
    };
    scan_while(dir.path(), complete, move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
    })
    .unwrap();
    // Once when everything is read, once when everything is verified.
    assert_eq!(reached.load(Ordering::SeqCst), 2);
}

#[test]
fn cancelling_stops_the_scan_and_the_check() {
    let tree = Tree::new().file("big", random_bytes(1, 40 * 1024 * 1024)).file("small", "x");
    let dir = tree.materialize();
    let cancel = CancelToken::new();
    let token = cancel.clone();
    let ctx = OpContext::new(
        Arc::new(move |p: Progress| {
            if p.done_bytes > 0 {
                token.cancel();
            }
        }),
        cancel,
    );
    let scope = TrackedScope::everything().compile().unwrap();
    let options = ScanOptions { scope: &scope, chunking: TEST_CHUNKING, cache: None };
    assert!(scan(dir.path(), &options, &ctx).unwrap_err().is_cancelled());
    assert!(check(dir.path(), &tree.manifest(TEST_CHUNKING), &scope, &ctx).unwrap_err().is_cancelled());
}

#[test]
fn check_reports_modified_missing_and_extra_files() {
    let tree = sample().file("Case.txt", "c").file("swapped", "file").file("run.log", "tracked before exclusion");
    let dir = tree.materialize();
    let manifest = tree.manifest(TEST_CHUNKING);
    let scope = TrackedScope { only: None, exclude: vec!["*.log".into()] }.compile().unwrap();
    let ctx = OpContext::detached();
    let clean = check(dir.path(), &manifest, &scope, &ctx).unwrap();
    assert!(clean.is_intact() && clean.extra.is_empty(), "{clean:?}");
    assert_eq!(clean.checked_bytes, manifest.total_size());

    let root = dir.path();
    // Same size, so only reading the content can tell.
    fs::write(root.join("data/big.bin"), random_bytes(7, 3 * 1024 * 1024)).unwrap();
    fs::write(root.join("data-old"), "shorter").unwrap();
    fs::remove_file(root.join("readme.txt")).unwrap();
    fs::remove_file(root.join("swapped")).unwrap();
    fs::create_dir(root.join("swapped")).unwrap();
    fs::rename(root.join("Case.txt"), root.join("case.txt")).unwrap();
    fs::write(root.join("new.txt"), "n").unwrap();
    fs::write(root.join("new.log"), "n").unwrap();
    let result = check(root, &manifest, &scope, &ctx).unwrap();
    assert_eq!(paths(&result.modified), ["data-old", "data/big.bin"]);
    assert_eq!(paths(&result.missing), ["readme.txt", "swapped"]);
    assert_eq!(paths(&result.extra), ["new.txt"]);
    assert!(!result.is_intact());
}

fn name() -> impl Strategy<Value = String> {
    "[a-c]{1,2}(\\.x)?"
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]
    #[test]
    fn random_trees_match_the_naive_scanner(
        entries in prop::collection::btree_map(
            prop::collection::vec(name(), 1..4).prop_map(|p| p.join("/")),
            (any::<u64>(), prop_oneof![Just(0usize), 1usize..100, 1000usize..80_000]),
            0..12,
        )
    ) {
        let mut tree = Tree::new();
        for (path, (seed, len)) in &entries {
            // A name cannot be both a file and a folder.
            let prefix = format!("{path}/");
            if !entries.keys().any(|other| other.starts_with(&prefix)) {
                tree.0.insert(path.clone(), random_bytes(*seed, *len));
            }
        }
        let dir = tree.materialize();
        prop_assert_eq!(scan_all(dir.path()).manifest, tree.manifest(TEST_CHUNKING));
    }
}
