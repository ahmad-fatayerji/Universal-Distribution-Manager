use udm_api::{Backend, Event, FollowMode, Following, JobOutcome, JobState};
use udm_core::limits::MAX_CHUNK_BYTES;
use udm_core::testkit::{Tree, random_bytes};
use udm_core::{ChunkRef, ChunkingParams, ContentHash, DeviceId, FileAttributes, FileEntry, Manifest, RelPath};
use udm_storage::{Device, VersionEvent};

use super::*;
use crate::testing::TestEngine;

#[test]
fn only_a_followed_publisher_is_announced_and_only_a_trusted_one_installs() {
    let t = TestEngine::new();
    let id = t.add(&t.folder("App", &Tree::new().file("a", "a")));
    let (alex, sam) = (DeviceId([1; 32]), DeviceId([2; 32]));
    for (device, name) in [(alex, "Alex"), (sam, "Sam")] {
        let device = Device { id: device, name: name.into(), friend: true, blocked: false, last_seen: None };
        t.inner().db.save_device(&device).unwrap();
    }
    let build = BuildId([7; 32]);
    t.inner().db.record_version(id, build, VersionEvent::Seen, 1).unwrap();
    let follow = |mode| t.engine.follow(id, Following { publisher: alex, mode });
    assert_eq!(follow(FollowMode::Install).unwrap_err().kind(), ErrorKind::Unauthorized);
    assert_eq!(t.engine.item(id).unwrap().following, None);
    follow(FollowMode::Notify).unwrap();
    assert_eq!(t.engine.item(id).unwrap().following.unwrap().publisher, alex);

    let mut events = t.engine.subscribe();
    let mut announced = |build, publisher| {
        release_arrived(t.inner(), id, build, publisher).unwrap();
        std::iter::from_fn(|| events.try_recv().ok()).find_map(|event| match event {
            Event::VersionOffered { from, version, .. } => Some((from, version.build)),
            _ => None,
        })
    };
    assert_eq!(announced(build, sam), None);
    assert_eq!(announced(build, alex), Some(("Alex".into(), build)));
    let installed = t.item(id).version.unwrap().build;
    assert_eq!(announced(installed, alex), None, "it is here already");
    follow(FollowMode::Off).unwrap();
    assert_eq!(announced(build, alex), None);
}

/// A version of many terabytes, of which every block is the same.
#[test]
fn an_update_without_enough_space_is_refused_before_anything_is_written() {
    let t = TestEngine::new();
    let small = Tree::new().file("a", "a");
    let id = t.add(&t.folder("App", &small));
    let block = ChunkRef { hash: ContentHash::of(b"block"), len: MAX_CHUNK_BYTES };
    let count = 8_000_000_000_000 / u64::from(MAX_CHUNK_BYTES);
    let huge = FileEntry {
        path: RelPath::parse("huge.bin").unwrap(),
        size: count * u64::from(MAX_CHUNK_BYTES),
        hash: ContentHash::of(b"huge"),
        attributes: FileAttributes::default(),
        chunks: vec![block; count as usize],
    };
    let chunking = ChunkingParams { min: MAX_CHUNK_BYTES / 16, avg: MAX_CHUNK_BYTES / 4, max: MAX_CHUNK_BYTES };
    let mut list = Manifest::empty(chunking);
    list.files.push(huge);
    let build = list.build_id();
    let inner = t.inner();
    inner.db.put_manifest(&list).unwrap();
    inner.db.record_version(id, build, VersionEvent::Seen, 1).unwrap();
    // The one block it needs is here, so nothing but the space is missing.
    let source = UpdateSource::Version { item: id, build };
    let JobOutcome::Preview(shown) = t.done(t.engine.preview_update(source).unwrap()) else { panic!("no preview") };
    assert!(shown.disk.peak_temporary > 7_900_000_000_000 && !shown.disk.is_sufficient(true));
    assert!(!shown.can_install(true));
    let request = InstallRequest { preview: shown.id, keep_previous: true, conflicts: ConflictChoice::Stop };
    let JobState::Failed(failure) = t.finish(t.engine.install(request).unwrap()) else { panic!("it was installed") };
    assert_eq!(failure.kind, ErrorKind::InsufficientSpace);
    crate::testing::assert_folder(&t.path("App"), &small);
    assert!(intent::of_item(inner, id).unwrap().is_empty());
}

/// Version 1 is in the folder and an update to version 2 has just died in this
/// phase. Its record is damaged.
fn died_without_a_record(phase: udm_core::Phase) -> (TestEngine, CollectionId, [Tree; 2]) {
    let mut t = TestEngine::new();
    let trees = [1, 2].map(|seed| Tree::new().file("a.bin", random_bytes(seed, 50_000)).file("b.txt", "the same"));
    let id = t.add(&t.folder("App", &trees[0]));
    t.engine.set_retention(id, udm_api::RetentionPolicy::KeepAll).unwrap();
    let patch = udm_api::CreatePatch {
        new: udm_api::PatchTarget::Folder(t.folder("new", &trees[1])),
        base: udm_api::PatchBase::OldFolder(t.folder("old", &trees[0])),
        output: t.path("up.udmpatch"),
        preset: udm_api::Preset::Fast,
        label: None,
        notes: String::new(),
    };
    t.done(t.engine.create_patch(patch).unwrap());
    let source = UpdateSource::Patch { file: t.path("up.udmpatch"), folder: t.path("App") };
    t.crash_in(phase);
    assert!(matches!(t.finish(t.engine.install(shown(&t, source)).unwrap()), JobState::Failed(_)));
    let db = &t.inner().db;
    let mut intents = db.checkpoints(id).unwrap();
    assert_eq!(intents.len(), 1);
    intents[0].state = vec![0xff; 3];
    db.save_checkpoint(&intents[0]).unwrap();
    t.reopen();
    (t, id, trees)
}

#[track_caller]
fn shown(t: &TestEngine, source: UpdateSource) -> InstallRequest {
    let JobOutcome::Preview(shown) = t.done(t.engine.preview_update(source).unwrap()) else { panic!("no preview") };
    assert_eq!(shown.unavailable_bytes, 0);
    InstallRequest { preview: shown.id, keep_previous: true, conflicts: ConflictChoice::Stop }
}

fn build_of(tree: &Tree) -> BuildId {
    tree.manifest(udm_core::testkit::TEST_CHUNKING).build_id()
}

#[test]
fn an_update_that_ended_without_a_readable_record_is_written_down_when_the_user_says_so() {
    let (t, id, [one, two]) = died_without_a_record(udm_core::Phase::CleaningUp);
    crate::testing::assert_folder(&t.path("App"), &two);
    let waiting = t.engine.interrupted_updates().unwrap();
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!((waiting[0].item, waiting[0].can_continue, waiting[0].can_restore), (Some(id), true, false));
    let undo = t.engine.resolve_interrupted(waiting[0].id, RecoveryAction::Restore).unwrap();
    assert!(matches!(t.finish(undo), JobState::Failed(_)), "nobody knows how");

    t.done(t.engine.resolve_interrupted(waiting[0].id, RecoveryAction::Continue).unwrap());
    assert!(t.engine.interrupted_updates().unwrap().is_empty());
    assert_eq!(t.item(id).version.unwrap().build, build_of(&two));
    // What the update had set aside is still a version to go back to.
    t.done(t.engine.install(shown(&t, UpdateSource::Version { item: id, build: build_of(&one) })).unwrap());
    crate::testing::assert_folder(&t.path("App"), &one);
}

#[test]
fn an_update_in_the_middle_without_a_readable_record_can_be_undone() {
    let (t, id, [one, _]) = died_without_a_record(udm_core::Phase::Installing);
    let waiting = t.engine.interrupted_updates().unwrap();
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!((waiting[0].can_continue, waiting[0].can_restore), (false, true));
    t.done(t.engine.resolve_interrupted(waiting[0].id, RecoveryAction::Restore).unwrap());
    crate::testing::assert_folder(&t.path("App"), &one);
    assert_eq!(t.item(id).version.unwrap().build, build_of(&one));
    assert!(t.engine.interrupted_updates().unwrap().is_empty());
}
