//! Trying a task again, putting it out of sight, removing one kept version,
//! looking at an add-on before it is made, and what an update leaves and says.

mod updates_support;

use std::fs;
use std::os::windows::fs::OpenOptionsExt;

use udm_api::{
    Availability, Backend, ConflictChoice, Event, ImportChange, ImportPackage, JobId, JobInfo, JobOutcome, JobState,
    PackageSource,
};
use udm_core::testkit::{Tree, random_bytes};
use udm_core::{ErrorKind, Phase, RelPath};
use udm_engine::testing::{TestEngine, assert_folder};
use updates_support::*;

fn job(t: &TestEngine, id: JobId) -> Option<JobInfo> {
    t.engine.jobs().unwrap().into_iter().find(|job| job.id == id)
}

fn removed(events: &mut udm_api::EventReceiver) -> Vec<JobId> {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match event {
            Event::JobsRemoved(ids) => Some(ids),
            _ => None,
        })
        .flatten()
        .collect()
}

#[test]
fn a_failed_task_is_done_again_or_put_out_of_sight() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let (app, away) = (t.path("App"), t.path("Away"));
    fs::rename(&app, &away).unwrap();
    let first = t.engine.scan(id).unwrap();
    assert_eq!(failure(t.finish(first)), ErrorKind::NotFound);
    let second = t.engine.scan(id).unwrap();
    t.finish(second);
    assert!(job(&t, first).unwrap().can_retry);

    let mut events = t.engine.subscribe();
    fs::rename(&away, &app).unwrap();
    let again = t.engine.retry_job(first).unwrap();
    assert!(matches!(t.done(again), JobOutcome::Scanned { .. }));
    assert!(job(&t, first).is_none(), "the new task replaces it");
    assert_eq!(removed(&mut events), [first]);
    assert!(!job(&t, again).unwrap().can_retry, "there is nothing to try again");
    assert_eq!(t.engine.retry_job(again).unwrap_err().kind(), ErrorKind::NotPossible);

    t.engine.dismiss_job(second).unwrap();
    assert!(job(&t, second).is_none());
    assert_eq!(removed(&mut events), [second]);
    assert_eq!(t.engine.dismiss_job(second).unwrap_err().kind(), ErrorKind::NotFound);

    let finished = t.engine.jobs().unwrap().len();
    t.engine.clear_finished_jobs().unwrap();
    let gone = removed(&mut events);
    assert_eq!(gone.len(), finished);
    assert!(gone.contains(&again));
}

/// Keeps every other program out of a file.
fn lock(path: &std::path::Path) -> fs::File {
    fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap()
}

#[test]
fn a_retried_install_goes_on_only_if_it_would_do_what_was_shown() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let source = from_patch(&t, "up", &version(1), &version(2));
    let app = t.path("App");
    let fail = || {
        let shown = preview(&t, source.clone());
        let held = lock(&app.join("app.exe"));
        let first = t.engine.install(request(&shown, true, ConflictChoice::Stop)).unwrap();
        assert_eq!(failure(t.finish(first)), ErrorKind::FileInUse);
        drop(held);
        let info = job(&t, first).unwrap();
        let update = info.update.expect("what it was asked to do");
        assert_eq!((update.to.build, update.full_size), (build(&version(2)), shown.full_size));
        assert!(info.can_retry);
        first
    };

    // Somebody changed a file of the update in between.
    let first = fail();
    fs::write(app.join("app.exe"), "changed by hand").unwrap();
    let again = t.engine.retry_job(first).unwrap();
    assert_eq!(failure(t.finish(again)), ErrorKind::SourceChanged);
    assert!(!job(&t, again).unwrap().can_retry, "it would come to the same again");
    assert!(job(&t, again).unwrap().update.is_some());
    assert_eq!(fs::read_to_string(app.join("app.exe")).unwrap(), "changed by hand");
    version(1).write_to(&app);

    let first = fail();
    let again = t.engine.retry_job(first).unwrap();
    assert!(matches!(t.done(again), JobOutcome::Installed(_)));
    assert_folder(&app, &version(2));
    assert_eq!(current(&t, id), build(&version(2)));
}

#[test]
fn one_kept_version_is_removed_and_its_description_stays() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let update = from_patch(&t, "up", &version(1), &version(2));
    install(&t, &preview(&t, update));
    let (one, two) = (build(&version(1)), build(&version(2)));
    let kind = |build| t.engine.remove_kept_version(id, build).unwrap_err().kind();
    assert_eq!(kind(two), ErrorKind::Busy);
    assert_eq!(kind(build(&version(7))), ErrorKind::NotFound);
    t.engine.set_version_pinned(id, one, true).unwrap();

    let job = t.engine.remove_kept_version(id, one).unwrap();
    let JobOutcome::CleanedUp { freed_bytes } = t.done(job) else { panic!("not cleaned up") };
    assert!(freed_bytes > 0);
    let versions = t.engine.versions(id).unwrap();
    let old = versions.iter().find(|version| version.build == one).expect("still in the history");
    assert!(!matches!(old.availability, Availability::Offline | Availability::Installed));
    assert!(!old.pinned);
    assert_eq!(kind(one), ErrorKind::NotFound);
}

#[test]
fn an_add_on_is_looked_at_before_it_is_made() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let overlay = Tree::new()
        .file("common.dat", "replaced")
        .file("mods/new.dat", random_bytes(5, 3_000))
        .file("saves/slot1.bin", "progress")
        .file("user.ini", "volume=3");
    let folder = t.folder("Better maps", &overlay);
    let look = |from: PackageSource| match t.done(t.engine.preview_import(id, from).unwrap()) {
        JobOutcome::ImportPreview(preview) => *preview,
        other => panic!("not a preview: {other:?}"),
    };
    let shown = look(PackageSource::Folder(folder.clone()));
    assert_eq!(shown.suggested_name, "Better maps");
    let files: Vec<_> =
        shown.files.iter().map(|file| (file.path.as_str(), file.change, file.bytes, file.looks_private)).collect();
    assert_eq!(
        files,
        [
            ("common.dat", ImportChange::Replaced, 8, false),
            ("mods/new.dat", ImportChange::Added, 3_000, false),
            ("saves/slot1.bin", ImportChange::Added, 8, true),
            ("user.ini", ImportChange::Added, 8, true),
        ]
    );
    assert!(t.engine.packages(id).unwrap().is_empty(), "nothing is stored");

    let request = |from: PackageSource, leave_out: &[&str]| ImportPackage {
        item: id,
        name: "Maps".into(),
        from,
        leave_out: leave_out.iter().map(|path| RelPath::parse(path).unwrap()).collect(),
    };
    let from = PackageSource::Folder(folder);
    let kept = request(from.clone(), &["saves/slot1.bin", "user.ini"]);
    let JobOutcome::PackageImported(package) = t.done(t.engine.import_package(kept).unwrap()) else {
        panic!("no add-on")
    };
    let out = t.path("maps.udmpkg");
    t.done(t.engine.export_package(package, &out).unwrap());
    let file = PackageSource::File(out);
    let inside: Vec<_> = look(file.clone()).files.iter().map(|file| file.path.to_string()).collect();
    assert_eq!(inside, ["common.dat", "mods/new.dat"]);
    let refused = t.engine.import_package(request(file, &["common.dat"])).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::NotPossible);

    let everything = ["common.dat", "mods/new.dat", "saves/slot1.bin", "user.ini"];
    let job = t.engine.import_package(request(from, &everything)).unwrap();
    assert_eq!(failure(t.finish(job)), ErrorKind::NotPossible);
    let same = t.folder("same", &version(1));
    assert!(look(PackageSource::ModifiedCopy(same)).files.is_empty());
}

#[test]
fn a_picked_path_is_looked_at_without_being_read() {
    let t = TestEngine::new();
    let empty = t.folder("empty", &Tree::new());
    let full = t.folder("full", &version(1));
    assert!(t.engine.inspect_path(&empty).unwrap().is_empty);
    assert!(!t.engine.inspect_path(&full).unwrap().is_empty);
    assert!(!t.engine.inspect_path(&full.join("app.exe")).unwrap().is_empty);
    assert_eq!(t.engine.inspect_path(&t.path("nowhere")).unwrap_err().kind(), ErrorKind::NotFound);
}

#[test]
fn the_time_of_an_update_is_estimated_once_something_was_measured() {
    let t = TestEngine::new();
    let of = |seed| Tree::new().file("big.bin", random_bytes(seed, 9 << 20));
    let id = item(&t, &of(1));
    let first = from_patch(&t, "up", &of(1), &of(2));
    let shown = preview(&t, first);
    assert_eq!(shown.estimated_seconds, None, "nothing has been measured");
    install(&t, &shown);
    let back = preview(&t, kept_version(id, &of(1)));
    assert!(back.estimated_seconds.is_some_and(|seconds| seconds > 0), "{:?}", back.estimated_seconds);
}

#[test]
fn an_update_journal_that_cannot_be_read_is_still_shown() {
    let mut t = TestEngine::new();
    let id = item(&t, &version(1));
    let source = from_patch(&t, "up", &version(1), &version(2));
    let shown = preview(&t, source);
    t.crash_in(Phase::Installing);
    let job = t.engine.install(request(&shown, true, ConflictChoice::Stop)).unwrap();
    assert!(matches!(t.finish(job), JobState::Failed(_)));
    t.reopen();
    let journals = t.path("App").join(".udm").join("tx");
    for transaction in fs::read_dir(journals).unwrap() {
        fs::write(transaction.unwrap().path().join("record"), "damaged").unwrap();
    }

    let waiting = t.engine.interrupted_updates().unwrap();
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0].item, Some(id));
    assert!(!waiting[0].can_continue && !waiting[0].can_restore);
}
