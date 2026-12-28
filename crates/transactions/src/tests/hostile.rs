//! Journals that are well formed but lie.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;

use udm_core::testkit::Tree;
use udm_core::{
    BlobRef, ChunkRef, ContentHash, ErrorKind, FileAttributes, FilePlan, OpContext, RelPath, Segment, TransactionId,
};

use super::races::staged;
use super::{Case, Version};
use crate::env::Env;
use crate::journal::{Job, Original, Park, Record, WorkDir};
use crate::{interrupted, restore, resume};

fn path(text: &str) -> RelPath {
    RelPath::parse(text).unwrap()
}

fn original(name: &str, park: Park) -> Original<'static> {
    Original {
        path: path(name),
        expected: Some((ContentHash::of(b"keep me"), 7)),
        park,
        read_only: false,
        chunks: Cow::Borrowed(&[]),
        keep: Vec::new(),
    }
}

fn job(segments: Vec<Segment>, size: u64) -> Job<'static> {
    Job {
        plan: Cow::Owned(FilePlan::Assemble { path: path("new.bin"), segments }),
        size,
        hash: ContentHash::of(b""),
        attributes: FileAttributes::default(),
        moved: None,
    }
}

fn record(originals: Vec<Original<'static>>, jobs: Vec<Job<'static>>) -> Record<'static> {
    Record {
        id: TransactionId::new(),
        target: udm_core::BuildId([0; 32]),
        keeps_history: false,
        originals,
        jobs,
        displaced_dirs: Vec::new(),
        remove_dirs: Vec::new(),
        create_dirs: Vec::new(),
        sources: BTreeMap::new(),
    }
}

#[test]
fn impossible_journals_are_rejected_without_panicking() {
    let local = |offset, len| Segment::Local { source: path("keep.txt"), offset, len };
    let blob = |len| Segment::Blob(BlobRef { hash: ContentHash::of(b""), len });
    let chunk = ChunkRef { hash: ContentHash::of(b"x"), len: 7 };
    let mut unsorted = original("keep.txt", Park::Stash);
    (unsorted.chunks, unsorted.keep) = (Cow::Owned(vec![chunk]), vec![0, 0]);
    let mut beyond = original("keep.txt", Park::Stash);
    (beyond.chunks, beyond.keep) = (Cow::Owned(vec![chunk]), vec![1]);
    let mut short = original("keep.txt", Park::Stash);
    short.chunks = Cow::Owned(vec![ChunkRef { len: 3, ..chunk }]);
    let mut displaced = record(vec![], vec![]);
    displaced.displaced_dirs = vec![(path("a/b"), path("c"))];
    let mut stolen = job(vec![], 0);
    stolen.moved = Some(0);

    let records = [
        ("source range overflows", record(vec![], vec![job(vec![local(u64::MAX, 2)], 2)])),
        ("segments overflow", record(vec![], vec![job(vec![local(0, u64::MAX), local(0, 2)], 1)])),
        ("wrong total", record(vec![], vec![job(vec![local(0, 5)], 6)])),
        ("impossible size", record(vec![], vec![job(vec![local(0, u64::MAX)], u64::MAX)])),
        ("oversized block", record(vec![], vec![job(vec![blob(u32::MAX)], u32::MAX.into())])),
        ("copy elsewhere", record(vec![original("keep.txt", Park::Copy(path("sub/keep.txt")))], vec![])),
        ("staged nowhere", record(vec![original("keep.txt", Park::Staged(3))], vec![])),
        ("one-sided move", record(vec![original("keep.txt", Park::Stash)], vec![stolen])),
        ("unsorted history", record(vec![unsorted], vec![])),
        ("history out of range", record(vec![beyond], vec![])),
        ("chunks do not add up", record(vec![short], vec![])),
        ("folder moved elsewhere", displaced),
    ];
    for (what, record) in records {
        let dir = Tree::new().file("keep.txt", "keep me").materialize();
        WorkDir::lock(dir.path()).unwrap().create(&record, &Env::real()).unwrap();
        let blobs = udm_core::MemoryBlobs::new();
        let ctx = OpContext::detached();
        assert_eq!(interrupted(dir.path()).unwrap_err().kind(), ErrorKind::Malformed, "{what}");
        assert_eq!(resume(dir.path(), &blobs, None, &ctx).unwrap_err().kind(), ErrorKind::Malformed, "{what}");
        // Nothing was installed, so it can be thrown away.
        restore(dir.path(), &ctx).unwrap();
        assert!(interrupted(dir.path()).unwrap().is_none(), "{what}");
        assert_eq!(fs::read_to_string(dir.path().join("keep.txt")).unwrap(), "keep me");
    }
}

#[test]
fn a_journal_cannot_delete_what_it_does_not_describe() {
    let mut wrong = original("keep.txt", Park::Stash);
    wrong.expected = Some((ContentHash::of(b"other!!"), 7));
    let dir = Tree::new().file("keep.txt", "keep me").materialize();
    WorkDir::lock(dir.path()).unwrap().create(&record(vec![wrong], vec![]), &Env::real()).unwrap();
    let error = resume(dir.path(), &udm_core::MemoryBlobs::new(), None, &OpContext::detached()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SourceChanged);
    assert_eq!(fs::read_to_string(dir.path().join("keep.txt")).unwrap(), "keep me");
}

#[test]
fn half_written_journal_files_are_ignored() {
    let case =
        Case::new(Version::of(Tree::new().file("a", "old")), Version::of(Tree::new().file("a", "new")), Tree::new());
    let dir = case.folder();
    let tx = dir.path().join(".udm/tx").join(TransactionId::new().to_string());
    fs::create_dir_all(&tx).unwrap();
    fs::write(tx.join("record.tmp"), "UDMTXREC").unwrap();
    assert!(interrupted(dir.path()).unwrap().is_none());
    case.apply(dir.path()).unwrap();
    case.assert_new(dir.path(), "applied");
}

#[test]
fn a_link_among_the_work_folders_is_refused() {
    let case = Case::new(
        Version::of(Tree::new().file("a", "old")),
        Version::of(Tree::new().file("a", "new").file("b", "added")),
        Tree::new(),
    );
    for folder in ["new/0", "old/0", "new"] {
        let dir = staged(&case);
        let outside = Tree::new().file("0", "theirs").file("1", "theirs").materialize();
        let tx = fs::read_dir(dir.path().join(".udm/tx")).unwrap().next().unwrap().unwrap().path();
        // The command takes no forward slashes.
        let link: std::path::PathBuf = tx.join(folder).components().collect();
        fs::remove_dir_all(&link).unwrap();
        let made =
            std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(outside.path()).output();
        assert!(made.unwrap().status.success());
        let ctx = OpContext::detached();
        assert_eq!(interrupted(dir.path()).unwrap_err().kind(), ErrorKind::UnsafePath, "{folder}");
        assert_eq!(resume(dir.path(), &case.blobs, None, &ctx).unwrap_err().kind(), ErrorKind::UnsafePath);
        assert_eq!(restore(dir.path(), &ctx).unwrap_err().kind(), ErrorKind::UnsafePath);
        fs::remove_dir(&link).unwrap();
        case.assert_old(dir.path(), "refused");
        assert_eq!(Tree::read_from(outside.path()), Tree::new().file("0", "theirs").file("1", "theirs"));
    }
}
