//! The Transfers page through the real shell.

use gpui_kit::TestAppContext;
use gpui_kit::test::TestQueryExt as _;
use udm_api::{Backend, CreatePatch, JobState, PatchBase, Preset};

use crate::cli::DemoState;
use crate::cli::PageArg;
use crate::nav::Page;
use crate::shell::Start;
use crate::testing::App;
use crate::ui::{local_offset_seconds, time_at};

/// A history row says when it ended, in the time of this PC.
fn row(app: &App, subject: &str, words: &str) -> String {
    let jobs = app.backend.jobs().expect("jobs");
    let job = jobs.iter().find(|job| job.subject == subject && job.finished.is_some() && job.kind.is_transfer());
    let at = job.expect("finished").finished.expect("finished");
    format!("{words}. {}", time_at(at, local_offset_seconds))
}

async fn transfers(cx: &mut TestAppContext, height: f32) -> App {
    let start = Start { page: Some(PageArg::Transfers), ..Start::default() };
    App::start(cx, DemoState::Full, start, 1120.0, height).await
}

#[gpui_kit::test]
async fn a_failed_transfer_is_tried_again_or_removed(cx: &mut TestAppContext) {
    let app = transfers(cx, 1080.0).await;
    let failed = "Could not install the patch for Hollow Reach";
    assert!(!app.shows(cx, &format!("Hide details: {failed}")));
    app.click(cx, &format!("Details: {failed}"));
    assert!(app.shows(cx, &format!("Hide details: {failed}")));
    let failed_jobs = |app: &App| {
        let jobs = app.backend.jobs().expect("jobs");
        jobs.iter().filter(|job| matches!(job.state, JobState::Failed(_))).map(|job| job.id).collect::<Vec<_>>()
    };
    let before = failed_jobs(&app);
    app.click(cx, &format!("Try again: {failed}"));
    assert!(failed_jobs(&app).is_empty(), "a new job took its place");
    assert!(!app.shows(cx, &format!("Try again: {failed}")));
    assert!(!app.backend.jobs().expect("jobs").iter().any(|job| before.contains(&job.id)));
}

#[gpui_kit::test]
async fn the_keyboard_goes_on_beside_a_card_that_leaves(cx: &mut TestAppContext) {
    // The next thing that Tab reaches says where the focus is.
    let next = |app: &App, cx: &mut TestAppContext, name: &str| {
        app.press(cx, "tab");
        app.has_focus(cx, name)
    };
    let app = transfers(cx, 1080.0).await;
    app.tab_to(cx, "Remove from list: Could not install the patch for Hollow Reach");
    app.press(cx, "enter");
    assert!(next(&app, cx, "Resume or restore: Skyline Racers"), "the card above");
    // A job that is tried again goes on as another card, where the focus follows.
    let app = transfers(cx, 1080.0).await;
    app.tab_to(cx, "Try again: Could not install the patch for Hollow Reach");
    app.press(cx, "enter");
    assert!(next(&app, cx, "Cancel: Hollow Reach"), "the card that took its place");
}

#[gpui_kit::test]
async fn one_finished_transfer_can_be_removed_from_the_list(cx: &mut TestAppContext) {
    let app = transfers(cx, 1080.0).await;
    let jobs = |app: &App| app.backend.jobs().expect("jobs").len();
    let before = jobs(&app);
    let failed = "Remove from list: Could not install the patch for Hollow Reach";
    app.click(cx, failed);
    assert_eq!(jobs(&app), before - 1);
    assert!(!app.shows(cx, failed));
    // A row of the history, and its neighbour keeps the keyboard.
    app.scroll_down(cx, 2000.0);
    let ended = row(&app, "Project Meridian", "Received Project Meridian. Downloaded 2.1 GB instead of 48 GB");
    let time = ended.rsplit(". ").next().expect("a time");
    app.click(cx, &format!("Remove from list: Received Project Meridian, {time}"));
    assert_eq!(jobs(&app), before - 2);
    assert!(!app.shows(cx, &ended));
}

#[gpui_kit::test]
async fn pausing_and_opening_the_folder_work_from_a_card(cx: &mut TestAppContext) {
    let app = transfers(cx, 1080.0).await;
    app.click(cx, "Pause: Orbital Sandbox");
    assert!(app.shows(cx, "Resume: Orbital Sandbox"));
    assert!(!app.shows(cx, "Pause: Orbital Sandbox"));
    app.click(cx, "Show in library: Orbital Sandbox");
    assert!(matches!(cx.read(|cx| app.shell.read(cx).page()), Page::Item { .. }));
}

#[gpui_kit::test]
async fn cancelling_moves_a_transfer_to_the_history(cx: &mut TestAppContext) {
    let app = transfers(cx, 1080.0).await;
    app.click(cx, "Cancel: Orbital Sandbox");
    assert!(!app.shows(cx, "Cancel: Orbital Sandbox"));
    app.scroll_down(cx, 2000.0);
    let ended = row(&app, "Orbital Sandbox", "Did not receive Orbital Sandbox. Cancelled. Nothing was changed");
    assert!(app.shows(cx, &ended));
}

#[gpui_kit::test]
async fn clearing_removes_the_history_but_keeps_the_totals(cx: &mut TestAppContext) {
    let app = transfers(cx, 1080.0).await;
    let finished = |app: &App| app.backend.jobs().expect("jobs").iter().filter(|j| !j.state.is_active()).count();
    let totals = "2.1 GB downloaded instead of 48 GB, 95% less";
    assert!(finished(&app) > 0);
    assert!(app.shows(cx, totals));
    app.click(cx, "Clear finished");
    assert_eq!(finished(&app), 0);
    assert!(app.shows(cx, totals));
    assert!(!app.shows(cx, "Clear finished"));
}

#[gpui_kit::test]
async fn the_keyboard_reaches_the_end_of_a_long_history(cx: &mut TestAppContext) {
    let app = transfers(cx, 600.0).await;
    for n in 0..30 {
        let request = CreatePatch {
            new_folder: format!("D:/New/{n}").into(),
            base: PatchBase::OldFolder("D:/Old".into()),
            output: format!("D:/Patches/{n}.udmpatch").into(),
            preset: Preset::Balanced,
            label: None,
            notes: String::new(),
        };
        app.backend.create_patch(request).expect("started");
    }
    app.advance(cx, 600.0);
    let done = app.backend.jobs().expect("jobs");
    let done = done.iter().filter(|job| matches!(job.state, JobState::Completed(_))).count();
    assert!(done > 30);
    // The oldest entry is far below the window.
    let oldest = row(&app, "Project Meridian", "Received Project Meridian. Downloaded 2.1 GB instead of 48 GB");
    let oldest = oldest.as_str();
    let focused = |app: &App, cx: &mut TestAppContext| {
        app.act(cx, |window, _| window.try_find_by_label(oldest).and_then(|found| found.focused())) == Some(true)
    };
    assert!(!app.shows(cx, oldest));
    let presses = (0..80).take_while(|_| {
        app.press(cx, "tab");
        !focused(&app, cx)
    });
    assert!(presses.count() < 79);
    app.press(cx, "up");
    assert!(!focused(&app, cx));
    app.press(cx, "down");
    assert!(focused(&app, cx));
    app.press(cx, "enter");
    assert!(matches!(cx.read(|cx| app.shell.read(cx).page()), Page::Item { .. }));
}
