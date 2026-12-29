use std::fs;

use udm_api::{Backend, JobKind, JobOutcome, JobState, RetentionPolicy};
use udm_core::ChunkingParams;
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{ProfileId, blob::MemoryBlobs};
use udm_storage::Checkpoint;
use udm_transactions::{Apply, ConflictPolicy, managed_base};

use super::*;
use crate::items::record::{Cause, NewState, record_state};
use crate::items::{notes, scan};
use crate::jobs::{self, JobSpec};
use crate::testing::{TestEngine, assert_folder, wait_for};
use crate::{now_unix, update};

/// An update as [`switch`] makes it.
pub(crate) struct Switch<'a> {
    /// What the files will be.
    pub target: &'a Tree,
    /// The version without add-ons, when that is something else.
    pub base: Option<&'a Tree>,
    pub profile: Option<ProfileId>,
    pub keep_previous: bool,
    /// Only what is on this device may be used.
    pub offline: bool,
    /// How the target's file list is cut.
    pub chunking: ChunkingParams,
    /// The app is closed when the new state has been recorded, but not yet
    /// settled.
    pub interrupted: bool,
}

impl<'a> Switch<'a> {
    pub(crate) fn to(target: &'a Tree) -> Self {
        Self {
            target,
            base: None,
            profile: None,
            keep_previous: true,
            offline: false,
            chunking: TEST_CHUNKING,
            interrupted: false,
        }
    }
}

struct Sources(Vec<Arc<dyn BlobSource>>);

impl BlobSource for Sources {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.0.iter().any(|source| source.contains(blob))
    }
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        let missing = || Error::new(ErrorKind::MissingData, "nobody has a block");
        self.0.iter().find(|source| source.contains(blob)).ok_or_else(missing)?.read(blob)
    }
}

/// The steps of an installation from the end of the preview on, so that the
/// parts of it that lie here can be tested with real transactions.
pub(crate) fn switch(t: &TestEngine, id: CollectionId, how: Switch) -> JobState {
    let applied = Arc::new(how.target.manifest(how.chunking));
    let base = how.base.map_or_else(|| applied.clone(), |base| Arc::new(base.manifest(how.chunking)));
    let elsewhere = match how.offline {
        true => MemoryBlobs::new(),
        false => how.target.blobs(how.chunking),
    };
    let originals = how.base.filter(|_| !how.offline).map(|base| base.blobs(how.chunking));
    let Switch { profile, keep_previous, interrupted, .. } = how;
    let root = items::find(t.inner(), id).unwrap().root().to_owned();
    let spec = JobSpec::new(JobKind::SwitchVersion, "switch").about(id).folder(&root);
    let job = jobs::start(t.inner(), spec, move |engine, job| {
        let item = items::find(engine, id)?;
        let installed = items::applied(engine, &item)?;
        let found = scan::read_folder(engine, &item, &job.ctx)?;
        let managed = managed_base(&found, installed.as_deref(), &applied)?;
        let plan = udm_delta::plan(&managed, &applied)?;
        let transaction = TransactionId::new();
        engine.db.save_checkpoint(&Checkpoint {
            id: update::intent_id(transaction),
            collection: id,
            target: base.build_id(),
            state: Vec::new(),
            updated: now_unix(),
        })?;
        let change = Change {
            item: &item,
            transaction,
            new_base: &base,
            new_applied: &applied,
            new_gave: &applied,
            keep_previous,
        };
        let store = engine.store()?;
        if let Some(originals) = originals {
            // Those that neither the folder nor the store has.
            let sink = store.sink(Owner::Transaction(transaction));
            for blob in store.missing_blobs(&base, &chunk_set(&managed))? {
                sink.put(&blob, &originals.read(&blob)?)?;
            }
            sink.flush()?;
        }
        let history = history_sink(engine, &change)?;
        let blobs = Sources(vec![Arc::new(elsewhere), store]);
        let request = Apply {
            id: transaction,
            root: item.root(),
            installed: installed.as_deref(),
            base: &managed,
            target: &applied,
            plan: &plan,
            blobs: &blobs,
            history: history.as_deref(),
            conflicts: ConflictPolicy::Overwrite,
        };
        let report = udm_transactions::apply(request, &job.ctx)?;
        let beside = notes::beside(&found, installed.as_deref(), &applied, &report.kept_copies);
        let state = NewState { base: base.clone(), profile, applied: applied.clone(), given: applied.clone() };
        record_state(engine, id, &state, Cause::Installed { beside }, || Ok(()))?;
        if interrupted {
            return Err(Error::Cancelled);
        }
        let previous = item.installation.base_build;
        let kept = settle(engine, id, transaction, previous, keep_previous, &applied)?;
        assert_eq!(
            kept,
            settle(engine, id, transaction, previous, keep_previous, &applied)?,
            "repeating it changes nothing"
        );
        engine.db.remove_checkpoint(update::intent_id(transaction))?;
        Ok(JobOutcome::Done)
    });
    t.finish(job)
}

fn switched(t: &TestEngine, id: CollectionId, how: Switch) {
    let state = switch(t, id, how);
    assert!(matches!(state, JobState::Completed(_)), "{state:?}");
}

fn kept(t: &TestEngine, id: CollectionId) -> Vec<BuildId> {
    let mut kept: Vec<BuildId> = t.inner().db.kept_versions(id).unwrap().iter().map(|kept| kept.build).collect();
    kept.sort();
    kept
}

fn builds(trees: &[&Tree]) -> Vec<BuildId> {
    let mut builds: Vec<BuildId> = trees.iter().map(|tree| tree.manifest(TEST_CHUNKING).build_id()).collect();
    builds.sort();
    builds
}

fn free_space(t: &TestEngine) {
    t.inner().store().unwrap().collect_garbage(false, &OpContext::detached()).unwrap();
}

/// Bytes the store holds, once everything that nobody needs is gone.
fn stored_bytes(t: &TestEngine) -> u64 {
    free_space(t);
    let usage = t.inner().store().unwrap().usage().unwrap();
    assert_eq!(usage.temporary_bytes, 0, "nothing is left of finished updates");
    usage.collections.values().map(|usage| usage.history_bytes + usage.profile_bytes).sum()
}

/// Versions that share files, some of them moved or partly changed.
fn version(number: u64) -> Tree {
    let mut long = random_bytes(1, 60_000);
    let at = (number as usize * 9_000) % 50_000;
    long[at..at + 500].copy_from_slice(&random_bytes(number, 500));
    Tree::new()
        .file("long.pak", long)
        .file("common.dat", random_bytes(2, 20_000))
        .file(&format!("levels/{}.map", number % 3), random_bytes(100 + number % 2, 15_000))
        .file("app.exe", random_bytes(200 + number, 12_000))
}

fn item(t: &TestEngine, tree: &Tree) -> CollectionId {
    let id = t.add(&t.folder("App", tree));
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    id
}

#[test]
fn a_kept_version_returns_without_a_download_and_costs_only_what_differs() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    let id = item(&t, &one);
    let (item_before, base) = (items::find(t.inner(), id).unwrap(), two.manifest(TEST_CHUNKING));
    let change = Change {
        item: &item_before,
        transaction: TransactionId::new(),
        new_base: &base,
        new_applied: &base,
        new_gave: &base,
        keep_previous: true,
    };
    let expected = extra_space(t.inner(), &change).unwrap();
    switched(&t, id, Switch::to(&two));
    assert_eq!(kept(&t, id), builds(&[&one]));
    let stored = stored_bytes(&t);
    assert_eq!((expected.always, expected.if_kept), (0, stored), "the preview told the truth");
    assert!(stored < 60_000, "only what differs: {stored}");

    switched(&t, id, Switch { offline: true, ..Switch::to(&one) });
    assert_folder(&t.path("App"), &one);
    assert_eq!(kept(&t, id), builds(&[&two]));
    assert!(matches!(switch(&t, id, Switch { offline: true, ..Switch::to(&version(3)) }), JobState::Failed(_)));
    assert_folder(&t.path("App"), &one);
}

#[test]
fn what_an_update_saved_is_safe_until_it_is_settled() {
    let mut t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    let before = Some(one.manifest(TEST_CHUNKING).build_id());
    assert!(matches!(switch(&t, id, Switch { interrupted: true, ..Switch::to(&version(2)) }), JobState::Cancelled));
    t.reopen();
    free_space(&t);
    assert_eq!(t.item(id).version.unwrap().build, version(2).manifest(TEST_CHUNKING).build_id());
    // The intent is still there and names the transaction.
    let waiting: Vec<TransactionId> = update::transactions_in_use(t.inner()).unwrap().into_iter().collect();
    assert_eq!(waiting, t.inner().store().unwrap().transactions().unwrap());
    assert_eq!(update::item_of(t.inner(), waiting[0]).unwrap(), Some(id));

    assert!(settle(t.inner(), id, waiting[0], before, true, &version(2).manifest(TEST_CHUNKING)).unwrap());
    t.inner().db.remove_checkpoint(update::intent_id(waiting[0])).unwrap();
    free_space(&t);
    switched(&t, id, Switch { offline: true, ..Switch::to(&one) });
    assert_folder(&t.path("App"), &one);
}

#[test]
fn a_version_that_is_not_to_be_kept_leaves_nothing_behind() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    switched(&t, id, Switch { keep_previous: false, ..Switch::to(&version(2)) });
    assert!(kept(&t, id).is_empty());
    assert_eq!(stored_bytes(&t), 0);
    // The choice for one update outranks the policy, for this update.
    t.engine.set_retention(id, RetentionPolicy::LatestOnly).unwrap();
    switched(&t, id, Switch::to(&version(3)));
    assert_eq!(kept(&t, id), builds(&[&version(2)]));
    switched(&t, id, Switch { keep_previous: false, ..Switch::to(&version(4)) });
    assert!(kept(&t, id).is_empty());
    assert_eq!(stored_bytes(&t), 0);
}

#[test]
fn a_stricter_policy_deletes_nothing_until_the_next_update_and_pinned_versions_never() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let build = |number| version(number).manifest(TEST_CHUNKING).build_id();
    // Also the installed version can be pinned, and is kept without asking.
    t.engine.set_version_pinned(id, build(1), true).unwrap();
    switched(&t, id, Switch { keep_previous: false, ..Switch::to(&version(2)) });
    switched(&t, id, Switch::to(&version(3)));
    assert_eq!(kept(&t, id), builds(&[&version(1), &version(2)]));
    t.engine.set_retention(id, RetentionPolicy::LatestOnly).unwrap();
    assert_eq!(kept(&t, id).len(), 2, "nothing is deleted by changing a setting");
    switched(&t, id, Switch { keep_previous: false, ..Switch::to(&version(4)) });
    assert_eq!(kept(&t, id), builds(&[&version(1)]));
    let error = t.engine.set_version_pinned(id, build(2), true).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotPossible, "it is gone");
    switched(&t, id, Switch { offline: true, ..Switch::to(&version(1)) });
    assert_folder(&t.path("App"), &version(1));
}

#[test]
fn a_version_with_files_the_user_had_changed_is_not_kept_as_if_it_were_whole() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    fs::write(t.path("App").join("app.exe"), "changed").unwrap();
    switched(&t, id, Switch::to(&version(2)));
    assert!(kept(&t, id).is_empty(), "its app.exe is lost");
    assert_eq!(stored_bytes(&t), 0);
}

#[test]
fn originals_behind_add_ons_are_kept_for_as_long_as_the_add_ons_are_on() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    t.engine.set_retention(id, RetentionPolicy::LatestOnly).unwrap();
    let profile = t.inner().db.create_profile(id, "Modded", &[]).unwrap();
    let modded = |tree: Tree| tree.file("app.exe", random_bytes(900, 12_000)).without("common.dat");
    let with =
        |target, base| Switch { base: Some(base), profile: Some(profile), keep_previous: false, ..Switch::to(target) };
    let modded_one = modded(one.clone());
    switched(&t, id, with(&modded_one, &one));
    assert_eq!(stored_bytes(&t), 32_000, "app.exe and common.dat");
    // The next version brings an app.exe that never reaches the folder.
    let two = version(2);
    let modded_two = modded(two.clone());
    switched(&t, id, with(&modded_two, &two));
    assert_eq!(stored_bytes(&t), 32_000);
    switched(&t, id, Switch { offline: true, ..Switch::to(&two) });
    assert_folder(&t.path("App"), &two);
    assert_eq!(stored_bytes(&t), 0);
}

#[test]
fn leaving_out_files_does_not_take_them_from_kept_versions() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    switched(&t, id, Switch::to(&version(2)));
    // Version 1 relied on finding this file in the folder.
    t.done(t.engine.set_exclusions(id, vec!["common.dat".into()]).unwrap());
    fs::remove_file(t.path("App").join("common.dat")).unwrap();
    switched(&t, id, Switch { offline: true, ..Switch::to(&one) });
    assert_folder(&t.path("App"), &one);
}

#[test]
fn versions_of_somebody_who_cuts_files_differently_are_kept_as_well() {
    let t = TestEngine::new();
    let (one, two, three) = (version(1), version(2), version(3));
    let id = item(&t, &one);
    let theirs = ChunkingParams::with_average(8 * 1024);
    for (tree, before) in [(&two, vec![&one]), (&three, vec![&one, &two])] {
        switched(&t, id, Switch { chunking: theirs, ..Switch::to(tree) });
        assert_eq!(kept(&t, id), builds(&before));
        let item = items::find(t.inner(), id).unwrap();
        items::observe::compare(t.inner(), id).unwrap();
        let build = item.installation.base_build.unwrap();
        assert_eq!(build, tree.manifest(theirs).build_id());
        let stored = t.inner().db.manifest(build, Some(TEST_CHUNKING)).unwrap().unwrap();
        assert_eq!(stored, tree.manifest(TEST_CHUNKING), "also in the item's own blocks");
    }
    // The file that all of them share is stored for none of them.
    assert!(stored_bytes(&t) < 170_000, "{}", stored_bytes(&t));
    for tree in [&one, &two] {
        switched(&t, id, Switch { offline: true, ..Switch::to(tree) });
        assert_folder(&t.path("App"), tree);
    }
}

#[test]
fn an_item_takes_over_a_block_size_only_while_nothing_relies_on_its_own() {
    let t = TestEngine::new();
    let one = version(1);
    let id = item(&t, &one);
    let size = || items::find(t.inner(), id).unwrap().installation.chunking;
    let adopt = |kib: u32| {
        let scope = udm_core::TrackedScope { only: None, exclude: Vec::new() };
        let chunking = ChunkingParams::with_average(kib * 1024);
        match t.done(scan::adopt_rules(t.inner(), id, scope, Some(chunking)).unwrap()) {
            JobOutcome::Scanned { changed, build } => (changed, build),
            other => panic!("{other:?}"),
        }
    };
    let build = one.manifest(TEST_CHUNKING).build_id();
    assert_eq!(adopt(8), (false, build), "it is the same version");
    assert_eq!(size(), ChunkingParams::with_average(8 * 1024));
    let item = items::find(t.inner(), id).unwrap();
    assert_eq!(items::base(t.inner(), &item).unwrap().unwrap().chunking, size());
    switched(&t, id, Switch { chunking: size(), ..Switch::to(&version(2)) });
    adopt(16);
    assert_eq!(size(), ChunkingParams::with_average(8 * 1024), "version 1 relies on it");
    switched(&t, id, Switch { chunking: size(), offline: true, ..Switch::to(&one) });
    assert_folder(&t.path("App"), &one);
}

/// Every kept version stays restorable through any sequence of updates, add-ons
/// and policies, and nothing else is stored.
#[test]
fn kept_versions_survive_random_histories() {
    for seed in 0..8 {
        let t = TestEngine::new();
        let id = item(&t, &version(0));
        let profile = t.inner().db.create_profile(id, "Modded", &[]).unwrap();
        for (step, dice) in random_bytes(seed, 14).chunks(2).enumerate() {
            let (number, choice) = (u64::from(dice[0] % 6), dice[1]);
            let base = version(number);
            let modded = base.clone().file("app.exe", random_bytes(900 + number, 9_000)).without("common.dat");
            let policies = [RetentionPolicy::KeepAll, RetentionPolicy::KeepLast(2), RetentionPolicy::LatestOnly];
            t.engine.set_retention(id, policies[usize::from(choice % 3)]).unwrap();
            let keep_previous = choice & 8 != 0;
            let how = match choice & 16 != 0 {
                true => Switch { base: Some(&base), profile: Some(profile), keep_previous, ..Switch::to(&modded) },
                // Sometimes from somebody who cuts files differently.
                false if choice & 32 != 0 => {
                    Switch { keep_previous, chunking: ChunkingParams::with_average(8 * 1024), ..Switch::to(&base) }
                }
                false => Switch { keep_previous, ..Switch::to(&base) },
            };
            let previous = t.item(id).version.unwrap().build;
            switched(&t, id, how);
            free_space(&t);
            let item = items::find(t.inner(), id).unwrap();
            if keep_previous && item.installation.base_build != Some(previous) {
                assert!(kept(&t, id).contains(&previous), "seed {seed}, step {step}: the previous version");
            }
            let folder = InFolder::new(&items::applied(t.inner(), &item).unwrap().unwrap());
            let current = items::base(t.inner(), &item).unwrap().unwrap();
            let store = t.inner().store().unwrap();
            let missing = |list: &Manifest| store.missing(folder.lacks(list).collect()).unwrap().len();
            assert_eq!(missing(&current), 0, "seed {seed}, step {step}: the originals");
            for kept in kept_lists(t.inner(), &item).unwrap() {
                let (kept, list) = kept.unwrap();
                assert_eq!(missing(&list), 0, "seed {seed}, step {step}: {}", kept.build);
            }
        }
        for build in kept(&t, id) {
            let tree = (0..6).map(version).find(|tree| tree.manifest(TEST_CHUNKING).build_id() == build).unwrap();
            switched(&t, id, Switch { offline: true, ..Switch::to(&tree) });
            assert_folder(&t.path("App"), &tree);
        }
    }
}

fn label(t: &TestEngine, id: CollectionId, number: u64, name: &str) {
    let edit = udm_api::VersionEdit { number: Some(name.into()), ..Default::default() };
    t.engine.edit_version(id, version(number).manifest(TEST_CHUNKING).build_id(), edit).unwrap();
}

fn cleaned(t: &TestEngine, id: Option<CollectionId>) -> u64 {
    match t.done(t.engine.clean_up(id).unwrap()) {
        JobOutcome::CleanedUp { freed_bytes } => freed_bytes,
        other => panic!("{other:?}"),
    }
}

#[test]
fn freeing_space_removes_exactly_what_was_shown_and_never_a_file_of_the_user() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    switched(&t, id, Switch::to(&version(2)));
    switched(&t, id, Switch::to(&version(3)));
    for number in 1..=3 {
        label(&t, id, number, &format!("{number}.0"));
    }
    t.engine.set_version_pinned(id, version(1).manifest(TEST_CHUNKING).build_id(), true).unwrap();
    let overview = t.engine.storage_overview().unwrap();
    let row = &overview.items[0];
    let installed: u64 = version(3).0.values().map(|bytes| bytes.len() as u64).sum();
    assert_eq!((row.installed_bytes, row.kept_versions), (installed, 2));
    assert!(row.history_bytes > 0 && row.history_bytes < row.logical_history_bytes);
    assert!(row.logical_history_bytes > 2 * 100_000, "two full copies");
    assert!(overview.database_bytes > 0 && overview.disk_free <= overview.disk_total);
    assert_eq!((overview.reclaimable_bytes, overview.temporary_bytes), (0, 0), "everything is wanted");
    assert!(t.engine.preview_cleanup(None).unwrap().removed_versions.is_empty());

    t.engine.set_retention(id, RetentionPolicy::LatestOnly).unwrap();
    assert_eq!(kept(&t, id).len(), 2, "a stricter setting removes nothing by itself");
    let preview = t.engine.preview_cleanup(Some(id)).unwrap();
    assert_eq!(preview.removed_versions, [("App".to_owned(), "V2.0".to_owned())], "not the pinned one");
    assert!(preview.freed_bytes > 0);
    assert_eq!(preview.temporary_bytes, 0);
    assert_eq!(t.engine.storage_overview().unwrap().reclaimable_bytes, preview.freed_bytes);
    assert_eq!(kept(&t, id).len(), 2, "looking removes nothing");

    let before = stored_bytes(&t);
    cleaned(&t, Some(id));
    assert_eq!(kept(&t, id), builds(&[&version(1)]));
    assert!(stored_bytes(&t) < before);
    assert_folder(&t.path("App"), &version(3));
    switched(&t, id, Switch { offline: true, keep_previous: false, ..Switch::to(&version(1)) });
    assert_folder(&t.path("App"), &version(1));
}

#[test]
fn a_version_that_appeared_after_the_preview_is_not_removed() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    switched(&t, id, Switch::to(&version(2)));
    t.engine.set_retention(id, RetentionPolicy::LatestOnly).unwrap();
    assert_eq!(t.engine.preview_cleanup(None).unwrap().removed_versions.len(), 1);
    // The user keeps the previous version of one more update before confirming.
    switched(&t, id, Switch::to(&version(3)));
    switched(&t, id, Switch::to(&version(4)));
    let shown = t.engine.preview_cleanup(Some(id)).unwrap();
    assert_eq!(shown.removed_versions.len(), 1);
    cleaned(&t, None);
    assert_eq!(kept(&t, id), builds(&[&version(3)]), "the first preview did not list it");
}

#[test]
fn nothing_is_removed_that_was_not_shown_first() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    switched(&t, id, Switch::to(&version(2)));
    t.engine.set_retention(id, RetentionPolicy::LatestOnly).unwrap();
    assert_eq!(t.engine.clean_up(Some(id)).unwrap_err().kind(), ErrorKind::NotPossible);
    t.engine.preview_cleanup(None).unwrap();
    assert_eq!(t.engine.clean_up(Some(id)).unwrap_err().kind(), ErrorKind::NotPossible, "that was another question");
    assert_eq!(kept(&t, id), builds(&[&version(1)]));
    t.engine.preview_cleanup(Some(id)).unwrap();
    cleaned(&t, Some(id));
    assert!(kept(&t, id).is_empty());
    assert_eq!(t.engine.clean_up(Some(id)).unwrap_err().kind(), ErrorKind::NotPossible, "each answer counts once");
}

#[test]
fn a_clean_up_that_is_cancelled_or_dies_leaves_everything_consistent() {
    let mut t = TestEngine::new();
    let id = item(&t, &version(1));
    for number in 2..=3 {
        switched(&t, id, Switch::to(&version(number)));
    }
    t.engine.set_version_pinned(id, version(1).manifest(TEST_CHUNKING).build_id(), true).unwrap();
    t.engine.set_retention(id, RetentionPolicy::LatestOnly).unwrap();
    assert_eq!(t.engine.preview_cleanup(None).unwrap().removed_versions.len(), 1);

    // Cancelled while it waits: nothing happened, and the answer still counts.
    let (job, end) = occupied(&t, id);
    let clean_up = t.engine.clean_up(None).unwrap();
    t.engine.cancel_job(clean_up).unwrap();
    assert!(matches!(t.finish(clean_up), JobState::Cancelled));
    end.send(()).unwrap();
    t.done(job);
    assert_eq!(kept(&t, id).len(), 2);

    // It dies when the version is forgotten and its blocks are not yet deleted.
    t.crash_in(udm_core::Phase::CleaningUp);
    assert!(matches!(t.finish(t.engine.clean_up(None).unwrap()), JobState::Failed(_)));
    t.reopen();
    assert_eq!(kept(&t, id), builds(&[&version(1)]));
    assert_folder(&t.path("App"), &version(3));
    let left = t.engine.preview_cleanup(None).unwrap();
    assert!(left.removed_versions.is_empty());
    super::free_space(t.inner(), &OpContext::detached()).unwrap();
    assert_eq!(t.engine.preview_cleanup(None).unwrap().freed_bytes, 0, "the next start tidies up");
    switched(&t, id, Switch { offline: true, ..Switch::to(&version(1)) });
    assert_folder(&t.path("App"), &version(1));
}

#[test]
fn versions_without_a_name_can_be_told_apart_before_they_go() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    for number in 2..=4 {
        switched(&t, id, Switch::to(&version(number)));
    }
    label(&t, id, 3, "3.0");
    t.engine.set_retention(id, RetentionPolicy::LatestOnly).unwrap();
    let mut names: Vec<String> =
        t.engine.preview_cleanup(Some(id)).unwrap().removed_versions.into_iter().map(|(_, name)| name).collect();
    names.sort();
    assert!(names[..2].iter().all(|name| name.starts_with("Unknown version (First seen: ")), "{names:?}");
    assert_eq!(names[2], "V3.0", "a name that says enough stays as it is");
}

/// A job that has the folder until it is told to end.
fn occupied(t: &TestEngine, id: CollectionId) -> (udm_core::JobId, std::sync::mpsc::Sender<()>) {
    let root = items::find(t.inner(), id).unwrap().root().to_owned();
    let (end, ended) = std::sync::mpsc::channel::<()>();
    let (begin, begun) = std::sync::mpsc::channel::<()>();
    let job =
        jobs::start(t.inner(), JobSpec::new(JobKind::SwitchVersion, "busy").about(id).folder(&root), move |_, _| {
            begin.send(()).unwrap();
            let _ = ended.recv();
            Ok(JobOutcome::Done)
        });
    begun.recv().unwrap();
    (job, end)
}

#[test]
fn the_installed_version_cannot_be_pinned_while_an_update_replaces_it() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    switched(&t, id, Switch::to(&version(2)));
    let build = |number| version(number).manifest(TEST_CHUNKING).build_id();
    let (job, end) = occupied(&t, id);
    // The update has already decided what to save. A promise made now would be
    // one that nobody keeps.
    assert_eq!(t.engine.set_version_pinned(id, build(2), true).unwrap_err().kind(), ErrorKind::Busy);
    t.engine.set_version_pinned(id, build(1), true).unwrap();
    end.send(()).unwrap();
    t.done(job);
    t.engine.set_version_pinned(id, build(2), true).unwrap();
}

#[test]
fn a_version_pinned_or_wanted_after_the_preview_stays() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    for number in 2..=4 {
        switched(&t, id, Switch::to(&version(number)));
    }
    t.engine.set_retention(id, RetentionPolicy::LatestOnly).unwrap();
    assert_eq!(t.engine.preview_cleanup(None).unwrap().removed_versions.len(), 3);
    let (job, end) = occupied(&t, id);
    let clean_up = t.engine.clean_up(None).unwrap();
    t.engine.set_version_pinned(id, version(1).manifest(TEST_CHUNKING).build_id(), true).unwrap();
    // An interrupted update back to version 2 still needs what is kept of it.
    let intent = Checkpoint {
        id: update::intent_id(TransactionId::new()),
        collection: id,
        target: version(2).manifest(TEST_CHUNKING).build_id(),
        state: Vec::new(),
        updated: now_unix(),
    };
    t.inner().db.save_checkpoint(&intent).unwrap();
    end.send(()).unwrap();
    t.done(job);
    t.done(clean_up);
    assert_eq!(kept(&t, id), builds(&[&version(1), &version(2)]));
    for number in [2, 1] {
        switched(&t, id, Switch { offline: true, ..Switch::to(&version(number)) });
    }
}

#[test]
fn looking_at_the_storage_does_not_wait_for_a_long_clean_up() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    switched(&t, id, Switch::to(&version(2)));
    t.engine.set_retention(id, RetentionPolicy::LatestOnly).unwrap();
    // A collection that stops at its first report.
    let store = t.inner().store().unwrap();
    let nobodys = random_bytes(77, 5_000);
    let blob = BlobRef { hash: ContentHash::of(&nobodys), len: 5_000 };
    store.sink(Owner::Cache).put(&blob, &nobodys).unwrap();
    let (stopped, waiting) = std::sync::mpsc::channel::<()>();
    let (go, going) = std::sync::mpsc::channel::<()>();
    let (stopped, going) = (parking_lot::Mutex::new(Some(stopped)), parking_lot::Mutex::new(going));
    let report = move |_: udm_core::Progress| {
        if let Some(stopped) = stopped.lock().take() {
            stopped.send(()).unwrap();
            let _ = going.lock().recv();
        }
    };
    let ctx = OpContext::new(Arc::new(report), udm_core::CancelToken::new());
    std::thread::scope(|scope| {
        let collecting = scope.spawn(|| store.collect_garbage(false, &ctx).unwrap());
        waiting.recv().unwrap();
        let (answer, answered) = std::sync::mpsc::channel();
        let engine = t.engine.clone();
        std::thread::spawn(move || {
            let shown = (engine.storage_overview().unwrap(), engine.preview_cleanup(None).unwrap());
            let _ = answer.send(shown);
        });
        let shown = answered.recv_timeout(std::time::Duration::from_secs(10));
        go.send(()).unwrap();
        collecting.join().unwrap();
        let (overview, preview) = shown.expect("an answer while the store is busy");
        assert_eq!(preview.removed_versions.len(), 1);
        assert!(preview.freed_bytes > 0 && overview.reclaimable_bytes == preview.freed_bytes);
    });
}

#[test]
fn leftovers_go_and_the_data_of_unfinished_updates_stays() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let store = t.inner().store().unwrap();
    let (stale, waiting) = (TransactionId::new(), TransactionId::new());
    for (transaction, seed) in [(stale, 1000), (waiting, 1001)] {
        let tree = Tree::new().file("part", random_bytes(seed, 30_000));
        let manifest = tree.manifest(TEST_CHUNKING);
        let sink = store.sink(Owner::Transaction(transaction));
        for blob in blocks(&manifest) {
            sink.put(&blob, &tree.blobs(TEST_CHUNKING).read(&blob).unwrap()).unwrap();
        }
        sink.flush().unwrap();
    }
    t.inner()
        .db
        .save_checkpoint(&Checkpoint {
            id: update::intent_id(waiting),
            collection: id,
            target: version(2).manifest(TEST_CHUNKING).build_id(),
            state: Vec::new(),
            updated: now_unix(),
        })
        .unwrap();
    let preview = t.engine.preview_cleanup(None).unwrap();
    assert_eq!(preview.temporary_bytes, preview.freed_bytes);
    assert!((30_000..40_000).contains(&preview.temporary_bytes), "{}", preview.temporary_bytes);
    assert_eq!(t.engine.preview_cleanup(Some(id)).unwrap().freed_bytes, 0, "they belong to no one item");
    assert!(cleaned(&t, None) >= 30_000);
    assert_eq!(t.inner().store().unwrap().transactions().unwrap(), [waiting]);
}

/// Data that an update had fetched when it was cancelled.
fn fetched(t: &TestEngine, id: CollectionId, seed: u64) -> TransactionId {
    let transaction = TransactionId::new();
    let tree = Tree::new().file("part", random_bytes(seed, 30_000));
    let sink = t.inner().store().unwrap().sink(Owner::Transaction(transaction));
    for blob in blocks(&tree.manifest(TEST_CHUNKING)) {
        sink.put(&blob, &tree.blobs(TEST_CHUNKING).read(&blob).unwrap()).unwrap();
    }
    sink.flush().unwrap();
    update::leave_download(t.inner(), id, transaction, version(2).manifest(TEST_CHUNKING).build_id());
    transaction
}

#[test]
fn downloads_of_cancelled_updates_are_offered_and_go_only_if_they_were_shown() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    fetched(&t, id, 1000);
    assert!((30_000..40_000).contains(&t.engine.storage_overview().unwrap().temporary_bytes));

    // A running update may be using it.
    let (job, end) = occupied(&t, id);
    assert_eq!(t.engine.preview_cleanup(None).unwrap().freed_bytes, 0);
    end.send(()).unwrap();
    t.done(job);

    let preview = t.engine.preview_cleanup(Some(id)).unwrap();
    assert!(preview.removed_versions.is_empty());
    assert!((30_000..40_000).contains(&preview.temporary_bytes), "{}", preview.temporary_bytes);
    let later = fetched(&t, id, 1001);
    assert!((30_000..=preview.freed_bytes).contains(&cleaned(&t, Some(id))));
    assert_eq!(update::waiting_downloads(t.inner(), id).unwrap(), [later]);
    assert_eq!(t.inner().store().unwrap().transactions().unwrap(), [later]);
}

/// The store folder of the engine as the settings name it.
fn history_setting(t: &TestEngine) -> Option<std::path::PathBuf> {
    t.engine.settings().unwrap().history_folder
}

fn move_to(t: &TestEngine, folder: Option<std::path::PathBuf>) -> JobState {
    let settings = udm_api::Settings { history_folder: folder, ..t.engine.settings().unwrap() };
    t.engine.save_settings(settings).unwrap();
    let job = t.engine.jobs().unwrap().into_iter().find(|job| job.subject == "Moving kept versions").unwrap();
    let state = t.finish(job.id);
    t.engine.clear_finished_jobs().unwrap();
    state
}

#[test]
fn the_folder_for_kept_versions_moves_with_its_content_or_not_at_all() {
    let mut t = TestEngine::new();
    let id = item(&t, &version(1));
    switched(&t, id, Switch::to(&version(2)));
    let target = t.path("kept elsewhere");

    for inside in [t.path("App").join("kept"), t.path("App")] {
        let settings = udm_api::Settings { history_folder: Some(inside), ..t.engine.settings().unwrap() };
        assert_eq!(t.engine.save_settings(settings).unwrap_err().kind(), ErrorKind::NotPossible);
    }

    let old = t.inner().store().unwrap().folder();
    assert!(matches!(move_to(&t, Some(target.clone())), JobState::Completed(_)));
    assert_eq!(history_setting(&t), Some(target.clone()));
    assert_eq!(t.inner().store().unwrap().folder(), target);
    let packs = |folder: &std::path::Path| {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        entries.filter(|e| e.path().extension().is_some_and(|x| x == "udmpack")).count()
    };
    assert_eq!(packs(&old), 0);
    t.reopen();
    switched(&t, id, Switch { offline: true, ..Switch::to(&version(1)) });
    assert_folder(&t.path("App"), &version(1));

    // Back to the default, but it is taken: nothing changes.
    let taken = t.path("taken");
    fs::create_dir_all(&taken).unwrap();
    // Tidying up after the update can replace one between looking and copying.
    wait_for("a pack to copy", || {
        let mut found = fs::read_dir(&target).unwrap().flatten().map(|entry| entry.path());
        let pack = found.find(|path| path.extension().is_some_and(|x| x == "udmpack"))?;
        fs::copy(&pack, taken.join(pack.file_name()?)).ok()
    });
    assert!(matches!(move_to(&t, Some(taken)), JobState::Failed(_)));
    assert_eq!(history_setting(&t), Some(target.clone()));
    assert!(matches!(move_to(&t, None), JobState::Completed(_)));
    assert_eq!(history_setting(&t), None);
    assert_eq!(packs(&target), 0);
    switched(&t, id, Switch { offline: true, ..Switch::to(&version(2)) });
    assert_folder(&t.path("App"), &version(2));
}

#[test]
fn a_deleted_folder_is_replaced_and_a_setting_left_behind_is_corrected() {
    let mut t = TestEngine::new();
    let id = item(&t, &version(1));
    switched(&t, id, Switch::to(&version(2)));

    // As after a crash between the move and the setting.
    let moved = t.path("moved");
    t.inner().store().unwrap().move_to(&moved, &OpContext::detached()).unwrap();
    assert_eq!(history_setting(&t), None);
    t.reopen();
    assert_eq!(history_setting(&t), Some(moved.clone()));

    // The drive is not connected: the folder and the one it was in are gone.
    let drive = t.path("drive");
    fs::create_dir_all(&drive).unwrap();
    assert!(matches!(move_to(&t, Some(drive.join("kept"))), JobState::Completed(_)));
    t.engine.close();
    let elsewhere = t.path("unplugged");
    fs::rename(&drive, &elsewhere).unwrap();
    t.reopen();
    let fresh = t.path("fresh");
    assert!(matches!(move_to(&t, Some(fresh.clone())), JobState::Failed(_)), "what is there is not given up");
    assert_eq!(history_setting(&t), Some(drive.join("kept")));
    t.engine.close();
    fs::rename(&elsewhere, &drive).unwrap();
    t.reopen();
    switched(&t, id, Switch { offline: true, ..Switch::to(&version(1)) });

    t.reopen();
    fs::remove_dir_all(drive.join("kept")).unwrap();
    assert!(matches!(move_to(&t, Some(fresh.clone())), JobState::Completed(_)));
    assert_eq!(history_setting(&t), Some(fresh.clone()));
    assert_eq!(t.inner().store().unwrap().folder(), fresh);
    switched(&t, id, Switch::to(&version(3)));
    assert!(stored_bytes(&t) > 0, "keeping works again");
}

#[test]
fn other_settings_can_be_saved_while_kept_versions_move() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    switched(&t, id, Switch::to(&version(2)));
    let (target, before) = (t.path("moved"), t.engine.settings().unwrap());
    let moved = udm_api::Settings { history_folder: Some(target.clone()), ..before.clone() };
    // The move waits for the disk until this ends.
    let (begin, begun) = std::sync::mpsc::channel::<()>();
    let (end, ended) = std::sync::mpsc::channel::<()>();
    let waiting = jobs::start(t.inner(), JobSpec::new(JobKind::Check, "disk").folder(&target), move |_, _| {
        begin.send(()).unwrap();
        let _ = ended.recv();
        Ok(JobOutcome::Done)
    });
    begun.recv().unwrap();
    t.engine.save_settings(moved.clone()).unwrap();
    assert_eq!(history_setting(&t), None, "not before everything is there");
    for folder in [None, Some(target.clone())] {
        // With what the setting still says as well as with what it will say.
        let other = !t.engine.settings().unwrap().notify_versions;
        t.engine
            .save_settings(udm_api::Settings { history_folder: folder, notify_versions: other, ..before.clone() })
            .unwrap();
        let now = t.engine.settings().unwrap();
        assert_eq!((now.notify_versions, now.history_folder), (other, None));
    }
    let another = udm_api::Settings { history_folder: Some(t.path("third")), ..before.clone() };
    assert_eq!(t.engine.save_settings(another).unwrap_err().kind(), ErrorKind::Busy);
    // Nor can the folder be added to the library meanwhile.
    fs::create_dir_all(&target).unwrap();
    let request = udm_api::AddFolder { path: target.clone(), name: "Kept".into(), exclude: Vec::new() };
    assert_eq!(t.engine.add_folder(request).unwrap_err().kind(), ErrorKind::NotPossible);
    end.send(()).unwrap();
    t.done(waiting);
    let moving = t.engine.jobs().unwrap().into_iter().find(|job| job.subject == "Moving kept versions").unwrap();
    t.done(moving.id);
    assert_eq!(history_setting(&t), Some(target));
}

#[test]
fn the_apps_own_folders_do_not_become_the_folder_for_kept_versions() {
    let t = TestEngine::new();
    let data = t.config.data_dir.clone();
    for folder in [data.clone(), data.join("folders"), data.parent().unwrap().to_owned(), t.config.log_dir()] {
        let settings = udm_api::Settings { history_folder: Some(folder), ..t.engine.settings().unwrap() };
        assert_eq!(t.engine.save_settings(settings).unwrap_err().kind(), ErrorKind::NotPossible);
    }
    // Naming the default place is allowed, and nothing has to move.
    let default = t.config.cache_dir.join("history");
    assert!(matches!(move_to(&t, Some(default.clone())), JobState::Completed(_)));
    assert_eq!(history_setting(&t), Some(default));
}
