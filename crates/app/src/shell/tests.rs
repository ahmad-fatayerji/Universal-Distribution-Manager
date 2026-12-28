//! What the window itself does: its pages and the way back, what goes on while
//! they are left, and drops.

use gpui_kit::TestAppContext;
use udm_api::{Backend as _, JobState};

use super::Shell;
use crate::nav::{ItemTab, Panel, PatchSides, Place};
use crate::testing::App;

fn places(app: &App, cx: &mut TestAppContext) -> Vec<Place> {
    cx.read(|cx| app.shell.read(cx).places())
}

fn panel(app: &App, cx: &mut TestAppContext) -> Option<Panel> {
    cx.read(|cx| app.shell.read(cx).panel())
}

fn folder(id: udm_api::CollectionId) -> Place {
    Place::Folder { id, tab: ItemTab::Versions }
}

#[gpui_kit::test]
async fn back_leads_through_the_pages_and_home_forgets_the_way(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    let id = app.meridian();
    app.go(cx, folder(id));
    app.press(cx, "ctrl-n");
    app.press(cx, "ctrl-,");
    let new = Place::NewPatch(PatchSides::default());
    assert_eq!(places(&app, cx)[..3], [Place::Home, folder(id), new.clone()]);
    app.press(cx, "alt-left");
    assert_eq!(app.place(cx), new);
    app.click(cx, "Back");
    assert_eq!(app.place(cx), folder(id));
    app.press(cx, "ctrl-o");
    app.press(cx, "ctrl-w");
    assert_eq!(places(&app, cx), [Place::Home]);
    app.press(cx, "alt-left");
    assert_eq!(app.place(cx), Place::Home, "there is nothing before Home");
}

#[gpui_kit::test]
async fn the_way_back_is_not_endless(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    for _ in 0..40 {
        app.press(cx, "ctrl-o");
        app.press(cx, "ctrl-j");
    }
    assert_eq!(places(&app, cx).len(), 33);
}

#[gpui_kit::test]
async fn escape_leaves_a_page_but_not_what_is_being_typed(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    app.press(cx, "ctrl-f");
    app.input(cx, "meridian");
    app.press(cx, "enter");
    let id = app.meridian();
    assert_eq!(app.place(cx), folder(id));
    app.press(cx, "escape");
    assert_eq!(app.place(cx), Place::Home);
}

#[gpui_kit::test]
async fn a_folder_is_shown_as_it_was_left(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    let id = app.meridian();
    let files = Place::Folder { id, tab: ItemTab::Files };
    app.go(cx, files.clone());
    app.press(cx, "ctrl-w");
    app.act(cx, |window, cx| crate::nav::open_folder(id, window, cx));
    assert_eq!(app.place(cx), files);
}

#[gpui_kit::test]
async fn another_folder_takes_the_place_of_this_one(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    let id = app.meridian();
    app.go(cx, folder(id));
    app.press(cx, "ctrl-tab");
    let after = places(&app, cx);
    assert_eq!(after.len(), 2, "the way back is not longer");
    assert!(matches!(after[1], Place::Folder { id: other, .. } if other != id));
    app.press(cx, "ctrl-shift-tab");
    assert_eq!(app.place(cx), folder(id));
}

#[gpui_kit::test]
async fn the_page_of_a_removed_folder_is_left(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    let id = app.meridian();
    app.go(cx, folder(id));
    app.press(cx, "ctrl-,");
    app.press(cx, "alt-left");
    app.backend.remove_item(id).expect("removed");
    cx.run_until_parked();
    assert_eq!(places(&app, cx), [Place::Home]);
}

#[gpui_kit::test]
async fn friends_and_activity_are_pages_that_close_again(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    app.click(cx, "Friends");
    assert_eq!(panel(&app, cx), Some(Panel::People));
    app.press(cx, "ctrl-j");
    assert_eq!(panel(&app, cx), Some(Panel::Activity));
    app.click(cx, "Back");
    app.click(cx, "Back");
    assert_eq!(app.place(cx), Place::Home);
}

#[gpui_kit::test]
async fn what_friends_offer_is_a_dot_until_their_page_is_open(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    assert!(!app.shows(cx, "Friends, something new"));
    // A followed friend shares something in the meantime.
    app.advance(cx, 600.0);
    app.click(cx, "Friends, something new");
    assert_eq!(panel(&app, cx), Some(Panel::People));
    app.click(cx, "Back");
    assert!(app.shows(cx, "Friends") && !app.shows(cx, "Friends, something new"));
}

#[gpui_kit::test]
async fn work_that_fails_is_told_and_leads_to_activity(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    // What runs comes before what has ended, so nothing else may run.
    for job in app.backend.jobs().expect("jobs").iter().filter(|job| job.state.is_active()) {
        app.backend.cancel_job(job.id).expect("cancelled");
    }
    app.backend.accept_invitation("udm1-expired").expect("started");
    app.advance(cx, 60.0);
    let line = cx.read(|cx| app.shell.read(cx).last_result().map(str::to_string)).expect("a line");
    assert!(line.ends_with(" failed"), "{line}");
    assert!(app.toasts(cx) > 0, "nobody was looking");
    let failed = app.backend.jobs().expect("jobs");
    let failed = failed.iter().filter(|job| matches!(job.state, JobState::Failed(_))).count();
    app.click(cx, &udm_api::format::plural(failed as u64, "task failed", "tasks failed"));
    assert_eq!(panel(&app, cx), Some(Panel::Activity));
}

#[gpui_kit::test]
async fn the_system_calls_the_window_by_its_page(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    let name = |cx: &mut TestAppContext| cx.read(|cx| Shell::title(&app.shell, cx));
    assert_eq!(name(cx), "Home");
    app.go(cx, folder(app.meridian()));
    assert_eq!(name(cx), "Project Meridian");
}
