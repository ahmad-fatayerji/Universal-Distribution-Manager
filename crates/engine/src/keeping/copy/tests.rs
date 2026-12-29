//! What only a crash at one certain moment leaves. The rest is in
//! `tests/safety_copy.rs`.

use std::path::Path;

use udm_api::{Availability, Backend, RetentionPolicy};
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{BlobSink, BlobSource, OpContext};

use super::*;
use crate::testing::{TestEngine, wait_for};

/// A file that two of the versions have, and one of its own.
fn version(shared: u64, own: u64) -> Tree {
    Tree::new().file("large.pak", random_bytes(shared, 40_000)).file("app.exe", random_bytes(own, 9_000))
}

fn list(tree: &Tree) -> Manifest {
    tree.manifest(TEST_CHUNKING)
}

/// Another program brings a version, and a copy of it is made.
fn replaced_and_copied(t: &TestEngine, id: CollectionId, folder: &Path, tree: &Tree) {
    tree.write_to(folder);
    t.done(t.engine.scan(id).unwrap());
    wait_for("the copy", || match t.engine.item(id).unwrap().copy {
        CopyState::Complete(label) if label.build == list(tree).build_id() => Some(()),
        _ => None,
    });
}

/// The power goes out after the version that was copied before has given up what
/// the new copy has, and before that one is finished.
#[test]
fn a_version_that_gave_up_its_share_too_early_takes_it_back() {
    let (first, second, third) = (version(1, 10), version(1, 11), version(2, 12));
    let t = TestEngine::new();
    let folder = t.folder("App", &first);
    let id = t.add(&folder);
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    t.engine.set_keep_copy(id, true).unwrap();
    replaced_and_copied(&t, id, &folder, &first);

    // As if all of the second were stored, and the first relied on that.
    let (item, store) = (items::find(t.inner(), id).unwrap(), t.inner().store().unwrap());
    let (second, content) = (list(&second), second.blobs(TEST_CHUNKING));
    let by = TransactionId::new();
    t.inner().db.gather_safety_copy(id, second.build_id(), by).unwrap();
    let sink = store.sink(Owner::Transaction(by));
    for blob in sink.claim(&distinct(&second)).unwrap() {
        sink.put(&blob, &content.read(&blob).unwrap()).unwrap();
    }
    sink.flush().unwrap();
    t.inner().db.retire_safety_copy(id).unwrap();
    slim(t.inner(), &item, &store, list(&first).build_id(), &chunk_set(&second)).unwrap();

    // And the other program goes on.
    replaced_and_copied(&t, id, &folder, &third);
    crate::keeping::free_space(t.inner(), &OpContext::detached()).unwrap();
    let versions = t.engine.versions(id).unwrap();
    let shown = versions.iter().find(|version| version.build == list(&first).build_id()).unwrap();
    assert_eq!(shown.availability, Availability::Offline);
}
