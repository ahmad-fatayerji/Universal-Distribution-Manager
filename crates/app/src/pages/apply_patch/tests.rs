//! The *Apply a patch* page as a person uses it.

use std::path::{Path, PathBuf};

use gpui_kit::TestAppContext;
use udm_api::{Backend as _, JobKind};

use super::{Opened, Signer};
use crate::cli::DemoState;
use crate::demo::DemoBackend;
use crate::nav::Place;
use crate::testing::App;

fn installs(app: &App) -> usize {
    let jobs = app.backend.jobs().expect("jobs");
    jobs.iter().filter(|job| job.kind == JobKind::InstallPatch).count()
}

/// Everything on the page that a screen reader says and that has `words` in it.
fn saying(app: &App, cx: &mut TestAppContext, words: &str) -> Vec<String> {
    let labels = app.labels(cx);
    labels.into_iter().filter(|label| label.contains(words)).collect()
}

async fn open(cx: &mut TestAppContext, file: &str) -> App {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::ApplyPatch { file: Some(PathBuf::from(file)), folder: None });
    app.advance(cx, 1.0);
    app
}

#[test]
fn a_patch_brings_the_folders_it_fits_and_who_signed_it() {
    let backend = DemoBackend::manual(DemoState::Full);
    let read = |file| Opened::read(&backend, Path::new(file));
    let opened = read("D:/in/update.udmpatch").expect("a sample patch");
    let first = &backend.library().expect("sample library")[0];
    let fitting: Vec<_> = opened.fitting().map(|folder| folder.path.clone()).collect();
    assert_eq!(fitting, std::slice::from_ref(&first.path));
    assert!(matches!(opened.signer, Signer::Known(_)));
    assert_eq!(opened.from.as_deref(), Some("V1.4.1"));
    assert_eq!(read("D:/in/stranger.udmpatch").expect("a sample patch").signer, Signer::Stranger);
    assert_eq!(read("D:/in/unsigned.udmpatch").expect("a sample patch").signer, Signer::Nobody);
    assert!(read("D:/in/damaged.udmpatch").is_err());
}

#[gpui_kit::test]
async fn the_fitting_folder_is_filled_in_and_enter_applies(cx: &mut TestAppContext) {
    let app = open(cx, "D:/in/update.udmpatch").await;
    assert!(app.shows(cx, "Project Meridian becomes V1.4.2"));
    assert!(app.shows(cx, "Folder: Project Meridian, D:\\Games\\Project Meridian"));
    let before = installs(&app);
    // An add-on would be switched off, so the button leads to the decision.
    app.press(cx, "enter");
    assert!(app.has_dialog(cx));
    assert_eq!(installs(&app), before);
    app.press(cx, "enter");
    assert_eq!(installs(&app), before + 1);
    assert!(!app.has_dialog(cx), "the page shows the work");
    assert!(app.shows(cx, "Cancel this task"));
    app.advance(cx, 30.0);
    assert!(app.shows(cx, "Project Meridian is now V1.4.2"));
    assert_eq!(saying(&app, cx, "V1.4.1 stays on this PC.").len(), 1);
    app.click(cx, "Done");
    assert!(matches!(app.place(cx), Place::Folder { id, .. } if id == app.meridian()));
}

#[gpui_kit::test]
async fn it_goes_ahead_without_a_question_where_nothing_is_to_be_decided(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let nebula = app.backend.library().expect("sample library")[2].clone();
    app.go(cx, Place::ApplyPatch { file: Some("D:/in/update.udmpatch".into()), folder: Some(nebula.path) });
    app.advance(cx, 1.0);
    let before = installs(&app);
    app.click(cx, "Apply patch");
    assert_eq!(installs(&app), before + 1, "the folder that was asked for");
    assert!(!app.has_dialog(cx));
    app.advance(cx, 1.0);
    let jobs = app.backend.jobs().expect("jobs");
    assert!(jobs.iter().any(|job| job.kind == JobKind::InstallPatch && job.collection == Some(nebula.id)));
}

#[gpui_kit::test]
async fn whether_the_version_before_stays_can_be_chosen_on_the_page(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let nebula = app.backend.library().expect("sample library").swap_remove(2);
    // With a safety copy the version before stays unless one says otherwise.
    app.backend.set_keep_copy(nebula.id, false).expect("switched off");
    app.go(cx, Place::ApplyPatch { file: Some("D:/in/update.udmpatch".into()), folder: Some(nebula.path) });
    app.advance(cx, 1.0);
    let before = installs(&app);
    app.click_containing(cx, "will be gone from this PC");
    app.click_containing(cx, "Keep ");
    app.click_containing(cx, "stays on this PC, so you can go back");
    app.click_containing(cx, "Do not keep");
    assert_eq!(saying(&app, cx, "will be gone from this PC").len(), 1);
    app.click(cx, "Apply patch");
    assert_eq!(installs(&app), before + 1);
    app.advance(cx, 60.0);
    assert!(app.shows(cx, "Done"));
    assert!(saying(&app, cx, "stays on this PC").is_empty(), "it is gone, as was said");
    assert!(saying(&app, cx, "Go back to").is_empty());
}

#[gpui_kit::test]
async fn a_stranger_is_named_as_one(cx: &mut TestAppContext) {
    let app = open(cx, "D:/in/stranger.udmpatch").await;
    assert_eq!(saying(&app, cx, "Signed by someone you don't know.").len(), 1, "once is enough");
    assert_eq!(saying(&app, cx, "Nothing in it is ever run.").len(), 1);
    // A program that has files open is said beside the button, and does not hide it.
    let single = app.backend.library().expect("sample library")[3].path.clone();
    app.drop_on(cx, "Folder: Project Meridian, D:\\Games\\Project Meridian", &[&single.display().to_string()]);
    app.advance(cx, 1.0);
    assert_eq!(saying(&app, cx, " first. ").len(), 1);
    assert_eq!(saying(&app, cx, "Signed by someone you don't know.").len(), 1);
    app.click(cx, "Apply patch…");
    app.click(cx, "Check again");
    app.advance(cx, 1.0);
    app.press(cx, "escape");
    assert!(saying(&app, cx, " first. ").is_empty(), "the page knows what the dialog found");
}

#[gpui_kit::test]
async fn a_patch_for_another_version_says_so(cx: &mut TestAppContext) {
    let app = open(cx, "D:/in/other.udmpatch").await;
    assert!(app.shows(cx, "It fits none of your folders"));
    assert!(app.shows(cx, "Choose folder"), "no folder is filled in");
    app.click(cx, "Choose folder…");
    app.click(cx, "Project Meridian, V1.4.1");
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "This patch does not fit"));
    assert!(app.shows(cx, "It is made for V1.4.0. Project Meridian has V1.4.1."));
    assert!(app.is_disabled(cx, "Apply patch"));
    assert!(!app.shows(cx, "Try again"), "it would only fail again");
}

#[gpui_kit::test]
async fn a_cancelled_change_can_be_looked_at_and_applied_again(cx: &mut TestAppContext) {
    let app = open(cx, "D:/in/update.udmpatch").await;
    app.press(cx, "enter");
    app.press(cx, "enter");
    // The button that had the focus is gone; the shortcuts still work.
    app.press(cx, "ctrl-w");
    assert_eq!(app.place(cx), Place::Home);
    app.press(cx, "ctrl-o");
    app.click(cx, "Cancel this task");
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "Project Meridian becomes V1.4.2"));
    assert!(!app.is_disabled(cx, "Apply patch…"));
}

#[gpui_kit::test]
async fn the_page_says_what_it_shows(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::ApplyPatch { file: None, folder: None });
    assert!(app.is_disabled(cx, "Apply patch"));
    app.drop_on(cx, "Choose patch", &["D:/in/update.udmpatch"]);
    assert_eq!(app.place(cx), Place::ApplyPatch { file: Some("D:/in/update.udmpatch".into()), folder: None });
    // Asking for the page again keeps what is on it.
    app.press(cx, "ctrl-o");
    assert!(matches!(app.place(cx), Place::ApplyPatch { file: Some(_), .. }));
}

#[gpui_kit::test]
async fn a_failure_behind_another_page_is_told(cx: &mut TestAppContext) {
    let app = open(cx, "D:/in/update.udmpatch").await;
    app.press(cx, "enter");
    app.press(cx, "enter");
    let before = app.toasts(cx);
    app.backend.break_latest();
    app.advance(cx, 6.0);
    assert_eq!(app.toasts(cx), before, "the page in front says it itself");
    app.click(cx, "Try again");
    app.advance(cx, 1.0);
    app.click(cx, "Apply patch…");
    app.click(cx, "Apply");
    app.go(cx, Place::Home);
    app.backend.break_latest();
    app.advance(cx, 6.0);
    assert_eq!(app.toasts(cx), before + 1);
}

#[gpui_kit::test]
async fn a_damaged_patch_explains_itself(cx: &mut TestAppContext) {
    let app = open(cx, "D:/in/damaged.udmpatch").await;
    assert!(app.shows(cx, "This file cannot be read"));
    assert!(app.shows(cx, "Details"));
    assert!(app.shows(cx, "Open another file…"), "another one can be chosen");
}

#[gpui_kit::test]
async fn a_chosen_folder_stays_when_the_patch_changes(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::ApplyPatch { file: None, folder: None });
    app.drop_on(cx, "Choose folder", &["D:/Elsewhere/Copy"]);
    assert!(app.shows(cx, "Folder: Copy, D:/Elsewhere/Copy"));
    app.drop_on(cx, "Choose patch", &["D:/in/update.udmpatch"]);
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "Folder: Copy, D:/Elsewhere/Copy"), "the chosen folder stays");
    assert!(!app.has_dialog(cx));
}
