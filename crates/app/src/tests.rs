//! The window, its tabs and Home, and what is common to all pages and dialogs.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, ExternalPaths, FileDropEvent, PlatformInput, TestAppContext, point, px};
use udm_api::{AddFolder, Backend, JobKind, JobState, ThemeChoice};

use crate::cli::{DemoState, PageArg};
use crate::instance::Request;
use crate::nav::{Dialog, ItemTab, Panel, PatchSides, Place, SettingsSection};
use crate::pages::home::HomePage;
use crate::shell::session::Session;
use crate::shell::{Start, View};
use crate::store::JobWatch;
use crate::testing::App;
use crate::ui::{ConfirmSpec, confirm};

async fn open(cx: &mut TestAppContext, mode: DemoState) -> App {
    started(cx, mode, Start::default()).await
}

async fn started(cx: &mut TestAppContext, mode: DemoState, start: Start) -> App {
    App::start(cx, mode, start, 1120.0, 760.0).await
}

fn home(app: &App, cx: &mut TestAppContext) -> Entity<HomePage> {
    cx.read(|cx| match app.shell.read(cx).view() {
        Some(View::Home(home)) => home,
        _ => panic!("Home is not in front"),
    })
}

fn listed(app: &App, cx: &mut TestAppContext) -> Vec<String> {
    let home = home(app, cx);
    cx.read(|cx| home.read(cx).listed_names().into_iter().map(str::to_string).collect())
}

fn folder(id: udm_api::CollectionId) -> Place {
    Place::Folder { id, tab: ItemTab::Versions }
}

fn id_of(app: &App, name: &str) -> udm_api::CollectionId {
    let library = app.backend.library().expect("sample library");
    library.iter().find(|item| item.name == name).expect("in the sample").id
}

fn places(app: &App, cx: &mut TestAppContext) -> Vec<Place> {
    cx.read(|cx| app.shell.read(cx).places())
}

fn drop_files(app: &App, cx: &mut TestAppContext, paths: &[&str]) {
    let paths = ExternalPaths(paths.iter().map(PathBuf::from).collect());
    let position = point(px(600.0), px(400.0));
    app.act(cx, |window, cx| {
        window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Entered { position, paths }), cx);
        window.render_frame(cx);
        window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit { position }), cx);
    });
}

#[gpui_kit::test]
async fn a_folder_has_one_tab_and_every_new_patch_its_own(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let (meridian, design) = (app.meridian(), id_of(&app, "Brand Design Kit"));
    app.go(cx, folder(meridian));
    app.go(cx, folder(design));
    app.go(cx, folder(meridian));
    assert_eq!(places(&app, cx), [Place::Home, folder(meridian), folder(design)]);
    assert_eq!(app.place(cx), folder(meridian));
    app.press(cx, "ctrl-n");
    app.press(cx, "ctrl-n");
    app.press(cx, "ctrl-o");
    app.press(cx, "ctrl-o");
    assert_eq!(places(&app, cx).len(), 6, "two new patches, one tab to apply one");

    app.press(cx, "ctrl-tab");
    assert_eq!(app.place(cx), Place::Home, "round the end");
    app.press(cx, "ctrl-shift-tab");
    assert_eq!(app.place(cx), Place::ApplyPatch { file: None });
    app.press(cx, "ctrl-w");
    assert_eq!(app.place(cx), Place::NewPatch(PatchSides::default()), "its neighbour");
    app.click(cx, "Home");
    app.press(cx, "ctrl-w");
    assert_eq!(places(&app, cx).len(), 5, "Home stays");
    app.click(cx, "Close Brand Design Kit");
    assert!(!places(&app, cx).contains(&folder(design)));
}

#[gpui_kit::test]
async fn the_tab_of_a_folder_that_is_removed_closes(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let meridian = app.meridian();
    app.go(cx, folder(meridian));
    app.backend.remove_item(meridian).expect("removed");
    cx.run_until_parked();
    assert_eq!(places(&app, cx), [Place::Home]);
}

#[gpui_kit::test]
async fn folders_are_searched_from_the_keyboard(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    assert!(listed(&app, cx).len() >= 10);
    app.press(cx, "ctrl-n");
    app.press(cx, "ctrl-f");
    assert_eq!(app.place(cx), Place::Home);
    app.input(cx, "meridian");
    assert_eq!(listed(&app, cx), ["Project Meridian"]);
    // Enter opens the first result.
    app.press(cx, "enter");
    assert_eq!(app.place(cx), folder(app.meridian()));
}

#[gpui_kit::test]
async fn arrows_choose_a_folder_and_enter_opens_it(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let names = listed(&app, cx);
    // The first press shows where the list is, the next ones move.
    app.press(cx, "down");
    app.press(cx, "down");
    app.press(cx, "enter");
    assert_eq!(app.place(cx), folder(id_of(&app, &names[1])));
    app.press(cx, "ctrl-shift-tab");
    // What was opened last is listed first.
    assert_eq!(listed(&app, cx)[0], names[1]);
}

#[gpui_kit::test]
async fn the_selection_stays_on_its_folder_when_the_list_changes(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let names = listed(&app, cx);
    for _ in 0..3 {
        app.press(cx, "down");
    }
    let chosen = names[2].clone();
    let selected = |cx: &mut TestAppContext| {
        let home = home(&app, cx);
        cx.read(|cx| home.read(cx).selected_name().map(str::to_string))
    };
    assert_eq!(selected(cx), Some(chosen.clone()));
    app.backend.rename_item(id_of(&app, &names[0]), "Zebra").expect("renamed");
    cx.run_until_parked();
    assert_eq!(selected(cx), Some(chosen));
}

#[gpui_kit::test]
async fn one_panel_is_shown_at_a_time(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let panel = |cx: &mut TestAppContext| cx.read(|cx| app.shell.read(cx).panel());
    app.click(cx, "People");
    assert_eq!(panel(cx), Some(Panel::People));
    app.panel(cx, Panel::Activity);
    assert_eq!(panel(cx), Some(Panel::Activity));
    app.click(cx, "Close Activity");
    assert_eq!(panel(cx), None);
}

#[gpui_kit::test]
async fn only_one_dialog_is_open_and_escape_closes_it(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    app.press(cx, "ctrl-,");
    assert!(app.has_dialog(cx));
    app.act(cx, |window, cx| crate::nav::open_dialog(Dialog::Invite { group: None }, window, cx));
    app.press(cx, "escape");
    assert!(!app.has_dialog(cx));
    app.press(cx, "f1");
    app.click(cx, "Close dialog");
    assert!(!app.has_dialog(cx));
}

#[gpui_kit::test]
async fn the_tabs_of_the_last_time_come_back(cx: &mut TestAppContext) {
    let folder_at = tempfile::tempdir().expect("a folder");
    let path = folder_at.path().join("window.txt");
    let kept = Start { session: Some(path.clone()), ..Start::default() };
    let app = started(cx, DemoState::Full, kept).await;
    let meridian = app.meridian();
    app.go(cx, folder(meridian));
    app.press(cx, "ctrl-n");
    app.press(cx, "ctrl-shift-tab");
    cx.run_until_parked();

    let restored = Session::load(&path);
    assert_eq!(restored.recent, [meridian]);
    let next = Start { restored, ..Start::default() };
    let app = started(cx, DemoState::Full, next).await;
    let meridian = app.meridian();
    // The sample world is made anew, so its folders have the same ids.
    assert_eq!(places(&app, cx), [Place::Home, folder(meridian), Place::NewPatch(PatchSides::default())]);
    assert_eq!(app.place(cx), folder(meridian));
}

#[gpui_kit::test]
async fn a_restored_tab_of_a_folder_that_is_gone_is_left_out(cx: &mut TestAppContext) {
    let gone = "tab folder 00000000000000000000000000000001";
    let restored = Session::parse(&format!("udm-window 1\n{gone}\ntab new-patch\nactive 2"));
    assert_eq!(restored.tabs.len(), 2);
    let app = started(cx, DemoState::Full, Start { restored, ..Start::default() }).await;
    assert_eq!(places(&app, cx), [Place::Home, Place::NewPatch(PatchSides::default())]);
    assert_eq!(app.place(cx), Place::NewPatch(PatchSides::default()));
}

#[gpui_kit::test]
async fn enter_confirms_a_harmless_action_but_never_a_destructive_one(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    for destructive in [false, true] {
        let ran = Rc::new(Cell::new(false));
        let seen = ran.clone();
        app.act(cx, |window, cx| {
            let spec =
                ConfirmSpec { title: "Title".into(), message: "Message".into(), action: "Do it".into(), destructive };
            confirm(spec, window, cx, move |_, _| seen.set(true));
        });
        app.press(cx, "enter");
        assert_eq!(ran.get(), !destructive);
        assert!(!app.has_dialog(cx));
    }
}

#[gpui_kit::test]
async fn the_library_follows_changes_made_in_the_engine(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let first = app.backend.library().expect("sample library")[0].id;
    app.backend.rename_item(first, "Aardvark").expect("rename");
    cx.run_until_parked();
    assert!(listed(&app, cx).contains(&"Aardvark".to_string()));
}

#[gpui_kit::test]
async fn an_empty_library_offers_the_first_step(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Empty).await;
    assert!(listed(&app, cx).is_empty());
    assert!(!app.shows(cx, "Search folders"));
    app.click(cx, "Add a folder. Keep its versions and go back. Ctrl+D");
    assert!(app.has_dialog(cx));
}

#[gpui_kit::test]
async fn a_failed_library_explains_itself_and_recovers(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Error).await;
    assert!(app.shows(cx, "Try again"));
    app.backend.set_mode(DemoState::Full);
    app.click(cx, "Try again");
    assert!(!app.shows(cx, "Try again"));
    assert!(listed(&app, cx).len() >= 10);
}

#[gpui_kit::test]
async fn a_dropped_folder_opens_add_folder_and_two_make_a_patch(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    drop_files(&app, cx, &["D:/Stuff"]);
    assert!(app.has_dialog(cx));
    assert_eq!(app.toasts(cx), 0);
    let app = open(cx, DemoState::Full).await;
    drop_files(&app, cx, &["D:/Old", "D:/New"]);
    assert!(!app.has_dialog(cx) && app.toasts(cx) == 0);
    assert!(matches!(app.place(cx), Place::NewPatch(sides) if sides.from.is_some() && sides.to.is_some()));
    let app = open(cx, DemoState::Full).await;
    drop_files(&app, cx, &["D:/Stuff", "D:/In/a.udmpatch"]);
    // Says that the second one was left out.
    assert_eq!(app.toasts(cx), 1);
}

#[gpui_kit::test]
async fn finished_work_is_a_line_in_the_status_bar_not_a_toast(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let result = |cx: &mut TestAppContext| cx.read(|cx| app.shell.read(cx).last_result().map(str::to_string));
    let nebula = id_of(&app, "Nebula Cinematic Asset Library");
    app.backend.check_files(nebula).expect("started");
    app.backend.advance(6.0);
    cx.run_until_parked();
    let words = "All files of Nebula Cinematic Asset Library are as expected";
    assert_eq!(app.toasts(cx), 0);
    assert_eq!(result(cx).as_deref(), Some(words));
    assert_eq!(cx.read(|cx| app.shell.read(cx).announcement().to_string()), words);
    cx.executor().advance_clock(Duration::from_secs(61));
    cx.run_until_parked();
    assert_eq!(result(cx), None, "only for a minute");
}

struct Follower {
    seen: Vec<&'static str>,
    _watch: JobWatch,
}

#[gpui_kit::test]
async fn a_watch_tells_every_new_state_once(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let nebula = id_of(&app, "Nebula Cinematic Asset Library");
    let job = app.backend.check_files(nebula).expect("started");
    cx.run_until_parked();
    let follower = app.act(cx, |window, cx| {
        cx.new(|cx| Follower {
            seen: Vec::new(),
            _watch: JobWatch::new(job, window, cx, |follower: &mut Follower, job, _, _| {
                follower.seen.push(match job.state {
                    JobState::Running(_) => "running",
                    JobState::Paused(_) => "paused",
                    JobState::Completed(_) => "completed",
                    _ => "something else",
                });
            }),
        })
    });
    app.backend.pause_job(job).expect("paused");
    cx.run_until_parked();
    app.backend.resume_job(job).expect("resumed");
    cx.run_until_parked();
    app.backend.advance(10.0);
    cx.run_until_parked();
    let store = cx.update(|cx| crate::app::store(cx));
    store.update(cx, |store, cx| store.reload(cx));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| follower.read(cx).seen.clone()), ["running", "paused", "running", "completed"]);
}

#[gpui_kit::test]
async fn every_page_and_dialog_opens_from_the_command_line(cx: &mut TestAppContext) {
    // Loading blocks reads for ever, so it is left to the real app.
    let pages = [
        (PageArg::Home, None),
        (PageArg::NewPatch, None),
        (PageArg::ApplyPatch, None),
        (PageArg::People, None),
        (PageArg::Activity, None),
        (PageArg::Settings, Some("storage")),
        (PageArg::Folder, Some("versions")),
    ];
    for (page, tab) in pages {
        let start = Start { page: Some(page), tab: tab.map(Into::into), ..Start::default() };
        let app = started(cx, DemoState::Full, start).await;
        let shown = app.place(cx);
        let (panel, dialog) = cx.read(|cx| {
            let shell = app.shell.read(cx);
            (shell.panel(), shell.dialog().cloned())
        });
        let right = match page {
            PageArg::Home => shown == Place::Home,
            PageArg::NewPatch => matches!(shown, Place::NewPatch(_)),
            PageArg::ApplyPatch => matches!(shown, Place::ApplyPatch { file: None }),
            PageArg::People => panel == Some(Panel::People),
            PageArg::Activity => panel == Some(Panel::Activity),
            PageArg::Settings => dialog == Some(Dialog::Settings(SettingsSection::Storage)),
            PageArg::Folder => matches!(shown, Place::Folder { tab: ItemTab::Versions, .. }),
        };
        assert!(right, "{page:?} opened {shown:?}");
    }
    for name in crate::shell::DIALOG_NAMES {
        let start = Start { dialog: Some((*name).into()), ..Start::default() };
        let app = started(cx, DemoState::Full, start).await;
        assert!(app.has_dialog(cx), "--dialog {name}");
        app.press(cx, "escape");
        assert!(!app.has_dialog(cx), "Escape closes {name}");
    }
}

#[gpui_kit::test]
async fn the_command_line_theme_lasts_until_the_setting_changes(cx: &mut TestAppContext) {
    use gpui_kit::component::{ActiveTheme as _, ThemeMode};
    let start = Start { theme: Some(ThemeChoice::Dark), ..Start::default() };
    let app = started(cx, DemoState::Full, start).await;
    let mode = |cx: &mut TestAppContext| cx.read(|cx| cx.theme().mode);
    assert_eq!(mode(cx), ThemeMode::Dark);
    let store = cx.update(|cx| crate::app::store(cx));
    cx.update(|cx| store.update(cx, |store, cx| store.change_settings(|s| s.theme = ThemeChoice::Light, cx)));
    cx.run_until_parked();
    assert_eq!(mode(cx), ThemeMode::Light);
    assert_eq!(app.backend.settings().expect("settings").theme, ThemeChoice::Light);
}

/// `cargo test --release -p udm-app -- --ignored --nocapture frame_times`
#[gpui_kit::test]
#[ignore = "a measurement to look at, not a check"]
async fn frame_times_with_thousands_of_folders(cx: &mut TestAppContext) {
    const FRAMES: u32 = 100;
    let app = open(cx, DemoState::Full).await;
    for n in 0..5_000 {
        let path = PathBuf::from(format!("D:/Many/{n}"));
        app.backend.add_folder(AddFolder { path, name: format!("Folder {n}"), exclude: vec![] }).expect("added");
    }
    cx.run_until_parked();
    assert!(listed(&app, cx).len() > 5_000);
    let library = home(&app, cx);
    let (frame, list) = app.act(cx, |window, cx| {
        let start = Instant::now();
        // Always a complete frame, unlike in the running app, which keeps what did not change.
        (0..FRAMES).for_each(|_| window.render_frame(cx));
        let frame = start.elapsed() / FRAMES;
        let start = Instant::now();
        (0..FRAMES).for_each(|_| library.update(cx, |library, cx| library.rebuild(cx)));
        (frame, start.elapsed() / FRAMES)
    });
    println!("a complete frame: {frame:?}; filtering and sorting the list: {list:?}");
}

#[gpui_kit::test]
async fn details_that_open_at_the_end_of_a_page_come_into_view(cx: &mut TestAppContext) {
    let app = App::open(cx, 620.0).await;
    let (id, _) = app.version("V1.3.9");
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    // A row is named by its version, date and what it takes.
    let last = "V1.3.9, Release date disputed, On this PC";
    // Down until the row is just inside the window, so that what it opens is not.
    for _ in 0..100 {
        if app.find(cx, last).is_some_and(|row| row.visible()) {
            break;
        }
        app.scroll_down(cx, 40.0);
    }
    let advanced = |cx: &mut TestAppContext| app.find(cx, "Advanced: V1.3.9").is_some_and(|button| button.visible());
    assert!(!advanced(cx));
    app.click(cx, last);
    assert!(advanced(cx), "the last line of what has opened");
    assert!(app.find(cx, last).expect("the row").visible(), "and the row it belongs to");
}

fn receive(app: &App, cx: &mut TestAppContext, request: Request) {
    let shell = app.shell.clone();
    app.act(cx, |window, cx| shell.update(cx, |shell, cx| shell.receive(request, window, cx)));
}

#[gpui_kit::test]
async fn a_file_leads_to_the_same_place_however_it_arrives(cx: &mut TestAppContext) {
    type Arrives = fn(&App, &mut TestAppContext, &str);
    type Expected = fn(&Place, Option<&Dialog>) -> bool;
    let ways: [Arrives; 2] =
        [|app, cx, path| drop_files(app, cx, &[path]), |app, cx, path| receive(app, cx, Request::Open(path.into()))];
    let places: [(&str, Expected); 5] = [
        ("D:/In/a.udmpatch", |place, _| matches!(place, Place::ApplyPatch { file: Some(_) })),
        ("D:/In/A.UDMPATCH", |place, _| matches!(place, Place::ApplyPatch { file: Some(_) })),
        ("D:/In/a.udmaddon", |_, dialog| matches!(dialog, Some(Dialog::ImportAddon { item: None, .. }))),
        ("D:/In/a.udmlist", |place, _| matches!(place, Place::NewPatch(sides) if sides.from.is_some())),
        ("D:/In/Folder", |_, dialog| matches!(dialog, Some(Dialog::AddFolder { path: Some(_) }))),
    ];
    for (path, expected) in places {
        let start = Start { file: Some(path.into()), ..Start::default() };
        let mut apps = vec![started(cx, DemoState::Full, start).await];
        for arrives in ways {
            let app = open(cx, DemoState::Full).await;
            arrives(&app, cx, path);
            apps.push(app);
        }
        for app in apps {
            let place = app.place(cx);
            assert!(cx.read(|cx| expected(&place, app.shell.read(cx).dialog())), "{path}");
            let jobs = app.backend.jobs().expect("jobs");
            let changes =
                |kind| matches!(kind, JobKind::InstallPatch | JobKind::SwitchVersion | JobKind::ImportPackage);
            assert!(jobs.iter().all(|job| !changes(job.kind) || !job.state.is_active()), "{path}: only shown");
        }
    }
}

#[gpui_kit::test]
async fn another_start_without_a_file_says_what_it_can_do(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    receive(&app, cx, Request::Show);
    assert!(!app.has_dialog(cx) && app.toasts(cx) == 0, "it only comes to the front");
    receive(&app, cx, Request::Unknown);
    assert!(!app.has_dialog(cx) && app.toasts(cx) == 1);
}

#[gpui_kit::test]
async fn a_file_that_arrives_does_not_take_a_form_away(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    app.dialog(cx, Dialog::Group { id: None });
    app.input(cx, "Weekend");
    receive(&app, cx, Request::Open("D:/In/a.udmpatch".into()));
    let is_form = |cx: &mut TestAppContext| cx.read(|cx| app.shell.read(cx).dialog().is_some_and(Dialog::is_form));
    assert!(is_form(cx) && app.has_dialog(cx));
    // Opened when the user says so, once the message has slid in.
    cx.executor().advance_clock(Duration::from_millis(500));
    app.click(cx, "Open");
    assert!(!app.has_dialog(cx) && matches!(app.place(cx), Place::ApplyPatch { file: Some(_) }));
    cx.executor().advance_clock(Duration::from_millis(500));
    app.act(cx, |_, _| ());
    assert_eq!(app.toasts(cx), 0);
}
