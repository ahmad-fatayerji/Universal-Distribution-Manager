//! The same shell over the real engine, in temporary folders: what a person does,
//! and then what is on disk.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _};
use gpui_kit::{AppContext as _, MouseButton, TestAppContext, VisualTestContext};
use udm_api::{
    Backend as _, BuildId, CollectionId, CreatePatch, JobInfo, JobKind, JobOutcome, JobState, PatchBase, PatchSummary,
    PatchTarget, Preset, RetentionPolicy, UpdateSource,
};
use udm_core::Phase;
use udm_core::testkit::{Tree, random_bytes};
use udm_engine::Engine;
use udm_engine::testing::{TestEngine, assert_folder};

use crate::backend::Lifecycle;
use crate::nav::{Dialog, ItemTab, PatchSides, Place};
use crate::shell::{Start, View};
use crate::testing::App;

mod ends;
mod launcher;
mod sharing;
mod space;

type Real = App<Engine>;

fn v1() -> Tree {
    Tree::new()
        .file("game.exe", random_bytes(1, 40_000))
        .file("data/level.pak", random_bytes(2, 90_000))
        .file("data/old.bin", random_bytes(3, 20_000))
        .file("data/renamed-before.bin", random_bytes(4, 30_000))
}

/// One file changed, one added, one removed and one renamed.
fn v2() -> Tree {
    let mut level = random_bytes(2, 90_000);
    level[10_000..12_000].copy_from_slice(&random_bytes(9, 2_000));
    Tree::new()
        .file("game.exe", random_bytes(1, 40_000))
        .file("data/level.pak", level)
        .file("data/new.bin", random_bytes(5, 25_000))
        .file("data/renamed-after.bin", random_bytes(4, 30_000))
}

async fn open(cx: &mut TestAppContext, t: &TestEngine) -> Real {
    cx.executor().allow_parking();
    App::over(cx, t.engine.clone(), Start::default(), 1120.0, 900.0).await
}

/// Of each job. One that leaves the processor to others takes as long as they are busy:
/// only standing still says that something is wrong.
fn bytes_done(app: &Real) -> Vec<Option<u64>> {
    let done = |job: JobInfo| match job.state {
        JobState::Running(live) | JobState::Paused(live) => Some(live.progress.done_bytes),
        _ => None,
    };
    app.backend.jobs().unwrap_or_default().into_iter().map(done).collect()
}

/// Lets the engine's threads work until `done` says so.
#[track_caller]
fn wait(app: &Real, cx: &mut TestAppContext, what: &str, mut done: impl FnMut(&Real, &mut TestAppContext) -> bool) {
    let end = Instant::now() + Duration::from_secs(900);
    let (mut last, mut deadline) = (None, end);
    loop {
        cx.run_until_parked();
        if done(app, cx) {
            return;
        }
        let bytes = bytes_done(app);
        if Some(&bytes) != last.as_ref() {
            (last, deadline) = (Some(bytes), end.min(Instant::now() + Duration::from_secs(180)));
        }
        if Instant::now() >= deadline {
            panic!("waited in vain for {what}: {:?}\non screen: {:?}", app.backend.jobs(), app.labels(cx));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[track_caller]
fn wait_for_button(app: &Real, cx: &mut TestAppContext, label: &str) {
    wait(app, cx, label, |app, cx| app.find(cx, label).is_some_and(|button| button.disabled() != Some(true)));
}

/// The state of the latest job of this kind, once it has ended.
#[track_caller]
fn ended(app: &Real, cx: &mut TestAppContext, kind: JobKind) -> JobState {
    let latest = |app: &Real| {
        let jobs = app.backend.jobs().expect("jobs");
        jobs.into_iter().find(|job| job.kind == kind && !job.state.is_active()).map(|job| job.state)
    };
    wait(app, cx, "the job to end", |app, _| latest(app).is_some());
    let state = latest(app).expect("just seen");
    app.act(cx, |_, _| ());
    state
}

#[track_caller]
fn done(app: &Real, cx: &mut TestAppContext, kind: JobKind) -> JobOutcome {
    match ended(app, cx, kind) {
        JobState::Completed(outcome) => outcome,
        other => panic!("the job did not succeed: {other:?}"),
    }
}

#[track_caller]
fn patch_of(app: &Real, cx: &mut TestAppContext) -> PatchSummary {
    match done(app, cx, JobKind::CreatePatch) {
        JobOutcome::PatchCreated(patch) => patch,
        other => panic!("no patch: {other:?}"),
    }
}

/// A patch from the folder `Old` to the folder `New`, made without the window.
fn make_patch(t: &TestEngine) -> PathBuf {
    let base = PatchBase::OldFolder(t.folder("Old", &v1()));
    let new = PatchTarget::Folder(t.folder("New", &v2()));
    let output = t.path("update.udmpatch");
    let request =
        CreatePatch { new, base, output: output.clone(), preset: Preset::Balanced, label: None, notes: "".into() };
    t.done(t.engine.create_patch(request).expect("started"));
    output
}

/// Straight after it has begun: the scan notices only a moment later that it was
/// cancelled, and has the folder until then.
#[test]
fn adding_a_folder_can_be_stopped_while_it_is_read() {
    let t = TestEngine::new();
    let tree = Tree::new().file("big.pak", random_bytes(1, 64 << 20));
    let folder = t.folder("Game", &tree);
    let request = udm_api::AddFolder { path: folder.clone(), name: "Game".into(), exclude: Vec::new() };
    let (item, scan) = t.engine.add_folder(request).expect("added");
    let reading =
        |t: &TestEngine| t.engine.jobs().expect("jobs").iter().any(|job| job.id == scan && job.state.is_active());
    while !t.engine.jobs().expect("jobs").iter().any(|job| matches!(job.state, JobState::Running(_))) {
        assert!(reading(&t), "too quick to be stopped");
    }
    crate::flows::add_folder::stop_adding(t.engine.as_ref(), item, Some(scan)).expect("stopped");
    assert!(t.engine.library().expect("read").is_empty());
    assert_folder(&folder, &tree);
}

/// The app's own data and what is inside another folder of the library:
/// the reason is there at once, and nothing is added.
#[gpui_kit::test]
async fn a_folder_that_cannot_be_added_says_why(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let folder = t.folder("Game", &v1());
    t.add(&folder);
    let app = open(cx, &t).await;
    let game = "\"Game\", which is already in the library.";
    for (path, reason) in
        [(t.config.data_dir.clone(), "this app keeps its own data here."), (folder.join("data"), game)]
    {
        app.dialog(cx, Dialog::AddFolder { path: Some(path.clone()) });
        wait_for_button(&app, cx, "Add");
        app.click(cx, "Add");
        wait(&app, cx, "the refusal", |app, cx| app.tells_failure(cx));
        let said = app.act(cx, |window, _| {
            let alerts = window.find_all_by_role(gpui_kit::Role::Alert);
            alerts.iter().filter_map(|alert| alert.label().map(ToString::to_string)).collect::<Vec<_>>()
        });
        assert!(said.iter().any(|said| said.contains(reason)), "{}: {said:?}", path.display());
        app.press(cx, "escape");
    }
    assert_eq!(t.engine.library().expect("read").len(), 1);
}

#[gpui_kit::test]
async fn a_version_gets_a_name_and_an_order(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let folder = t.folder("Game", &v1());
    let id = t.add(&folder);
    let first = installed_build(&t, id);
    let app = open(cx, &t).await;
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    app.dialog(cx, Dialog::VersionInfo { item: id, build: first });
    wait_for_button(&app, cx, "Cancel");
    wait(&app, cx, "the form", |app, cx| app.find(cx, "Version number").is_some());
    app.input(cx, "First Light");
    app.press(cx, "enter");
    wait(&app, cx, "the name", |app, cx| !app.has_dialog(cx));
    let title = |build: BuildId| {
        let versions = t.engine.versions(id).expect("versions");
        versions.iter().find(|version| version.build == build).expect("known").title().to_string()
    };
    assert_eq!(title(first), "First Light");

    let patch = make_patch(&t);
    apply(&app, cx, &patch);
    done(&app, cx, JobKind::InstallPatch);
    let second = installed_build(&t, id);
    app.dialog(cx, Dialog::Relate { item: id, build: second });
    wait(&app, cx, "the choices", |app, cx| app.find(cx, "Newer").is_some());
    app.click(cx, "Newer");
    app.click(cx, "Save");
    wait(&app, cx, "the order", |app, cx| !app.has_dialog(cx));
    let versions = t.engine.versions(id).expect("versions");
    assert_eq!(versions[0].build, second);
    assert!(matches!(versions[1].relationship, udm_api::Relationship::Older(_)), "{:?}", versions[1].relationship);
}

fn installed_build(t: &TestEngine, id: CollectionId) -> BuildId {
    let versions = t.engine.versions(id).expect("versions");
    versions.iter().find(|version| version.is_current).expect("one is installed").build
}

/// Applies a patch to the folder that is shown on the *Apply a patch* page.
fn apply(app: &Real, cx: &mut TestAppContext, patch: &Path) {
    app.go(cx, Place::ApplyPatch { file: Some(patch.to_owned()), folder: None });
    wait_for_button(app, cx, "Apply patch");
    app.click(cx, "Apply patch");
}

#[gpui_kit::test]
async fn a_patch_from_two_folders_is_made_and_applied_to_a_copy(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let (old, new) = (t.folder("Old", &v1()), t.folder("New", &v2()));
    let copy = t.folder("Copy", &v1());
    let app = open(cx, &t).await;
    let sides = PatchSides { from: Some(PatchBase::OldFolder(old)), to: Some(PatchTarget::Folder(new)) };
    app.go(cx, Place::NewPatch(sides));
    wait_for_button(&app, cx, "Create patch");
    app.click(cx, "Create patch");
    let patch = patch_of(&app, cx);
    assert_eq!(patch.path.parent(), t.path("New").parent(), "next to the new folder");

    app.go(cx, Place::ApplyPatch { file: Some(patch.path.clone()), folder: None });
    app.drop_on(cx, "Choose folder", &[&copy.display().to_string()]);
    wait_for_button(&app, cx, "Apply patch");
    app.click(cx, "Apply patch");
    done(&app, cx, JobKind::InstallPatch);
    assert_folder(&copy, &v2());
}

#[gpui_kit::test]
async fn an_update_keeps_the_previous_version_to_go_back_to_and_to_patch_from(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let patch = make_patch(&t);
    let folder = t.folder("Game", &v1());
    let id = t.add(&folder);
    t.engine.set_retention(id, RetentionPolicy::KeepPrevious).expect("saved");
    let first = installed_build(&t, id);
    let app = open(cx, &t).await;

    apply(&app, cx, &patch);
    done(&app, cx, JobKind::InstallPatch);
    assert_folder(&folder, &v2());
    let second = installed_build(&t, id);

    // A patch between the version that was kept and the installed one.
    let from = Some(PatchBase::KnownVersion { item: id, build: first });
    let to = Some(PatchTarget::KnownVersion { item: id, build: second });
    app.go(cx, Place::NewPatch(PatchSides { from, to }));
    wait_for_button(&app, cx, "Create patch");
    app.click(cx, "Create patch");
    let between = patch_of(&app, cx);
    let copy = t.folder("Elsewhere", &v1());
    let source = UpdateSource::Patch { file: between.path, folder: copy.clone() };
    let JobOutcome::Preview(preview) = t.done(t.engine.preview_update(source).expect("started")) else {
        panic!("a preview")
    };
    let request = udm_api::InstallRequest { preview: preview.id, keep_previous: false, conflicts: Default::default() };
    t.done(t.engine.install(request).expect("started"));
    assert_folder(&copy, &v2());

    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    app.dialog(cx, Dialog::Preview(UpdateSource::Version { item: id, build: first }));
    let labels = ["Go back", "Switch"];
    wait(&app, cx, "the preview", |app, cx| labels.iter().any(|label| app.find(cx, label).is_some()));
    app.press(cx, "enter");
    done(&app, cx, JobKind::SwitchVersion);
    assert_folder(&folder, &v1());
    assert_eq!(installed_build(&t, id), first);
}

#[gpui_kit::test]
async fn an_add_on_is_made_from_changes_switched_on_and_off_again(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let folder = t.folder("Game", &v1());
    let id = t.add(&folder);
    let changes =
        Tree::new().file("data/level.pak", random_bytes(20, 50_000)).file("mods/skin.dds", random_bytes(21, 8_000));
    let changed = t.folder("Night", &changes);
    let modded = v1().file("data/level.pak", random_bytes(20, 50_000)).file("mods/skin.dds", random_bytes(21, 8_000));
    let app = open(cx, &t).await;

    app.dialog(cx, Dialog::NewAddon { item: id, profile: None });
    app.drop_on(cx, "Drop a folder of changed files here", &[&changed.display().to_string()]);
    wait_for_button(&app, cx, "Add add-on");
    app.click(cx, "Add add-on");
    done(&app, cx, JobKind::ImportPackage);
    app.press(cx, "escape");
    let package = t.engine.packages(id).expect("add-ons").pop().expect("made");
    assert_eq!((package.added, package.replaced), (1, 1));
    assert_folder(&folder, &v1());

    // It goes on top through a profile.
    let profile = t.engine.create_profile(id, "Modded", &[package.id]).expect("a profile");
    app.dialog(cx, Dialog::Preview(UpdateSource::Profile { item: id, profile: Some(profile) }));
    wait_for_button(&app, cx, "Switch");
    app.click(cx, "Switch");
    done(&app, cx, JobKind::SwitchProfile);
    assert_folder(&folder, &modded);

    // Switched off in the profile that is in use, then applied.
    app.press(cx, "escape");
    app.go(cx, Place::Folder { id, tab: ItemTab::Profiles });
    let switch = format!("Use {}", package.name);
    wait_for_button(&app, cx, &switch);
    app.click(cx, &switch);
    wait_for_button(&app, cx, "Apply changes…");
    app.click(cx, "Apply changes…");
    wait_for_button(&app, cx, "Apply");
    app.click(cx, "Apply");
    // Not looked at before both switches are over: files move until then.
    wait(&app, cx, "the second switch", |app, _| {
        let jobs = app.backend.jobs().expect("jobs");
        jobs.iter().filter(|job| job.kind == JobKind::SwitchProfile && !job.state.is_active()).count() == 2
    });
    assert_folder(&folder, &v1());
}

#[gpui_kit::test]
async fn a_patch_that_failed_is_tried_again(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let (old, new) = (t.folder("Old", &v1()), t.folder("New", &v2()));
    let app = open(cx, &t).await;
    let sides = PatchSides { from: Some(PatchBase::OldFolder(old)), to: Some(PatchTarget::Folder(new)) };
    app.go(cx, Place::NewPatch(sides));
    wait_for_button(&app, cx, "Create patch");
    t.crash_in(Phase::Scanning);
    app.click(cx, "Create patch");
    assert!(matches!(ended(&app, cx, JobKind::CreatePatch), JobState::Failed(_)));
    wait_for_button(&app, cx, "Try again");
    app.click(cx, "Try again");
    wait(&app, cx, "a patch", |app, _| {
        let jobs = app.backend.jobs().expect("jobs");
        jobs.iter().any(|job| matches!(job.state, JobState::Completed(JobOutcome::PatchCreated(_))))
    });
    assert_eq!(app.backend.jobs().expect("jobs").len(), 1, "it took the place of the failed one");
}

#[gpui_kit::test]
async fn an_update_cut_short_is_finished_after_the_app_is_opened_again(cx: &mut TestAppContext) {
    let mut t = TestEngine::new();
    let patch = make_patch(&t);
    let folder = t.folder("Game", &v1());
    let id = t.add(&folder);
    let preview = t.engine.preview_update(UpdateSource::Patch { file: patch, folder: folder.clone() });
    let JobOutcome::Preview(preview) = t.done(preview.expect("started")) else { panic!("a preview") };
    t.crash_in(Phase::Installing);
    let request = udm_api::InstallRequest { preview: preview.id, keep_previous: false, conflicts: Default::default() };
    assert!(matches!(t.finish(t.engine.install(request).expect("started")), JobState::Failed(_)));
    t.reopen();

    let app = open(cx, &t).await;
    wait_for_button(&app, cx, "Resume or restore…");
    app.click(cx, "Resume or restore…");
    wait_for_button(&app, cx, "Finish the update");
    app.click(cx, "Finish the update");
    done(&app, cx, JobKind::Recovery);
    wait(&app, cx, "the way to the folder", |app, cx| app.shows(cx, "Open folder"));
    assert_folder(&folder, &v2());
    assert!(t.engine.interrupted_updates().expect("read").is_empty());
    assert_eq!(t.item(id).status, udm_api::ItemStatus::Ready);
}

#[gpui_kit::test]
async fn a_patch_saved_under_a_name_that_is_taken_gets_a_number(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let (old, new) = (t.folder("Old", &v1()), t.folder("New", &v2()));
    let taken = t.folder("Out", &Tree::new().file("mine.udmpatch", "keep me")).join("mine.udmpatch");
    let app = open(cx, &t).await;
    let sides = PatchSides { from: Some(PatchBase::OldFolder(old)), to: Some(PatchTarget::Folder(new)) };
    app.go(cx, Place::NewPatch(sides));
    wait_for_button(&app, cx, "Create patch");
    let Some(View::NewPatch(page)) = cx.read(|cx| app.shell.read(cx).view()) else { panic!("another page") };
    app.act(cx, |window, cx| page.update(cx, |page, cx| page.save_as(&taken, window, cx)));
    let free = taken.with_file_name("mine 2.udmpatch");
    wait(&app, cx, "the free name", |app, cx| app.shows(cx, "That name is taken, so this one gets a number."));
    app.click(cx, "Create patch");
    assert_eq!(patch_of(&app, cx).path, free);
    assert_eq!(std::fs::read(&taken).expect("still there"), b"keep me");
}

#[gpui_kit::test]
async fn closing_while_work_runs_asks_first(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    // Without a tray closing is quitting.
    app.tray.gone.set(true);
    let (item, build) = app.version("V1.4.2");
    app.dialog(cx, Dialog::Preview(UpdateSource::Version { item, build }));
    app.advance(cx, 1.0);
    app.press(cx, "enter");
    app.press(cx, "escape");
    let close = |cx: &mut TestAppContext| {
        let closed = VisualTestContext::from_window(app.window, cx).simulate_close();
        cx.run_until_parked();
        app.act(cx, |_, _| ());
        closed
    };
    assert!(!close(cx));
    assert!(app.shows(cx, "Quit UDM"));
    app.press(cx, "enter");
    assert!(!app.has_dialog(cx), "Cancel has the focus");
    assert!(!close(cx));
    // By hand: the usual click draws again, and there is no window to draw then.
    let button = app.find(cx, "Quit UDM").expect("the way on");
    cx.update_window(app.window, |_, window, cx| {
        window.pointer_down(button.bounds().center(), MouseButton::Left, cx);
        window.pointer_up(button.bounds().center(), MouseButton::Left, cx);
    })
    .expect("still open");
    cx.run_until_parked();
    assert!(cx.update_window(app.window, |_, _, _| ()).is_err(), "gone");
}

/// `cargo test --release -p udm-app -- --ignored --nocapture news_of_hundreds`
#[gpui_kit::test]
#[ignore = "a measurement to look at, not a check"]
async fn news_of_hundreds_of_folders(cx: &mut TestAppContext) {
    const FOLDERS: u64 = 300;
    let t = TestEngine::new();
    let ids: Vec<CollectionId> = (0..FOLDERS)
        .map(|n| t.add(&t.folder(&format!("F{n}"), &Tree::new().file("a.bin", random_bytes(n, 2_000)))))
        .collect();
    let took = |what: &str, work: &mut dyn FnMut()| {
        let start = Instant::now();
        (0..10).for_each(|_| work());
        println!("{what}: {:?}", start.elapsed() / 10);
    };
    took("library", &mut || drop(t.engine.library().expect("read")));
    took("interrupted", &mut || drop(t.engine.interrupted_updates().expect("read")));
    took("versions of all", &mut || ids.iter().for_each(|id| drop(t.engine.versions(*id).expect("read"))));
    let app = open(cx, &t).await;
    for place in [Place::Home, Place::NewPatch(PatchSides::default())] {
        app.go(cx, place.clone());
        let store = cx.update(|cx| crate::app::store(cx));
        let seen = std::rc::Rc::new(std::cell::Cell::new(0));
        let counter = seen.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&store, move |_, event, _| {
                if matches!(event, crate::store::StoreEvent::Library) {
                    counter.set(counter.get() + 1);
                }
            })
        });
        let start = Instant::now();
        let engine = t.engine.clone();
        let renamed = ids.clone();
        let storm = std::thread::spawn(move || {
            for id in renamed {
                engine.rename_item(id, "Renamed").expect("renamed");
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let (mut busy, mut longest) = (Duration::ZERO, Duration::ZERO);
        while !storm.is_finished() {
            let turn = Instant::now();
            app.act(cx, |_, _| ());
            busy += turn.elapsed();
            longest = longest.max(turn.elapsed());
            std::thread::sleep(Duration::from_millis(1));
        }
        cx.run_until_parked();
        println!(
            "{place:?}: {:?} in all, the window's thread busy for {busy:?}, longest {longest:?}, {} reloads",
            start.elapsed(),
            seen.get()
        );
    }
}
