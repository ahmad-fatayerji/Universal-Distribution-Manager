//! The *Apply a patch* page as a person uses it.

use std::path::{Path, PathBuf};

use gpui_kit::TestAppContext;
use udm_api::{Backend as _, JobKind};

use super::{Opened, Signer, caution};
use crate::cli::DemoState;
use crate::demo::DemoBackend;
use crate::nav::Place;
use crate::testing::App;

fn installs(app: &App) -> usize {
    let jobs = app.backend.jobs().expect("jobs");
    jobs.iter().filter(|job| job.kind == JobKind::InstallPatch).count()
}

async fn open(cx: &mut TestAppContext, file: &str) -> App {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::ApplyPatch { file: Some(PathBuf::from(file)) });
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
    assert_eq!(caution(&opened.signer), None);
    let stranger = read("D:/in/stranger.udmpatch").expect("a sample patch").signer;
    assert_eq!(stranger, Signer::Stranger);
    assert!(caution(&stranger).is_some_and(|(title, _)| title.contains("someone you don't know")));
    assert_eq!(read("D:/in/unsigned.udmpatch").expect("a sample patch").signer, Signer::Nobody);
    assert!(read("D:/in/damaged.udmpatch").is_err());
}

#[gpui_kit::test]
async fn the_fitting_folder_is_filled_in_and_enter_applies(cx: &mut TestAppContext) {
    let app = open(cx, "D:/in/update.udmpatch").await;
    assert!(app.shows(cx, "V1.4.1 becomes V1.4.2"));
    let before = installs(&app);
    app.press(cx, "enter");
    assert_eq!(installs(&app), before + 1);
    assert!(app.shows(cx, "Cancel this task"));
    app.advance(cx, 30.0);
    assert!(app.shows(cx, "Project Meridian is now V1.4.2"));
    app.click(cx, "Open folder");
    assert!(matches!(app.place(cx), Place::Folder { id, .. } if id == app.meridian()));
}

#[gpui_kit::test]
async fn a_stranger_is_named_as_one(cx: &mut TestAppContext) {
    let app = open(cx, "D:/in/stranger.udmpatch").await;
    let said = |cx: &mut TestAppContext| {
        app.act(cx, |window, _| {
            use gpui_kit::test::TestQueryExt as _;
            let groups = window.find_all_by_role(gpui_kit::Role::Group).into_iter();
            groups
                .filter_map(|group| group.label().map(str::to_string))
                .filter(|l| l.contains("someone you don't know"))
                .collect::<Vec<_>>()
        })
    };
    let notice = said(cx);
    assert_eq!(notice.len(), 1, "once is enough: {notice:?}");
    // A program that has files open is more urgent, so the patch itself says it.
    let single = app.backend.library().expect("sample library")[3].path.clone();
    app.click(cx, "Remove Project Meridian");
    assert_eq!(said(cx).len(), 1, "before there is a folder too");
    app.drop_on(cx, "Drop a folder here", &[&single.display().to_string()]);
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "Check again"));
    assert_eq!(said(cx).len(), 1);
    app.click(cx, "Check again");
    app.advance(cx, 1.0);
    assert_eq!(said(cx), notice);
}

#[gpui_kit::test]
async fn a_patch_for_another_version_says_so(cx: &mut TestAppContext) {
    let app = open(cx, "D:/in/other.udmpatch").await;
    assert!(app.shows(cx, "Choose folder"), "no folder is filled in");
    app.drop_on(cx, "Drop a folder here", &["D:/Games/Project Meridian"]);
    app.advance(cx, 1.0);
    assert!(!app.shows(cx, "Apply"));
    assert!(!app.shows(cx, "Try again"), "it would only fail again");
    app.click(cx, "Remove Project Meridian");
    assert!(app.shows(cx, "Choose folder"));
}

#[gpui_kit::test]
async fn a_cancelled_change_can_be_looked_at_and_applied_again(cx: &mut TestAppContext) {
    let app = open(cx, "D:/in/update.udmpatch").await;
    app.press(cx, "enter");
    // The button that had the focus is gone; the shortcuts still work.
    app.press(cx, "ctrl-tab");
    assert_eq!(app.place(cx), Place::Home);
    app.press(cx, "ctrl-tab");
    app.click(cx, "Cancel this task");
    assert!(app.shows(cx, "Back"));
    app.click(cx, "Back");
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "V1.4.1 becomes V1.4.2"));
    assert!(!app.is_disabled(cx, "Apply"));
}

#[gpui_kit::test]
async fn the_tab_is_called_what_it_shows(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::ApplyPatch { file: None });
    app.drop_on(cx, "Drop a patch here", &["D:/in/update.udmpatch"]);
    assert_eq!(app.place(cx), Place::ApplyPatch { file: Some("D:/in/update.udmpatch".into()) });
    assert!(app.shows(cx, "Close update.udmpatch"));
    // So another one does not end up in its place.
    app.press(cx, "ctrl-o");
    assert_eq!(app.place(cx), Place::ApplyPatch { file: None });
    app.press(cx, "ctrl-shift-tab");
    app.advance(cx, 1.0);
    app.click(cx, "Remove V1.4.2");
    assert_eq!(app.place(cx), Place::ApplyPatch { file: None });
}

#[gpui_kit::test]
async fn a_failure_behind_another_tab_is_told(cx: &mut TestAppContext) {
    let app = open(cx, "D:/in/update.udmpatch").await;
    app.press(cx, "enter");
    let before = app.toasts(cx);
    app.backend.break_latest();
    app.advance(cx, 6.0);
    assert_eq!(app.toasts(cx), before, "the page in front says it itself");
    app.click(cx, "Try again");
    app.advance(cx, 1.0);
    app.click(cx, "Apply");
    app.go(cx, Place::Home);
    app.backend.break_latest();
    app.advance(cx, 6.0);
    assert_eq!(app.toasts(cx), before + 1);
}

#[gpui_kit::test]
async fn a_damaged_patch_explains_itself(cx: &mut TestAppContext) {
    let app = open(cx, "D:/in/damaged.udmpatch").await;
    assert!(app.tells_failure(cx));
    assert!(app.shows(cx, "Choose patch"), "another one can be chosen");
}

#[gpui_kit::test]
async fn a_folder_can_be_dropped_and_taken_back(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::ApplyPatch { file: None });
    app.drop_on(cx, "Drop a folder here", &["D:/Elsewhere/Copy"]);
    assert!(app.shows(cx, "Copy, D:/Elsewhere/Copy"));
    app.drop_on(cx, "Drop a patch here", &["D:/in/update.udmpatch"]);
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "Copy, D:/Elsewhere/Copy"), "the chosen folder stays");
    assert!(!app.has_dialog(cx));
    app.click(cx, "Remove Copy");
    assert!(app.shows(cx, "Choose folder"));
}
