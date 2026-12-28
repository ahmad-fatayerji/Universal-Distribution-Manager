//! Files large enough to be read, hashed and written by several threads. The
//! unit tests cover the same code with everything a thousand times smaller.

use std::fs;
use std::sync::{Arc, Mutex};

use udm_core::testkit::{Tree, random_bytes};
use udm_core::{CancelToken, ChunkingParams, MemoryBlobs, OpContext, Phase, Progress, TransactionId};
use udm_transactions::{Apply, ConflictPolicy, apply};

const MIB: usize = 1 << 20;

#[test]
fn large_files_are_rebuilt_and_kept() {
    let chunking = ChunkingParams::with_average(MIB as u32);
    let old = random_bytes(1, 41 * MIB + 12_345);
    let mut new = old.clone();
    // Changed in place, and shifted.
    new[5 * MIB..5 * MIB + 100].copy_from_slice(&random_bytes(2, 100));
    let inserted = 20 * MIB + 7;
    new.splice(inserted..inserted, random_bytes(3, 3 * MIB));
    let before = Tree::new().file("data.pak", old).file("gone.pak", random_bytes(4, 35 * MIB)).file("small", "same");
    let after = Tree::new().file("data.pak", new).file("small", "same");
    let (base, target) = (before.manifest(chunking), after.manifest(chunking));
    let plan = udm_delta::plan(&base, &target).unwrap();

    let dir = before.materialize();
    let history = MemoryBlobs::new();
    let request = Apply {
        id: TransactionId::new(),
        root: dir.path(),
        installed: Some(&base),
        base: &base,
        target: &target,
        plan: &plan,
        blobs: &after.blobs(chunking),
        history: Some(&history),
        conflicts: ConflictPolicy::Stop,
    };
    let seen: Arc<Mutex<Vec<Progress>>> = Arc::default();
    let log = seen.clone();
    let ctx = OpContext::new(Arc::new(move |progress| log.lock().unwrap().push(progress)), CancelToken::new());
    apply(request, &ctx).unwrap();
    // Phases that go through content move while they are inside a file.
    for phase in [Phase::Rebuilding, Phase::Verifying] {
        let seen = seen.lock().unwrap();
        let steps: Vec<_> = seen.iter().filter(|p| p.phase == phase).collect();
        assert_eq!(steps[0].done_bytes, 0, "{phase:?}");
        assert!(steps.iter().any(|p| p.done_items == 0 && p.done_bytes > 0), "{phase:?}");
        assert_eq!(steps.iter().map(|p| p.done_bytes).max(), steps[0].total_bytes, "{phase:?}");
    }
    assert_eq!(fs::read(dir.path().join("data.pak")).unwrap(), after.0["data.pak"]);
    assert!(!dir.path().join("gone.pak").exists());

    let back = udm_delta::plan(&target, &base).unwrap();
    let request = Apply {
        id: TransactionId::new(),
        root: dir.path(),
        installed: Some(&target),
        base: &target,
        target: &base,
        plan: &back,
        blobs: &history,
        history: None,
        conflicts: ConflictPolicy::Stop,
    };
    apply(request, &OpContext::detached()).unwrap();
    assert!(Tree::read_from(dir.path()) == before, "the old version did not come back");
}
