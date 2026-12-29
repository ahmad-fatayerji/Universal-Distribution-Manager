//! The Activity panel through the real shell.

use gpui_kit::TestAppContext;
use udm_api::{Backend, JobState};

use crate::cli::DemoState;
use crate::nav::{Panel, Place};
use crate::shell::Start;
use crate::testing::App;
use crate::ui::{local_offset_seconds, time_at};

async fn activity(cx: &mut TestAppContext) -> App {
    let app = App::start(cx, DemoState::Full, Start::default(), 1120.0, 1400.0).await;
    app.panel(cx, Panel::Activity);
    app
}

/// The name of a history entry's remove button.
fn entry(app: &App, subject: &str, words: &str) -> String {
    let jobs = app.backend.jobs().expect("jobs");
    let job = jobs.iter().find(|job| job.subject == subject && job.finished.is_some() && job.kind.is_transfer());
    let at = job.expect("finished").finished.expect("finished");
    format!("{words}, {}", time_at(at, local_offset_seconds))
}

fn job_count(app: &App) -> usize {
    app.backend.jobs().expect("jobs").len()
}

#[gpui_kit::test]
async fn a_failed_job_is_tried_again_or_removed(cx: &mut TestAppContext) {
    let app = activity(cx).await;
    let failed = "Could not install the patch for Hollow Reach";
    app.click(cx, &format!("Details: {failed}"));
    let failed_jobs = |app: &App| {
        let jobs = app.backend.jobs().expect("jobs");
        jobs.iter().filter(|job| matches!(job.state, JobState::Failed(_))).map(|job| job.id).collect::<Vec<_>>()
    };
    let before = failed_jobs(&app);
    app.click(cx, &format!("Try again: {failed}"));
    assert!(failed_jobs(&app).is_empty(), "a new job took its place");
    assert!(!app.shows(cx, &format!("Try again: {failed}")));
    assert!(!app.backend.jobs().expect("jobs").iter().any(|job| before.contains(&job.id)));
    // The keyboard goes on with the job that took its place.
    assert!(app.has_focus(cx, "Cancel: Hollow Reach"));
}

#[gpui_kit::test]
async fn entries_are_removed_and_the_keyboard_goes_on_beside_them(cx: &mut TestAppContext) {
    let app = activity(cx).await;
    let before = job_count(&app);
    let failed = "Remove from list: Could not install the patch for Hollow Reach";
    app.tab_to(cx, failed);
    app.press(cx, "enter");
    assert_eq!(job_count(&app), before - 1);
    let received = entry(&app, "Project Meridian", "Remove from list: Downloaded Project Meridian");
    app.click(cx, &received);
    assert_eq!(job_count(&app), before - 2);
    assert!(!app.shows(cx, &received));
}

#[gpui_kit::test]
async fn pausing_cancelling_and_opening_the_folder_work(cx: &mut TestAppContext) {
    let app = activity(cx).await;
    app.click(cx, "Pause: Orbital Sandbox");
    assert!(app.shows(cx, "Resume: Orbital Sandbox"));
    assert!(!app.shows(cx, "Pause: Orbital Sandbox"));
    app.click(cx, "Show in library: Orbital Sandbox");
    assert!(matches!(cx.read(|cx| app.shell.read(cx).place()), Place::Folder { .. }));
    app.press(cx, "alt-left");
    app.click(cx, "Cancel: Orbital Sandbox");
    assert!(!app.shows(cx, "Cancel: Orbital Sandbox"));
}

#[gpui_kit::test]
async fn clearing_removes_the_history(cx: &mut TestAppContext) {
    let app = activity(cx).await;
    let finished = |app: &App| app.backend.jobs().expect("jobs").iter().filter(|j| !j.state.is_active()).count();
    assert!(finished(&app) > 0);
    app.click(cx, "Clear finished");
    assert_eq!(finished(&app), 0);
    assert!(!app.shows(cx, "Clear finished"));
}
