//! The shell, the library and what is common to all pages and dialogs.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AppContext as _, ExternalPaths, FileDropEvent, PlatformInput, TestAppContext, point, px};
use udm_api::{AddFolder, Backend, JobKind, JobState, ThemeChoice};

use crate::cli::{DemoState, PageArg};
use crate::instance::Request;
use crate::nav::{Dialog, ItemTab, Page, SettingsSection};
use crate::shell::Start;
use crate::store::JobWatch;
use crate::testing::App;
use crate::ui::{ConfirmSpec, confirm};

async fn open(cx: &mut TestAppContext, mode: DemoState) -> App {
    started(cx, mode, Start::default()).await
}

async fn started(cx: &mut TestAppContext, mode: DemoState, start: Start) -> App {
    App::start(cx, mode, start, 1120.0, 760.0).await
}

fn listed(app: &App, cx: &mut TestAppContext) -> Vec<String> {
    cx.read(|cx| {
        let library = app.shell.read(cx).library().read(cx);
        library.listed_names().into_iter().map(str::to_string).collect()
    })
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
async fn shortcuts_switch_between_the_four_destinations(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    assert_eq!(app.page(cx), Page::Library);
    app.press(cx, "ctrl-3");
    assert_eq!(app.page(cx), Page::Transfers);
    app.press(cx, "ctrl-2");
    assert_eq!(app.page(cx), Page::Friends);
    app.press(cx, "ctrl-4");
    assert!(matches!(app.page(cx), Page::Settings(_)));
    app.press(cx, "ctrl-1");
    assert_eq!(app.page(cx), Page::Library);
}

#[gpui_kit::test]
async fn the_library_is_searched_from_the_keyboard(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let all = listed(&app, cx);
    assert!(all.len() >= 10);
    assert_eq!(all[0], "Brand Design Kit");
    app.press(cx, "ctrl-3");
    app.press(cx, "ctrl-f");
    assert_eq!(app.page(cx), Page::Library);
    app.act(cx, |window, cx| window.input("meridian", cx));
    assert_eq!(listed(&app, cx), ["Project Meridian"]);
    // Enter opens the first result.
    app.press(cx, "enter");
    let meridian = app.backend.library().expect("sample library")[0].id;
    assert_eq!(app.page(cx), Page::Item { id: meridian, tab: ItemTab::Overview });
}

#[gpui_kit::test]
async fn an_item_opens_from_the_list_and_back_returns(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    // The first press shows the selection, the next ones move it.
    app.press(cx, "down");
    app.press(cx, "down");
    app.press(cx, "enter");
    let first = app.backend.library().expect("sample library");
    let first = first.iter().find(|item| item.name == "Brand Design Kit").expect("listed first").id;
    assert_eq!(app.page(cx), Page::Item { id: first, tab: ItemTab::Overview });
    app.press(cx, "alt-left");
    assert_eq!(app.page(cx), Page::Library);
    // The keyboard goes on where it was.
    app.press(cx, "enter");
    assert_eq!(app.page(cx), Page::Item { id: first, tab: ItemTab::Overview });
    app.press(cx, "alt-left");
    app.press(cx, "down");
    app.press(cx, "enter");
    assert!(matches!(app.page(cx), Page::Item { id, .. } if id != first));
}

#[gpui_kit::test]
async fn tabs_are_not_places_to_go_back_to(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let id = app.backend.library().expect("sample library")[0].id;
    app.act(cx, |window, cx| crate::nav::go(Page::Item { id, tab: ItemTab::Overview }, window, cx));
    app.click(cx, "Versions");
    assert_eq!(app.page(cx), Page::Item { id, tab: ItemTab::Versions });
    app.click(cx, "Back");
    assert_eq!(app.page(cx), Page::Library);
}

#[gpui_kit::test]
async fn the_selection_stays_on_its_folder_when_the_list_changes(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let library = cx.read(|cx| app.shell.read(cx).library().clone());
    let selected = |cx: &mut TestAppContext| cx.read(|cx| library.read(cx).selected_name().map(str::to_string));
    app.press(cx, "ctrl-f");
    for _ in 0..3 {
        app.press(cx, "down");
    }
    assert_eq!(selected(cx).as_deref(), Some("Field Recordings"));
    let design =
        app.backend.library().expect("sample library").iter().find(|i| i.name == "Brand Design Kit").map(|i| i.id);
    app.backend.rename_item(design.expect("in the library"), "Zebra").expect("renamed");
    cx.run_until_parked();
    assert_eq!(listed(&app, cx)[0], "Field Recordings");
    assert_eq!(selected(cx).as_deref(), Some("Field Recordings"));
}

#[gpui_kit::test]
async fn tab_leads_from_the_list_to_the_selected_row_only(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    app.press(cx, "ctrl-f");
    app.press(cx, "down");
    app.press(cx, "down");
    app.press(cx, "tab");
    let focused = app.act(cx, |window, _| window.find_by_label("Share: Brand Design Kit").focused());
    assert_eq!(focused, Some(true));
    app.press(cx, "enter");
    assert!(app.has_dialog(cx));
    assert_eq!(app.page(cx), Page::Library);
}

#[gpui_kit::test]
async fn only_one_dialog_is_open_and_escape_closes_it(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    app.press(cx, "ctrl-n");
    assert!(app.has_dialog(cx));
    app.act(cx, |window, cx| crate::nav::open_dialog(Dialog::Invite { group: None }, window, cx));
    app.press(cx, "escape");
    assert!(!app.has_dialog(cx));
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
    assert_eq!(listed(&app, cx)[0], "Aardvark");
}

#[gpui_kit::test]
async fn an_empty_library_offers_the_first_step(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Empty).await;
    assert!(listed(&app, cx).is_empty());
    assert!(!app.shows(cx, "Search the library"));
    app.click(cx, "Add folder");
    assert!(app.has_dialog(cx));
}

#[gpui_kit::test]
async fn a_failed_library_explains_itself_and_recovers(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Error).await;
    assert!(app.shows(cx, "Try again"));
    app.backend.set_mode(DemoState::Full);
    app.click(cx, "Try again");
    assert!(!app.shows(cx, "Try again"));
    assert_eq!(listed(&app, cx)[0], "Brand Design Kit");
}

#[gpui_kit::test]
async fn a_dropped_folder_opens_add_folder(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    drop_files(&app, cx, &["D:/Stuff"]);
    assert!(app.has_dialog(cx));
    assert_eq!(app.toasts(cx), 0);
    let app = open(cx, DemoState::Full).await;
    drop_files(&app, cx, &["D:/Stuff", "D:/More"]);
    assert!(app.has_dialog(cx));
    // Says that the second one was left out.
    assert_eq!(app.toasts(cx), 1);
}

#[gpui_kit::test]
async fn finished_work_is_announced_once_and_not_where_it_is_shown(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let announced = |cx: &mut TestAppContext| cx.read(|cx| app.shell.read(cx).announcement().to_string());
    let nebula = app.backend.library().expect("sample library")[2].id;
    app.backend.check_files(nebula).expect("started");
    app.backend.advance(6.0);
    cx.run_until_parked();
    assert_eq!(app.toasts(cx), 1);
    assert_eq!(announced(cx), "All files of Nebula Cinematic Asset Library are as expected");

    let job = app.backend.check_files(nebula).expect("started");
    cx.run_until_parked();
    app.act(cx, |window, cx| crate::nav::open_dialog(Dialog::Progress(job), window, cx));
    app.backend.advance(6.0);
    cx.run_until_parked();
    assert_eq!(app.toasts(cx), 1, "the open dialog says it");
}

struct Follower {
    seen: Vec<&'static str>,
    _watch: JobWatch,
}

#[gpui_kit::test]
async fn a_watch_tells_every_new_state_once(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let nebula = app.backend.library().expect("sample library")[2].id;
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
        (PageArg::Library, None),
        (PageArg::Friends, None),
        (PageArg::Transfers, None),
        (PageArg::Settings, Some("storage")),
        (PageArg::Gallery, None),
        (PageArg::Item, Some("versions")),
    ];
    for (page, tab) in pages {
        let start = Start { page: Some(page), tab: tab.map(Into::into), ..Start::default() };
        let app = started(cx, DemoState::Full, start).await;
        let shown = app.page(cx);
        assert!(
            match page {
                PageArg::Library => shown == Page::Library,
                PageArg::Friends => shown == Page::Friends,
                PageArg::Transfers => shown == Page::Transfers,
                PageArg::Settings => shown == Page::Settings(SettingsSection::Storage),
                PageArg::Gallery => shown == Page::Gallery,
                PageArg::Item => matches!(shown, Page::Item { tab: ItemTab::Versions, .. }),
            },
            "{page:?} opened {shown:?}"
        );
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
    let library = cx.read(|cx| app.shell.read(cx).library().clone());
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
    let app = App::open(cx, 560.0).await;
    let (id, _) = app.version("V1.3.9");
    app.go(cx, Page::Item { id, tab: ItemTab::Versions });
    let last = "Details: V1.3.9, Released: September 2, 2026";
    // Down until the button is just inside the window, so that what it opens is not.
    while !app.find(cx, last).is_some_and(|button| button.visible()) {
        app.scroll_down(cx, 40.0);
    }
    let advanced = |cx: &mut TestAppContext| app.find(cx, "Advanced: V1.3.9").is_some_and(|button| button.visible());
    assert!(!advanced(cx));
    app.click(cx, last);
    assert!(advanced(cx), "the last line of what has opened");
    let button = app.find(cx, last).expect("the row");
    assert!(button.visible(), "and the row it belongs to");
}

fn receive(app: &App, cx: &mut TestAppContext, request: Request) {
    let shell = app.shell.clone();
    app.act(cx, |window, cx| shell.update(cx, |shell, cx| shell.receive(request, window, cx)));
}

#[gpui_kit::test]
async fn a_file_leads_to_the_same_place_however_it_arrives(cx: &mut TestAppContext) {
    type Arrives = fn(&App, &mut TestAppContext, &str);
    type Expected = fn(&Dialog) -> bool;
    let ways: [Arrives; 2] =
        [|app, cx, path| drop_files(app, cx, &[path]), |app, cx, path| receive(app, cx, Request::Open(path.into()))];
    let places: [(&str, Expected); 5] = [
        ("D:/In/a.udmpatch", |dialog| matches!(dialog, Dialog::PatchOpen { file: Some(_) })),
        ("D:/In/A.UDMPATCH", |dialog| matches!(dialog, Dialog::PatchOpen { file: Some(_) })),
        ("D:/In/a.udmaddon", |dialog| matches!(dialog, Dialog::ImportAddon { item: None, .. })),
        ("D:/In/a.udmlist", |dialog| matches!(dialog, Dialog::PatchCreate { item: None, file_list: Some(_) })),
        ("D:/In/Folder", |dialog| matches!(dialog, Dialog::AddFolder { path: Some(_) })),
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
            assert!(app.has_dialog(cx), "{path}");
            assert!(cx.read(|cx| app.shell.read(cx).dialog().is_some_and(expected)), "{path}");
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
    assert!(!is_form(cx) && app.has_dialog(cx));
    cx.executor().advance_clock(Duration::from_millis(500));
    app.act(cx, |_, _| ());
    assert_eq!(app.toasts(cx), 0);
}
