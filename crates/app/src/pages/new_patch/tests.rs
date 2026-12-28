//! The *New patch* page as a person uses it.

use gpui_kit::{Entity, TestAppContext};
use udm_api::{Backend as _, JobKind, JobState, PatchBase, PatchTarget, Preset};

use super::NewPatchPage;
use crate::cli::DemoState;
use crate::nav::{ItemTab, PatchSides, Place};
use crate::shell::View;
use crate::testing::App;

fn both_versions(app: &App) -> Place {
    let (item, old) = app.version("V1.4.0");
    let (_, new) = app.version("V1.4.1");
    let from = Some(PatchBase::KnownVersion { item, build: old });
    Place::NewPatch(PatchSides { from, to: Some(PatchTarget::KnownVersion { item, build: new }) })
}

/// The two sides of that patch as they are drawn.
const OLD: &str = "V1.4.0, Project Meridian · 47 GB";
const NEW: &str = "V1.4.1, Project Meridian · 48 GB";

fn patches(app: &App) -> usize {
    let jobs = app.backend.jobs().expect("jobs");
    jobs.iter().filter(|job| job.kind == JobKind::CreatePatch).count()
}

fn page(app: &App, cx: &TestAppContext) -> Entity<NewPatchPage> {
    match cx.read(|cx| app.shell.read(cx).view()) {
        Some(View::NewPatch(page)) => page,
        _ => panic!("the page of a new patch is in front"),
    }
}

#[gpui_kit::test]
async fn a_folder_offers_the_patch_from_the_version_before(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::Folder { id: app.meridian(), tab: ItemTab::default() });
    app.click(cx, "Create patch");
    assert!(app.shows(cx, OLD));
    assert!(app.shows(cx, NEW));
    assert!(app.has_focus(cx, "Create patch"));
}

#[gpui_kit::test]
async fn two_versions_become_a_patch_with_the_keyboard_alone(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.press(cx, "ctrl-n");
    app.tab_to(cx, "Choose the old version");
    app.press(cx, "enter");
    app.input(cx, "meridian 1.4.0");
    app.press(cx, "enter");
    assert!(app.shows(cx, OLD));
    assert!(app.shows(cx, NEW), "the installed version is the other side");
    assert!(app.has_focus(cx, "Create patch"));
    app.press(cx, "enter");
    assert_eq!(patches(&app), 1);
    app.advance(cx, 20.0);
    assert!(app.has_focus(cx, "Show in Explorer"));
}

#[gpui_kit::test]
async fn a_side_that_is_filled_in_is_a_suggestion_only(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::NewPatch(PatchSides::default()));
    let pick = |cx: &mut TestAppContext, side: &str, words: &str| {
        app.click(cx, side);
        app.input(cx, words);
        app.press(cx, "enter");
    };
    pick(cx, "Choose the new version", "meridian 1.4.1");
    assert!(app.shows(cx, OLD), "the version before the installed one");
    app.click(cx, "Remove V1.4.0");
    assert!(!app.shows(cx, "Create patch"), "one side is not enough");
    pick(cx, "Choose the old version", "meridian 1.3.9");
    assert!(app.shows(cx, NEW), "what was chosen stays");
    // Nothing says what a version without an older one could come from.
    app.click(cx, "Remove V1.3.9");
    app.click(cx, "Remove V1.4.1");
    pick(cx, "Choose the new version", "skyline");
    assert!(app.shows(cx, "Choose the old version"));
}

#[gpui_kit::test]
async fn leaving_the_list_of_versions_changes_nothing(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::NewPatch(PatchSides::default()));
    app.click(cx, "Choose the old version");
    assert!(app.shows(cx, "Project Meridian, V1.4.1, Installed"));
    app.press(cx, "escape");
    assert!(!app.shows(cx, "Project Meridian, V1.4.1, Installed"));
    assert!(app.shows(cx, "Choose the old folder"));
}

#[gpui_kit::test]
async fn the_work_goes_on_behind_another_page(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.press(cx, "enter");
    assert_eq!(patches(&app), 1);
    assert!(app.shows(cx, "Cancel this task"));
    // The button that had the focus is gone; the shortcuts still work.
    app.press(cx, "ctrl-w");
    assert_eq!(app.place(cx), Place::Home);
    app.advance(cx, 2.0);
    app.go(cx, both_versions(&app));
    assert!(app.shows(cx, "Cancel this task"));
    app.advance(cx, 10.0);
    assert!(app.shows(cx, "1.4 GB instead of 48 GB"));
    let jobs = app.backend.jobs().expect("jobs");
    assert!(jobs.iter().any(|job| job.kind == JobKind::CreatePatch && matches!(job.state, JobState::Completed(_))));
    app.click(cx, "New patch");
    assert!(app.shows(cx, "Choose the old folder"), "empty again");
}

#[gpui_kit::test]
async fn two_dropped_folders_fill_both_sides_and_can_be_swapped(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::NewPatch(PatchSides::default()));
    assert!(!app.shows(cx, "Create patch"), "first the two sides, then the rest");
    app.drop_on(cx, "Drop a folder here", &["D:/Before", "D:/After"]);
    assert!(app.shows(cx, "Create patch"));
    assert!(app.shows(cx, "Before, D:/Before"));
    assert!(app.shows(cx, "After, D:/After"));
    assert!(!app.has_dialog(cx), "the window did not take them too");
    app.click(cx, "Swap From and To");
    app.click(cx, "Remove After");
    assert!(app.shows(cx, "Choose the old folder"), "After was on the From side");
    assert!(!app.shows(cx, "Create patch"));
}

#[gpui_kit::test]
async fn a_folder_dropped_on_a_side_takes_its_place(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::NewPatch(PatchSides::default()));
    app.drop_on(cx, "Drop a folder here", &["D:/Before", "D:/After"]);
    app.drop_on(cx, "Before, D:/Before", &["D:/Earlier"]);
    assert!(app.shows(cx, "Earlier, D:/Earlier"));
    assert!(app.shows(cx, "After, D:/After"), "the other side is left alone");
    assert!(!app.shows(cx, "Before, D:/Before"));
}

#[gpui_kit::test]
async fn a_folder_dropped_on_a_result_starts_the_next_patch(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.press(cx, "enter");
    app.advance(cx, 20.0);
    app.drop_on(cx, "1.4 GB instead of 48 GB", &["D:/Next"]);
    assert!(app.shows(cx, "Next, D:/Next"));
    assert!(app.has_focus(cx, "Choose the new folder"));
    assert!(!app.has_dialog(cx));
}

#[gpui_kit::test]
async fn the_same_thing_twice_is_not_a_patch(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (item, build) = app.version("V1.4.1");
    let sides = PatchSides {
        from: Some(PatchBase::KnownVersion { item, build }),
        to: Some(PatchTarget::KnownVersion { item, build }),
    };
    app.go(cx, Place::NewPatch(sides));
    assert!(app.shows(cx, "These are identical. There is nothing to patch."));
    assert!(!app.shows(cx, "Create patch"));
}

#[gpui_kit::test]
async fn a_patch_that_cannot_be_made_says_why_and_can_be_tried_again(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.backend.set_mode(DemoState::Error);
    app.click(cx, "Create patch");
    assert!(app.tells_failure(cx));
    app.backend.set_mode(DemoState::Full);
    assert_eq!(patches(&app), 0);
    app.click(cx, "Create patch");
    assert_eq!(patches(&app), 1);
}

#[gpui_kit::test]
async fn a_cancelled_patch_leads_back_to_what_was_filled_in(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.press(cx, "enter");
    app.click(cx, "Cancel this task");
    app.click(cx, "Back");
    assert!(app.shows(cx, OLD));
    assert!(app.has_focus(cx, "Create patch"));
}

#[gpui_kit::test]
async fn the_folder_to_save_to_stays_when_a_side_changes(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    let page = page(&app, cx);
    app.act(cx, |window, cx| page.update(cx, |page, cx| page.save_as("E:/Out/mine".as_ref(), window, cx)));
    assert!(app.shows(cx, "Save to E:/Out/mine.udmpatch"));
    app.click(cx, "Swap From and To");
    assert!(app.shows(cx, "Save to E:/Out"), "the name was for the other direction");
}

#[gpui_kit::test]
async fn speed_or_size_starts_as_in_the_settings(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let mut settings = app.backend.settings().expect("settings");
    settings.preset = Preset::MaximumSavings;
    app.backend.save_settings(settings).expect("saved");
    app.advance(cx, 0.1);
    app.go(cx, both_versions(&app));
    let page = page(&app, cx);
    assert_eq!(page.read_with(cx, |page, cx| page.preset(cx)), 2);
    app.click(cx, "Options");
    app.click(cx, "Speed or size: Fast");
    assert_eq!(page.read_with(cx, |page, cx| page.preset(cx)), 0);
}

#[gpui_kit::test]
async fn a_folder_with_a_problem_keeps_the_button_off(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.drop_on(cx, NEW, &["D:/Games/New folder"]);
    assert!(app.shows(cx, "New folder, There is nothing in it."));
    assert!(app.is_disabled(cx, "Create patch"));
    app.press(cx, "ctrl-w");
    assert_eq!(app.place(cx), Place::Home, "a button that is off does not swallow the keys");
}

#[gpui_kit::test]
async fn a_last_folder_that_is_gone_is_not_offered(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let save_in = |cx: &mut TestAppContext, folder: &str| {
        app.act(cx, |_, cx| {
            let folder = Some(folder.into());
            crate::app::store(cx)
                .update(cx, |store, cx| store.change_settings(|settings| settings.patch_folder = folder, cx));
        });
    };
    save_in(cx, "D:/Missing/Patches");
    app.go(cx, both_versions(&app));
    assert!(!app.shows(cx, "Save to D:/Missing/Patches"));
    save_in(cx, "D:/Patches");
    assert!(app.shows(cx, "Save to D:/Patches"));
}
