//! What the window itself does: its tabs, the panel, the status bar and drops.

use gpui_kit::test::TestEventExt as _;
use gpui_kit::{MouseButton, TestAppContext};
use udm_api::Backend as _;

use crate::cli::DemoState;
use crate::nav::{ItemTab, Panel, PatchSides, Place};
use crate::shell::Start;
use crate::testing::App;

const CREATE: &str = "Create a patch. From two versions on this PC. Ctrl+N";

fn click_with(app: &App, cx: &mut TestAppContext, label: &str, button: MouseButton) {
    let at = app.find(cx, label).expect("on screen").bounds().center();
    app.act(cx, |window, cx| {
        window.pointer_down(at, button, cx);
        window.pointer_up(at, button, cx);
    });
}

fn last_result(app: &App, cx: &mut TestAppContext) -> Option<String> {
    cx.read(|cx| app.shell.read(cx).last_result().map(str::to_string))
}

#[gpui_kit::test]
async fn a_middle_click_closes_a_tab_but_never_home(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    let id = app.meridian();
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    app.go(cx, Place::NewPatch(PatchSides::default()));
    click_with(&app, cx, "Project Meridian", MouseButton::Middle);
    assert_eq!(cx.read(|cx| app.shell.read(cx).places().len()), 2);
    assert_eq!(app.place(cx), Place::NewPatch(PatchSides::default()), "what was in front stays there");
    click_with(&app, cx, "Home", MouseButton::Middle);
    assert_eq!(cx.read(|cx| app.shell.read(cx).places().len()), 2);
}

#[gpui_kit::test]
async fn home_shows_an_open_folder_as_it_was_left(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    let left = Place::Folder { id: app.meridian(), tab: ItemTab::Versions };
    app.go(cx, left.clone());
    app.press(cx, "ctrl-f");
    app.input(cx, "meridian");
    app.press(cx, "enter");
    assert_eq!(app.place(cx), left);
    assert_eq!(cx.read(|cx| app.shell.read(cx).places().len()), 2, "Home and one tab");
}

#[gpui_kit::test]
async fn nothing_moves_under_somebody_who_searches(cx: &mut TestAppContext) {
    // Tall enough for the list to stand in the middle, where its length counts.
    let app = App::open(cx, 1080.0).await;
    let top = |cx: &mut TestAppContext| app.find(cx, CREATE).expect("the first card").bounds().origin;
    let before = top(cx);
    app.press(cx, "ctrl-f");
    app.input(cx, "meridian");
    assert_eq!(top(cx), before);
    app.input(cx, " and nothing like it");
    assert_eq!(top(cx), before);
}

#[gpui_kit::test]
async fn the_cards_make_room_for_the_panel(cx: &mut TestAppContext) {
    let app = App::start(cx, DemoState::Full, Start::default(), 800.0, 760.0).await;
    let tops = |cx: &mut TestAppContext| {
        [CREATE, "Add a folder. Keep its versions and go back. Ctrl+D"]
            .map(|card| app.find(cx, card).expect("a card").bounds().top())
    };
    let [first, last] = tops(cx);
    assert_eq!(first, last, "side by side");
    app.panel(cx, Panel::People);
    let [first, last] = tops(cx);
    assert!(first < last, "below each other");
    app.click(cx, "Close People");
    let [first, last] = tops(cx);
    assert_eq!(first, last);
}

#[gpui_kit::test]
async fn work_that_fails_leaves_a_line_that_leads_to_it(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    // What runs comes before what has ended, so nothing else may run.
    for job in app.backend.jobs().expect("jobs").iter().filter(|job| job.state.is_active()) {
        app.backend.cancel_job(job.id).expect("cancelled");
    }
    app.backend.accept_invitation("udm-invite:expired").expect("started");
    app.advance(cx, 60.0);
    let line = last_result(&app, cx).expect("a line");
    assert!(line.ends_with(" failed"), "{line}");
    assert!(app.toasts(cx) > 0, "nobody was looking");
    app.click(cx, &line);
    assert_eq!(cx.read(|cx| app.shell.read(cx).panel()), Some(Panel::Activity));
}

#[gpui_kit::test]
async fn what_friends_offer_is_a_dot_until_the_panel_is_open(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    assert!(!app.shows(cx, "People, something new"));
    // A followed friend shares something in the meantime.
    app.advance(cx, 600.0);
    app.click(cx, "People, something new");
    assert_eq!(cx.read(|cx| app.shell.read(cx).panel()), Some(Panel::People));
    app.click(cx, "Close People");
    assert!(app.shows(cx, "People") && !app.shows(cx, "People, something new"));
}

#[gpui_kit::test]
async fn the_system_calls_the_window_by_its_tab(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    let name = |cx: &mut TestAppContext| cx.read(|cx| app.shell.read(cx).window_title.to_string());
    assert_eq!(name(cx), "Home");
    app.go(cx, Place::Folder { id: app.meridian(), tab: ItemTab::Versions });
    assert_eq!(name(cx), "Project Meridian");
}
