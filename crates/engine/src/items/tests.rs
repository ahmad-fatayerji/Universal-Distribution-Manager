use std::fs;
use std::sync::Arc;

use udm_api::{
    AddFolder, Backend, ConflictChoice, CreatePatch, InstallRequest, ItemStatus, JobKind, JobOutcome, JobState,
    PatchBase, PatchTarget, Preset, UpdateSource,
};
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{BuildId, CollectionId, DeviceId, ErrorKind, Manifest, OpContext, Phase, RelPath, TrackedScope};
use udm_manifest::{CacheEntry, ScanCache, ScanOptions};
use udm_storage::{Device, VersionEvent};

use super::record::{Cause, NewState, base_from_scan, record_state, still_given};
use super::{add, find, needs_recovery, notes, observe, scan};
use crate::jobs::{self, JobSpec};
use crate::keeping::tests::{Switch, switch};
use crate::testing::{TestEngine, assert_folder, wait_for};
use crate::{Engine, EngineConfig};

fn game() -> Tree {
    Tree::new()
        .file("game.bin", random_bytes(1, 60_000))
        .file("data/levels.pak", random_bytes(2, 40_000))
        .file("version.txt", "version=1.2.0")
        .dir("mods")
}

fn request(path: &std::path::Path) -> AddFolder {
    AddFolder { path: path.to_owned(), name: "Game".into(), exclude: Vec::new() }
}

fn refused(t: &TestEngine, path: &std::path::Path) -> ErrorKind {
    t.engine.add_folder(request(path)).expect_err("must be refused").kind()
}

fn scanned(t: &TestEngine, id: CollectionId) -> (bool, udm_core::BuildId) {
    match t.done(t.engine.scan(id).unwrap()) {
        JobOutcome::Scanned { changed, build } => (changed, build),
        other => panic!("{other:?}"),
    }
}

#[test]
fn adding_a_folder_records_its_version_and_leaves_it_alone() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    let item = t.item(id);
    assert_eq!(item.status, ItemStatus::Ready);
    assert_eq!((item.file_count, item.size, item.origin), (3, 100_013, None));
    let version = item.version.expect("scanned");
    assert_eq!(version.title.as_deref(), Some("V1.2.0"), "read from the version file");
    assert_eq!(item.path, folder);
    assert_folder(&folder, &game());

    assert_eq!(scanned(&t, id), (false, version.build), "the same content is the same version");
    let detail = t.engine.item(id).unwrap();
    assert_eq!(detail.versions.len(), 1);
    assert!(detail.versions[0].is_current);
    assert_eq!(t.compared(id)[0].download_bytes, Some(0));
}

#[test]
fn folders_that_must_not_be_added_are_refused() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    assert_eq!(refused(&t, &folder), ErrorKind::NotPossible);
    assert_eq!(refused(&t, &folder.join("data")), ErrorKind::NotPossible, "inside an item");
    assert_eq!(refused(&t, folder.parent().unwrap()), ErrorKind::NotPossible, "around an item");
    assert_eq!(refused(&t, &folder.join("game.bin")), ErrorKind::NotPossible, "a file of an item");
    assert_eq!(refused(&t, &t.path("nowhere")), ErrorKind::NotFound);
    assert_eq!(refused(&t, &t.inner().config.data_dir), ErrorKind::NotPossible);
    let around_data = t.inner().config.data_dir.parent().unwrap().to_owned();
    assert_eq!(refused(&t, &around_data), ErrorKind::NotPossible, "holds the app's data");
    let windows = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    assert_eq!(refused(&t, &windows), ErrorKind::NotPossible);
    let other = t.folder("Other", &Tree::new().file("a", "a"));
    let nameless = AddFolder { name: "  ".into(), ..request(&other) };
    assert_eq!(t.engine.add_folder(nameless).unwrap_err().kind(), ErrorKind::NotPossible);
    assert_eq!(t.engine.library().unwrap().len(), 1);
    assert_eq!(t.inner().jobs.active_for(id), None);
}

#[test]
fn a_single_file_is_an_item_of_its_own() {
    let t = TestEngine::new();
    let folder = t.folder("Loose", &Tree::new().file("disc.iso", random_bytes(3, 30_000)).file("note.txt", "mine"));
    let file = folder.join("disc.iso");
    let id = t.add(&file);
    let item = t.item(id);
    assert_eq!((item.path.clone(), item.file_count, item.size), (file.clone(), 1, 30_000));
    assert_eq!(item.status, ItemStatus::Ready);
    assert_eq!(refused(&t, &folder), ErrorKind::NotPossible);
    assert_eq!(refused(&t, &folder.join("note.txt")), ErrorKind::NotPossible, "one item per folder of files");
    fs::remove_file(&file).unwrap();
    assert_eq!(t.item(id).status, ItemStatus::Missing);
}

#[test]
fn inspecting_a_path_suggests_without_reading_content() {
    let t = TestEngine::new();
    let folder = t.folder("My_Project", &game().file("logs/run.log", "x"));
    let suggestion = t.engine.inspect_path(&folder).unwrap();
    assert_eq!((suggestion.name.as_str(), suggestion.is_file), ("My Project", false));
    assert_eq!(suggestion.suggested_exclusions, ["**/*.log"]);
    assert_eq!(suggestion.already_added, None);
    let id = t.add(&folder);
    assert_eq!(t.engine.inspect_path(&folder).unwrap().already_added, Some(id));
    assert!(t.engine.inspect_path(&folder.join("game.bin")).unwrap().is_file);
    assert!(t.engine.discover_games().unwrap().is_empty());
}

#[test]
fn excluded_files_are_left_out_and_shown() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game().file("saves/slot1", "progress"));
    let id = t.add(&folder);
    let before = t.item(id);
    let job = t.engine.set_exclusions(id, vec!["saves".into()]).unwrap();
    let JobOutcome::Scanned { changed, .. } = t.done(job) else { panic!() };
    assert!(changed);
    let scope = t.engine.file_scope(id).unwrap();
    assert_eq!((scope.tracked_files, scope.excluded_files, scope.patterns), (3, 1, vec!["saves".to_owned()]));
    assert_eq!(t.item(id).file_count, before.file_count - 1);
    assert_eq!(t.engine.set_exclusions(id, vec!["a[".into()]).unwrap_err().kind(), ErrorKind::NotPossible);
}

#[test]
fn checking_reads_every_file_and_marks_what_differs() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    let check = |t: &TestEngine| match t.done(t.engine.check_files(id).unwrap()) {
        JobOutcome::Checked(report) => report,
        other => panic!("{other:?}"),
    };
    let report = check(&t);
    assert!(report.is_healthy() && report.extra.is_empty());
    assert_eq!((report.checked_files, report.checked_bytes), (3, 100_013));
    assert!(t.engine.item(id).unwrap().last_checked.is_some());

    fs::write(folder.join("game.bin"), random_bytes(9, 60_000)).unwrap();
    fs::remove_file(folder.join("version.txt")).unwrap();
    fs::write(folder.join("extra"), "new").unwrap();
    let report = check(&t);
    let names = |paths: &[udm_core::RelPath]| paths.iter().map(ToString::to_string).collect::<Vec<_>>();
    assert_eq!(names(&report.modified), ["game.bin"]);
    assert_eq!(names(&report.missing), ["version.txt"]);
    assert_eq!(names(&report.extra), ["extra"]);
    assert_eq!(t.item(id).status, ItemStatus::ChangedLocally);

    let (changed, _) = scanned(&t, id);
    assert!(changed);
    assert_eq!(t.item(id).status, ItemStatus::Ready, "what is there is now the version");
    let versions = t.engine.versions(id).unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions.iter().filter(|v| v.is_current).count(), 1);
}

#[test]
fn a_watched_folder_that_changes_is_marked_without_recording() {
    let t = TestEngine::watching();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    let version = t.item(id).version;
    fs::write(folder.join("game.bin"), random_bytes(7, 61_000)).unwrap();
    t.wait_status(id, &ItemStatus::ChangedLocally);
    assert_eq!(t.item(id).version, version, "comparing records nothing");
    assert_eq!(t.engine.versions(id).unwrap().len(), 1);
    fs::write(folder.join("game.bin"), random_bytes(1, 60_000)).unwrap();
    t.wait_status(id, &ItemStatus::Ready);

    let moved = t.path("Elsewhere");
    fs::rename(&folder, &moved).unwrap();
    t.wait_status(id, &ItemStatus::Missing);
    fs::rename(&moved, &folder).unwrap();
    t.wait_status(id, &ItemStatus::Ready);
}

#[test]
fn a_change_while_the_app_was_closed_is_noticed_at_the_start() {
    let mut t = TestEngine::watching();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    t.engine.close();
    fs::write(folder.join("game.bin"), "replaced").unwrap();
    t.reopen();
    t.wait_status(id, &ItemStatus::ChangedLocally);
}

#[test]
fn an_item_follows_its_folder_only_to_the_same_content() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    let moved = t.path("Moved");
    fs::rename(&folder, &moved).unwrap();
    assert_eq!(t.item(id).status, ItemStatus::Missing);

    let other = t.folder("Other", &game().file("game.bin", "other").without("version.txt"));
    let JobState::Failed(failure) = t.finish(t.engine.relocate_item(id, &other).unwrap()) else { panic!() };
    assert_eq!(failure.kind, ErrorKind::NotPossible);
    assert!(failure.detail.contains("1 changed (for example game.bin)"), "{}", failure.detail);
    assert!(failure.detail.contains("1 missing (for example version.txt)"), "{}", failure.detail);

    t.done(t.engine.relocate_item(id, &moved).unwrap());
    let item = t.item(id);
    assert_eq!((item.path, item.status), (moved, ItemStatus::Ready));
}

#[test]
fn removing_forgets_the_item_and_touches_no_file() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    t.engine.rename_item(id, " Renamed ").unwrap();
    assert_eq!(t.item(id).name, "Renamed");
    t.engine.remove_item(id).unwrap();
    assert!(t.engine.library().unwrap().is_empty());
    assert_eq!(t.engine.item(id).unwrap_err().kind(), ErrorKind::NotFound);
    assert_folder(&folder, &game());
    t.add(&folder);
}

#[test]
fn a_missing_cache_and_store_do_not_stop_the_app_but_a_broken_database_does() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    let TestEngine { engine, config, temp } = t;
    drop(engine);
    fs::remove_dir_all(&config.cache_dir).unwrap();
    // A file where the folders should be.
    fs::write(&config.cache_dir, "in the way").unwrap();
    let engine = Engine::open(config.clone()).unwrap();
    let t = TestEngine { engine, config: config.clone(), temp };
    assert!(t.inner().cache.is_none());
    assert_eq!(t.item(id).status, ItemStatus::Ready);
    assert_eq!(t.engine.versions(id).unwrap().len(), 1);
    assert!(!scanned(&t, id).0);

    let TestEngine { engine, temp: _temp, .. } = t;
    drop(engine);
    let database = config.data_dir.join("udm.db");
    fs::write(&database, random_bytes(4, 8192)).unwrap();
    let Err(error) = Engine::open(config) else { panic!("a broken database must be reported") };
    assert_eq!(error.kind(), ErrorKind::Database);
    assert_eq!(fs::read(&database).unwrap(), random_bytes(4, 8192), "and left as it is");
}

#[test]
fn only_one_engine_at_a_time_and_dropping_the_last_one_frees_the_data() {
    let t = TestEngine::new();
    let config: EngineConfig = t.inner().config.clone();
    let Err(error) = Engine::open(config.clone()) else { panic!("locked") };
    assert_eq!(error.kind(), ErrorKind::Busy);
    let clone = Engine::clone(&t.engine);
    let TestEngine { engine, .. } = { t };
    drop(engine);
    assert!(Engine::open(config.clone()).is_err(), "a clone keeps it open");
    drop(clone);
    Engine::open(config).unwrap();
}

fn applied_manifest(t: &TestEngine, id: CollectionId) -> Arc<Manifest> {
    let item = find(t.inner(), id).unwrap();
    super::applied(t.inner(), &item).unwrap().unwrap()
}

#[test]
fn files_of_the_users_own_beside_an_installed_version_are_not_a_change() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game().file("my-notes.txt", "mine"));
    let id = t.add(&folder);
    // What an update does: the version does not know the notes.
    let next = game().file("game.bin", random_bytes(5, 50_000));
    let manifest = Arc::new(next.manifest(find(t.inner(), id).unwrap().installation.chunking));
    next.write_to(&folder);
    let found = applied_manifest(&t, id);
    let beside = notes::beside(&found, None, &manifest, &[]);
    let state = NewState { base: manifest.clone(), profile: None, applied: manifest.clone(), given: manifest.clone() };
    let build = record_state(t.inner(), id, &state, Cause::Installed { beside }, || Ok(())).unwrap();
    assert_eq!(applied_manifest(&t, id).build_id(), build);

    let compare = || {
        observe::compare(t.inner(), id).unwrap();
        t.item(id).status
    };
    assert_eq!(compare(), ItemStatus::Ready);
    fs::write(folder.join("my-notes.txt"), "edited").unwrap();
    assert_eq!(compare(), ItemStatus::Ready, "still the user's own file");
    fs::write(folder.join("new-file"), "added").unwrap();
    assert_eq!(compare(), ItemStatus::ChangedLocally);
    fs::remove_file(folder.join("new-file")).unwrap();
    assert_eq!(compare(), ItemStatus::Ready);
    fs::write(folder.join("game.bin"), "edited").unwrap();
    assert_eq!(compare(), ItemStatus::ChangedLocally);
    assert!(t.engine.versions(id).unwrap().iter().any(|v| v.dates.installed.is_some()));
}

#[test]
fn a_folder_with_an_interrupted_update_waits_for_the_user() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    // A journal that cannot be read also needs the user.
    let work = folder.join(udm_core::path::WORK_DIR).join("tx");
    let transaction = work.join(udm_core::TransactionId::new().to_string());
    fs::create_dir_all(&transaction).unwrap();
    fs::write(transaction.join("record"), "damaged").unwrap();
    assert!(udm_transactions::interrupted(&folder).map_or(true, |found| found.is_some()), "test setup");
    t.inner().items.with(id, |memory| memory.interrupted = None);
    // Also while the folder is being read in the background.
    let held = crate::jobs::hold(t.inner(), &folder).expect("free");
    let reading = std::thread::spawn(move || {
        let ctx = held.context();
        crate::testing::wait_for("being asked to stop", || ctx.check().is_err().then_some(()));
    });
    assert_eq!(t.item(id).status, ItemStatus::NeedsRecovery);
    reading.join().unwrap();
    // A safety copy waits with it.
    t.engine.set_keep_copy(id, true).unwrap();
    let why = udm_api::CopyBehind::NotMade;
    assert_eq!(t.engine.item(id).unwrap().copy, udm_api::CopyState::Behind { complete: None, why });
    assert!(t.engine.jobs().unwrap().iter().all(|job| job.kind != udm_api::JobKind::KeepCopy));
    let JobState::Failed(failure) = t.finish(t.engine.scan(id).unwrap()) else { panic!() };
    assert_eq!(failure.kind, ErrorKind::RecoveryRequired);
    // Nobody can finish or undo it, so there is nothing to wait for.
    t.engine.remove_item(id).unwrap();
    assert!(transaction.join("record").is_file(), "the folder stays as it is");
}

/// After every job somebody looks in the background, just when the user goes on
/// with the item.
#[test]
fn looking_twice_at_once_finds_no_interrupted_update() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    let item = find(t.inner(), id).unwrap();
    // As an earlier update leaves it, or there is nothing to look at.
    fs::create_dir_all(folder.join(udm_core::path::WORK_DIR).join("tx")).unwrap();
    for _ in 0..200 {
        t.inner().items.recheck_interrupted(Some(id));
        std::thread::scope(|scope| {
            let looks = [(); 8].map(|()| scope.spawn(|| needs_recovery(t.inner(), &item)));
            assert!(looks.into_iter().all(|look| !look.join().unwrap()));
        });
    }
}

#[test]
fn a_shared_item_waits_for_its_first_install_with_the_publishers_rules() {
    let t = TestEngine::new();
    let shared = CollectionId::new();
    let folder = t.path("Received");
    let scope = TrackedScope { only: None, exclude: vec!["*.log".into()] };
    let rules = || add::Rules::Shared { scope: scope.clone(), chunking: TEST_CHUNKING };
    let registration = |path| add::Registration { collection: Some(shared), name: "Shared", path, rules: rules() };
    let item = add::register(t.inner(), registration(&folder)).unwrap();
    assert_eq!((item.id(), &item.installation.scope, item.installation.chunking), (shared, &scope, TEST_CHUNKING));
    assert!(!folder.exists(), "nothing is created before the first install");
    let again = add::register(t.inner(), registration(&t.path("Second"))).unwrap_err();
    assert_eq!(again.kind(), ErrorKind::NotPossible, "one folder per item");

    assert_eq!(t.item(shared).status, ItemStatus::Missing, "nobody offers anything");
    offer(&t, shared, &game());
    let ItemStatus::OtherVersionAvailable { version, relationship, download_bytes } = t.item(shared).status else {
        panic!("{:?}", t.item(shared).status)
    };
    assert_eq!(version.build, game().manifest(TEST_CHUNKING).build_id());
    assert_eq!(relationship, udm_api::Relationship::Unknown);
    let bytes =
        download_bytes.unwrap_or_else(|| wait_for("the size", || t.engine.versions(shared).unwrap()[0].download_bytes));
    assert_eq!(bytes, 100_013, "everything");
    assert_eq!(t.engine.versions(shared).unwrap()[0].availability, udm_api::Availability::Unavailable);

    // An existing copy is scanned with the same rules.
    game().file("run.log", "x").write_to(&folder);
    let item = find(t.inner(), shared).unwrap();
    t.done(scan::start(t.inner(), &item));
    let item = t.item(shared);
    assert_eq!((item.status, item.version.unwrap().build), (ItemStatus::Ready, version.build));
}

/// What sharing stores when somebody offers a build.
fn offer(t: &TestEngine, id: CollectionId, tree: &Tree) {
    let db = &t.inner().db;
    let manifest = tree.manifest(TEST_CHUNKING);
    let device = Device { id: DeviceId([1; 32]), name: "Alex".into(), friend: true, blocked: false, last_seen: None };
    db.batch(|| {
        db.save_device(&device)?;
        db.put_manifest(&manifest)?;
        db.record_version(id, manifest.build_id(), VersionEvent::Seen, 1)?;
        db.set_offers(id, device.id, &[manifest.build_id()], 1)
    })
    .unwrap();
}

#[test]
fn a_folder_changed_under_add_ons_keeps_their_originals_in_the_base() {
    let chunking = udm_core::testkit::TEST_CHUNKING;
    let manifest = |tree: &Tree| tree.manifest(chunking);
    let base = Tree::new().file("replaced", "original").file("removed", "gone later").file("kept", "1");
    // The add-on replaced one file, added one and removed one.
    let applied = Tree::new().file("replaced", "modded").file("added", "mod").file("kept", "1");
    // A launcher then updated one file, added one and left the add-on alone.
    let found = Tree::new().file("replaced", "modded").file("added", "mod").file("kept", "2").file("new", "n");
    let scope = udm_core::TrackedScope::everything().compile().unwrap();
    let result = base_from_scan(&manifest(&found), &manifest(&applied), &manifest(&base), &scope).unwrap();
    let expected =
        Tree::new().file("replaced", "original").file("removed", "gone later").file("kept", "2").file("new", "n");
    assert_eq!(result, manifest(&expected));

    // What a program wrote over the add-on's files is not the version's either.
    // A file that an add-on removed and that is back is.
    let found = Tree::new()
        .file("replaced", "patched since")
        .file("added", "its own settings")
        .file("removed", "back")
        .file("kept", "1");
    let result = base_from_scan(&manifest(&found), &manifest(&applied), &manifest(&base), &scope).unwrap();
    let expected = Tree::new().file("replaced", "original").file("removed", "back").file("kept", "1");
    assert_eq!(result, manifest(&expected));

    // What the add-ons still stand for: what they gave where the program changed
    // it, not where the original is back or the file is gone.
    let given = still_given(&manifest(&found), &manifest(&applied), &manifest(&base)).unwrap();
    let expected =
        Tree::new().file("replaced", "modded").file("added", "mod").file("removed", "back").file("kept", "1");
    assert_eq!(given, manifest(&expected));
    let found = Tree::new().file("replaced", "original").file("kept", "1");
    let given = still_given(&manifest(&found), &manifest(&applied), &manifest(&base)).unwrap();
    assert_eq!(given, manifest(&found));
}

#[test]
fn damage_that_leaves_size_and_times_alone_is_found_and_not_forgotten() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    // The cache believes that the file as it is now has its old content: what
    // a failing disk leaves behind.
    let old = applied_manifest(&t, id);
    let damaged = Tree::new().file("game.bin", random_bytes(99, 60_000));
    damaged.write_to(&folder);
    let mut file = old.files.iter().find(|file| file.path.as_str() == "game.bin").unwrap().clone();
    let stamp = udm_platform::SafeRoot::open(&folder).unwrap().stamp(&file.path).unwrap();
    let entry =
        CacheEntry { path: file.path.clone(), stamp, hash: file.hash, chunks: std::mem::take(&mut file.chunks) };
    t.inner().cache.as_ref().unwrap().store(&folder, old.chunking, &[entry]).unwrap();
    observe::compare(t.inner(), id).unwrap();
    assert_eq!(t.item(id).status, ItemStatus::Ready, "test setup: a scan does not see it");

    let JobOutcome::Checked(report) = t.done(t.engine.check_files(id).unwrap()) else { panic!() };
    assert_eq!(report.modified.len(), 1);
    assert_eq!(t.item(id).status, ItemStatus::ChangedLocally);
    let (changed, build) = scanned(&t, id);
    assert!(changed, "a scan now reads the file");
    assert_ne!(build, old.build_id());
}

#[test]
fn whether_a_folder_had_changed_is_known_right_after_the_start() {
    let mut t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    fs::write(folder.join("game.bin"), "edited").unwrap();
    t.done(t.engine.check_files(id).unwrap());
    t.reopen();
    assert_eq!(t.item(id).status, ItemStatus::ChangedLocally, "without comparing again");
    t.done(t.engine.scan(id).unwrap());
    t.reopen();
    assert_eq!(t.item(id).status, ItemStatus::Ready);

    // Leaving out files that the version does not have changes nothing about it.
    fs::write(folder.join("game.log"), "started").unwrap();
    t.done(t.engine.check_files(id).unwrap());
    assert_eq!(t.item(id).status, ItemStatus::ChangedLocally);
    t.done(t.engine.leave_out(id, vec!["game.log".into()]).unwrap());
    t.reopen();
    assert_eq!(t.item(id).status, ItemStatus::Ready);
}

#[test]
fn a_folder_that_is_missing_at_the_start_is_noticed_when_it_returns() {
    let mut t = TestEngine::watching();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    let away = t.path("Away");
    t.engine.close();
    fs::rename(&folder, &away).unwrap();
    t.reopen();
    assert_eq!(t.item(id).status, ItemStatus::Missing);
    fs::write(away.join("game.bin"), "edited while it was away").unwrap();
    fs::rename(&away, &folder).unwrap();
    t.wait_status(id, &ItemStatus::ChangedLocally);
}

#[test]
fn a_first_scan_that_never_ran_is_made_up_for_at_the_next_start() {
    let mut t = TestEngine::watching();
    let folder = t.folder("Game", &game());
    let held = jobs::hold(t.inner(), &folder).unwrap();
    let (id, job) = t.engine.add_folder(request(&folder)).unwrap();
    t.engine.cancel_job(job).unwrap();
    drop(held);
    assert_eq!(t.item(id).status, ItemStatus::Preparing);
    t.reopen();
    t.wait_status(id, &ItemStatus::Ready);
}

#[test]
fn a_comparison_that_met_a_job_is_made_after_it() {
    let t = TestEngine::watching();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    let (go, wait) = std::sync::mpsc::channel::<()>();
    // It does not say which item it is about.
    let spec = JobSpec::new(JobKind::Export, "other").folder(&folder);
    let job = jobs::start(t.inner(), spec, move |_, _| {
        wait.recv().unwrap();
        Ok(JobOutcome::Done)
    });
    fs::write(folder.join("game.bin"), "edited").unwrap();
    assert!(observe::compare(t.inner(), id).unwrap().is_none(), "the folder is in use");
    go.send(()).unwrap();
    t.done(job);
    t.wait_status(id, &ItemStatus::ChangedLocally);
}

#[test]
fn a_watched_single_file_is_compared_too() {
    let t = TestEngine::watching();
    let folder = t.folder("Loose", &Tree::new().file("disc.iso", random_bytes(3, 30_000)));
    let file = folder.join("disc.iso");
    let id = t.add(&file);
    fs::write(folder.join("other.txt"), "not part of it").unwrap();
    fs::write(&file, random_bytes(4, 30_000)).unwrap();
    t.wait_status(id, &ItemStatus::ChangedLocally);
    fs::write(&file, random_bytes(3, 30_000)).unwrap();
    t.wait_status(id, &ItemStatus::Ready);
}

#[test]
fn items_added_at_the_same_moment_never_overlap() {
    let t = TestEngine::new();
    let mut path = t.folder("Deep", &Tree::new().file("a/b/c/d/e/f/g/h.bin", "x"));
    let mut paths = vec![path.clone()];
    for name in ["a", "b", "c", "d", "e", "f", "g"] {
        path = path.join(name);
        paths.push(path.clone());
    }
    let added = std::thread::scope(|scope| {
        let threads: Vec<_> = paths.iter().map(|path| scope.spawn(|| t.engine.add_folder(request(path)))).collect();
        threads.into_iter().filter_map(|thread| thread.join().unwrap().ok()).count()
    });
    assert_eq!(added, 1);
    assert_eq!(t.engine.library().unwrap().len(), 1);
}

#[test]
fn a_folder_moved_in_the_middle_of_an_update_is_recognised() {
    let mut t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    let next = game().file("game.bin", random_bytes(5, 50_000)).file("new.bin", random_bytes(6, 9_000));
    t.crash_in(Phase::Installing);
    let failed = switch(&t, id, Switch::to(&next));
    assert!(matches!(failed, JobState::Failed(_)), "{failed:?}");
    t.reopen();
    assert_eq!(t.item(id).status, ItemStatus::NeedsRecovery);
    let moved = t.path("Moved");
    fs::rename(&folder, &moved).unwrap();
    t.done(t.engine.relocate_item(id, &moved).unwrap());
    assert_eq!(t.item(id).status, ItemStatus::NeedsRecovery);

    // Nobody else can claim such a folder.
    let other = t.add(&t.folder("Other", &Tree::new().file("a", "a")));
    fs::remove_dir_all(t.path("Other")).unwrap();
    t.engine.remove_item(id).unwrap_err();
    let away = t.path("Away");
    fs::rename(&moved, &away).unwrap();
    let JobState::Failed(failure) = t.finish(t.engine.relocate_item(other, &away).unwrap()) else { panic!() };
    assert_eq!(failure.kind, ErrorKind::RecoveryRequired);
}

#[test]
fn a_launcher_update_under_add_ons_changes_the_version_and_keeps_the_originals() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    let profile = t.inner().db.create_profile(id, "Modded", &[]).unwrap();
    let modded = game()
        .without("mods/")
        .file("game.bin", random_bytes(20, 30_000))
        .file("mods/extra.pak", random_bytes(21, 5_000));
    let state = switch(&t, id, Switch { base: Some(&game()), profile: Some(profile), ..Switch::to(&modded) });
    assert!(matches!(state, JobState::Completed(_)), "{state:?}");
    let before = t.item(id);
    assert_eq!((before.status, before.active_profile.as_deref()), (ItemStatus::Ready, Some("Modded")));
    assert_eq!(before.version.unwrap().build, game().manifest(TEST_CHUNKING).build_id(), "the version is the base");

    fs::write(folder.join("data/levels.pak"), random_bytes(30, 41_000)).unwrap();
    let (changed, build) = scanned(&t, id);
    assert!(changed);
    let expected = game().file("data/levels.pak", random_bytes(30, 41_000)).manifest(TEST_CHUNKING);
    assert_eq!(build, expected.build_id(), "the original files of the add-on belong to the version");
    let after = t.item(id);
    assert_eq!((after.status, after.active_profile.as_deref()), (ItemStatus::Ready, Some("Modded")));
}

#[test]
fn a_crash_between_the_notes_and_the_database_changes_nothing() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    fs::write(folder.join("mine.txt"), "mine").unwrap();
    let next = game().file("game.bin", random_bytes(5, 50_000));
    assert!(matches!(switch(&t, id, Switch::to(&next)), JobState::Completed(_)));
    let status = || {
        observe::compare(t.inner(), id).unwrap();
        t.item(id).status
    };
    assert_eq!(status(), ItemStatus::Ready, "the user's own file is not a change");

    // Now the notes for another version are written, and the version is not.
    let item = find(t.inner(), id).unwrap().installation;
    let own = vec![RelPath::parse("theirs.txt").unwrap()];
    notes::expect(t.inner(), item.id, item.applied_build, BuildId([9; 32]), own).unwrap();
    assert_eq!(status(), ItemStatus::Ready, "still known");
    fs::write(folder.join("theirs.txt"), "new").unwrap();
    assert_eq!(status(), ItemStatus::ChangedLocally, "they say nothing about this version");
}

#[test]
fn a_steam_game_is_found_named_and_left_alone_while_steam_updates_it() {
    let t = TestEngine::watching();
    let apps = t.path("Library").join("steamapps");
    let folder = apps.join("common").join("Game");
    fs::create_dir_all(t.temp.path().join("steam/steamapps")).unwrap();
    fs::create_dir_all(&folder).unwrap();
    let library = t.path("Library").display().to_string().replace('\\', "\\\\");
    let list = format!("\"libraryfolders\" {{ \"0\" {{ \"path\" \"{library}\" }} }}");
    fs::write(t.temp.path().join("steam/steamapps/libraryfolders.vdf"), list).unwrap();
    let steam_says = |flags: u32| {
        let text = format!(
            "\"AppState\" {{ \"appid\" \"10\" \"name\" \"The Game\" \"installdir\" \"Game\" \
             \"StateFlags\" \"{flags}\" \"buildid\" \"1234567\" \"LastUpdated\" \"1700000000\" }}"
        );
        fs::write(apps.join("appmanifest_10.acf"), text).unwrap();
    };
    steam_says(4);
    game().without("version.txt").write_to(&folder);

    let found = t.engine.discover_games().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].name.as_str(), &found[0].path, found[0].already_added), ("The Game", &folder, false));
    assert_eq!(t.engine.inspect_path(&folder).unwrap().name, "The Game");
    let id = t.add(&folder);
    assert!(t.engine.discover_games().unwrap()[0].already_added);
    assert_eq!(t.item(id).origin.as_deref(), Some("Steam"));
    // When Steam last touched the folder is not when the version was released.
    let version = &t.engine.versions(id).unwrap()[0];
    let dates = &version.dates;
    assert!(dates.released.as_ref().is_none_or(|date| date.confidence < udm_core::Confidence::Detected), "{dates:?}");
    assert_eq!((dates.installed, dates.shared), (None, None), "{dates:?}");
    assert_eq!(dates.headline().kind, udm_api::DateKind::FirstSeen);

    steam_says(1026);
    fs::write(folder.join("game.bin"), "half an update").unwrap();
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(t.item(id).status, ItemStatus::Ready, "it is not finished");
    steam_says(4);
    t.wait_status(id, &ItemStatus::ChangedLocally);
}

#[test]
fn a_folder_is_recognised_however_it_is_written() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    let shouted = std::path::PathBuf::from(folder.display().to_string().to_uppercase());
    let found = |path: &std::path::Path| super::at(t.inner(), path).unwrap().map(|item| item.id());
    assert_eq!((found(&shouted), found(&folder.join("data"))), (Some(id), None));

    // A patch may change a folder that is not in the library, but not part of
    // one that is, or a system folder.
    let outside = t.folder("Outside", &Tree::new().file("a", "a"));
    assert_eq!(add::check_outside(t.inner(), &outside).unwrap(), outside);
    for refused in [folder.join("data"), shouted, std::env::var_os("SystemRoot").unwrap().into()] {
        assert_eq!(add::check_outside(t.inner(), &refused).unwrap_err().kind(), ErrorKind::NotPossible);
    }
}

#[test]
fn losing_the_folder_with_kept_versions_costs_only_those() {
    let mut t = TestEngine::new();
    let folder = t.folder("Game", &game());
    let id = t.add(&folder);
    let next = game().file("game.bin", random_bytes(5, 50_000));
    assert!(matches!(switch(&t, id, Switch::to(&next)), JobState::Completed(_)));
    t.engine.close();
    fs::remove_dir_all(t.config.cache_dir.join("history")).unwrap();
    t.reopen();
    assert_eq!(t.item(id).status, ItemStatus::Ready);
    assert_eq!(t.engine.versions(id).unwrap().len(), 2);
    assert!(!scanned(&t, id).0);

    t.inner().start_store_over(&t.config.cache_dir.join("history")).unwrap();
    let old = game().manifest(TEST_CHUNKING).build_id();
    let version = t.compared(id).into_iter().find(|version| version.build == old).unwrap();
    assert_eq!(version.availability, udm_api::Availability::Unavailable, "and says so");
    let state = switch(&t, id, Switch::to(&game()));
    assert!(matches!(state, JobState::Completed(_)), "it works again: {state:?}");
    assert_eq!(t.inner().db.kept_versions(id).unwrap().len(), 1);
}

/// After an update nothing it wrote is read again, neither by the next scan nor
/// after the next start: with large files that would take minutes. Whoever
/// changes such a file is noticed all the same.
#[test]
fn what_an_update_wrote_is_not_read_again() {
    let mut t = TestEngine::new();
    let (one, two) = (game(), game().file("data/new.pak", random_bytes(41, 50_000)).file("game.exe", "version 2"));
    let folder = t.folder("Game", &one);
    let id = t.add(&folder);
    let other = t.folder("other", &two);
    let output = t.path("two.udmpatch");
    let patch = CreatePatch {
        new: PatchTarget::Folder(other),
        base: PatchBase::KnownVersion { item: id, build: one.manifest(TEST_CHUNKING).build_id() },
        output: output.clone(),
        preset: Preset::Fast,
        label: None,
        notes: String::new(),
    };
    t.done(t.engine.create_patch(patch).unwrap());
    let source = UpdateSource::Patch { file: output, folder: folder.clone() };
    let JobOutcome::Preview(shown) = t.done(t.engine.preview_update(source).unwrap()) else { panic!() };
    let request = InstallRequest { preview: shown.id, keep_previous: true, conflicts: ConflictChoice::Stop };
    t.done(t.engine.install(request).unwrap());

    let read_files = |t: &TestEngine| {
        let engine = t.inner();
        let item = find(engine, id).unwrap();
        let scope = super::scope(engine, &item).unwrap();
        let cache = engine.cache.as_ref().map(|cache| cache as &dyn ScanCache);
        let options = ScanOptions { scope: &scope, chunking: item.installation.chunking, cache };
        let found = udm_manifest::scan(&folder, &options, &OpContext::detached()).unwrap();
        (found.stats.read_files, found.manifest)
    };
    // The files of the test are too young for the scan to remember them, those
    // of the update are not.
    let same = one.0.iter().filter(|(path, bytes)| two.0.get(*path) == Some(bytes)).count() as u64;
    let (read, found) = read_files(&t);
    assert!(read <= same, "{read} files were read, {same} are not of the update");
    assert_eq!(found.build_id(), two.manifest(TEST_CHUNKING).build_id());
    t.reopen();
    assert!(read_files(&t).0 <= same);
    fs::write(folder.join("game.exe"), "VERSION 2").unwrap();
    assert_ne!(read_files(&t).1.build_id(), found.build_id());
}

#[test]
fn what_differs_and_whether_steam_updated_the_program_is_told() {
    let t = TestEngine::new();
    let apps = t.path("Library").join("steamapps");
    let folder = apps.join("common").join("Game");
    fs::create_dir_all(&folder).unwrap();
    let steam_has = |build: u32| {
        let text = format!(
            "\"AppState\" {{ \"appid\" \"10\" \"name\" \"The Game\" \"installdir\" \"Game\" \
             \"StateFlags\" \"4\" \"buildid\" \"{build}\" }}"
        );
        fs::write(apps.join("appmanifest_10.acf"), text).unwrap();
    };
    steam_has(100);
    game().file("users/save.dat", "1").file("users/settings.lua", "1").write_to(&folder);
    let id = t.add(&folder);
    let changes = || t.engine.item(id).unwrap().changes;
    let compare = || observe::compare(t.inner(), id).unwrap();
    assert!(changes().is_none());

    fs::write(folder.join("users/save.dat"), "22").unwrap();
    fs::write(folder.join("users/settings.lua"), "333").unwrap();
    compare();
    let told = changes().unwrap();
    assert_eq!((told.files.count, told.files.bytes, told.updated_by), (2, 5, None));
    assert_eq!(
        told.files.examples.iter().map(RelPath::as_str).collect::<Vec<_>>(),
        ["users/save.dat", "users/settings.lua"]
    );
    assert_eq!(told.leave_out, ["users/**"]);
    assert!(t.engine.item(id).unwrap().item.status == ItemStatus::ChangedLocally, "nothing is left out by itself");

    steam_has(101);
    assert_eq!(changes().unwrap().updated_by.as_deref(), Some("Steam"));
    // Recorded as a new version, nothing differs and Steam's build is this one.
    scanned(&t, id);
    assert!(changes().is_none());
    fs::write(folder.join("users/save.dat"), "4444").unwrap();
    compare();
    assert_eq!(changes().unwrap().updated_by, None);
    // As it was again.
    fs::write(folder.join("users/save.dat"), "22").unwrap();
    compare();
    assert!(changes().is_none());
}

#[test]
fn leaving_out_keeps_the_version_and_can_be_taken_back_exactly() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game().file("saves/slot1", "one"));
    let id = t.add(&folder);
    let detail = || t.engine.item(id).unwrap();
    let current = || detail().versions.into_iter().find(|version| version.is_current).unwrap();
    let before = current();
    let edit = udm_api::VersionEdit { name: Some("Season 3".into()), ..Default::default() };
    t.engine.edit_version(id, before.build, edit).unwrap();

    // The program saves, and something else differs too.
    fs::write(folder.join("saves/slot1"), "played").unwrap();
    fs::write(folder.join("saves/slot2"), "new").unwrap();
    fs::write(folder.join("version.txt"), "edited").unwrap();
    observe::compare(t.inner(), id).unwrap();
    assert_eq!(detail().changes.unwrap().files.count, 3);
    let on_disk = udm_core::testkit::Tree::read_from(&folder);

    t.done(t.engine.leave_out(id, vec!["saves/**".into()]).unwrap());
    let left = current();
    assert_ne!(left.build, before.build);
    assert_eq!(left.title.as_deref(), Some("Season 3"), "it keeps its name");
    assert_eq!(detail().versions.len(), 1, "the version it was is not listed beside it");
    let changes = detail().changes.expect("the other file still differs");
    assert_eq!((changes.files.count, changes.files.examples[0].as_str()), (1, "version.txt"));
    assert_eq!(t.engine.file_scope(id).unwrap().patterns, ["saves/**"]);
    assert_eq!(on_disk, udm_core::testkit::Tree::read_from(&folder), "no file is touched");

    t.done(t.engine.leave_out(id, Vec::new()).unwrap());
    assert_eq!(current().build, before.build, "the very version of before");
    assert_eq!(current().title.as_deref(), Some("Season 3"));
    assert_eq!(detail().versions.len(), 1);
    assert!(t.engine.file_scope(id).unwrap().patterns.is_empty());
    assert_eq!(detail().changes.unwrap().files.count, 3);
    assert_eq!(on_disk, udm_core::testkit::Tree::read_from(&folder));
}

#[test]
fn leaving_out_all_that_differs_leaves_nothing_changed() {
    let t = TestEngine::new();
    let folder = t.folder("Game", &game().file("saves/slot1", "one"));
    let id = t.add(&folder);
    fs::write(folder.join("saves/slot1"), "played").unwrap();
    observe::compare(t.inner(), id).unwrap();
    assert_eq!(t.item(id).status, ItemStatus::ChangedLocally);
    t.done(t.engine.leave_out(id, vec!["saves/**".into()]).unwrap());
    assert_eq!(t.item(id).status, ItemStatus::Ready);
    assert!(t.engine.item(id).unwrap().changes.is_none());
}
