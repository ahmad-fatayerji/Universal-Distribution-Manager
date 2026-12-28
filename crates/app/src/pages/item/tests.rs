//! The item page and its dialogs, driven like a person would.

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{MouseButton, TestAppContext, Window, px};
use udm_api::{Backend, BuildId, CollectionId, FollowMode, ProfileInfo, Relationship, RetentionPolicy};
use udm_core::version::RelationBasis;

use crate::cli::DemoState;
use crate::nav::{Dialog, ItemTab, Page};
use crate::testing::App;

/// Opened on a tab of the sample item `at` in the order of `--item`, in a window
/// tall enough for most of it.
async fn open(cx: &mut TestAppContext, at: usize, tab: ItemTab) -> (App, CollectionId) {
    open_sized(cx, at, tab, 2400.0).await
}

async fn open_sized(cx: &mut TestAppContext, at: usize, tab: ItemTab, height: f32) -> (App, CollectionId) {
    let app = App::open(cx, height).await;
    let id = app.backend.library().expect("sample library")[at].id;
    app.go(cx, Page::Item { id, tab });
    (app, id)
}

impl App {
    /// Where something is, to compare places on the page.
    fn top_of(&self, cx: &mut TestAppContext, label: &str) -> f32 {
        self.act(cx, |window, _| window.find_by_label(label).bounds().top().as_f32())
    }

    fn profile(&self, id: CollectionId, at: usize) -> ProfileInfo {
        self.backend.profiles(id).expect("profiles")[at].clone()
    }

    fn title(&self, id: CollectionId, build: BuildId) -> String {
        let versions = self.backend.versions(id).expect("versions");
        versions.iter().find(|v| v.build == build).expect("still known").title().to_string()
    }
}

#[gpui_kit::test]
async fn a_folder_is_renamed_in_place_and_escape_keeps_the_old_name(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Overview).await;
    let name = |app: &App| app.backend.item(id).expect("item").item.name;
    app.click(cx, "Rename");
    app.input(cx, "HD");
    app.press(cx, "escape");
    assert_eq!(name(&app), "Project Meridian");
    assert!(app.shows(cx, "Rename"));

    // The old name is selected, so typing replaces it.
    app.click(cx, "Rename");
    app.input(cx, "Meridian Gold");
    app.press(cx, "enter");
    assert_eq!(name(&app), "Meridian Gold");
}

#[gpui_kit::test]
async fn both_directions_of_the_comparison_lead_on(cx: &mut TestAppContext) {
    let (app, _) = open(cx, 0, ItemTab::Overview).await;
    // Both directions are offered, side by side.
    assert_eq!(app.top_of(cx, "Share my version"), app.top_of(cx, "Receive this version"));
    app.click(cx, "Receive this version");
    assert!(app.has_dialog(cx));
    app.press(cx, "escape");
    // The header adds nothing to these two, and the tab is right below it.
    assert!(!app.shows(cx, "See versions"));
}

#[gpui_kit::test]
async fn the_header_offers_only_what_the_tab_does_not(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 1, ItemTab::Overview).await;
    let offers = |cx: &mut TestAppContext| app.act(cx, |window, _| window.find_all_by_label("Record changes…").len());
    assert_eq!(offers(cx), 1, "in the notice about the changes");
    app.go(cx, Page::Item { id, tab: ItemTab::Files });
    assert_eq!(offers(cx), 1, "in the header");
}

#[gpui_kit::test]
async fn an_offered_version_is_announced_with_a_way_to_it(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    // Before anything else is announced, which would lie on top of it.
    let announced = (0..60).any(|_| {
        app.advance(cx, 1.0);
        app.shows(cx, "View")
    });
    assert!(announced);
    // It slides in.
    cx.executor().advance_clock(std::time::Duration::from_millis(500));
    app.click(cx, "View");
    assert!(matches!(app.page(cx), Page::Item { tab: ItemTab::Overview, .. }));
}

#[gpui_kit::test]
async fn changed_files_can_be_recorded_or_put_back(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 1, ItemTab::Overview).await;
    let before = app.backend.versions(id).expect("versions").len();
    app.click(cx, "Restore files…");
    assert!(app.has_dialog(cx), "shows first what is put back");
    app.press(cx, "escape");
    app.click(cx, "Record changes…");
    app.click(cx, "Record changes");
    app.backend.advance(120.0);
    cx.run_until_parked();
    assert_eq!(app.backend.versions(id).expect("versions").len(), before + 1);
    assert!(!app.shows(cx, "Restore files…"));
}

#[gpui_kit::test]
async fn versions_are_sorted_by_what_the_button_says(cx: &mut TestAppContext) {
    let (app, _) = open(cx, 0, ItemTab::Versions).await;
    let (newest, installed) = ("Receive this version: V1.4.2", "More actions: V1.4.1");
    let unknown = "Receive this version: Unknown version";
    assert!(app.top_of(cx, newest) < app.top_of(cx, installed));
    assert!(app.top_of(cx, "Go back to this version: V1.3.9") < app.top_of(cx, unknown), "unknown dates come last");
    app.click(cx, "Sort: Release date");
    app.click(cx, "Installed");
    assert!(app.shows(cx, "Sort: Installed"));
    // Only the installed one has such a date.
    assert!(app.top_of(cx, installed) < app.top_of(cx, newest));
}

#[gpui_kit::test]
async fn a_version_opens_its_details_and_offers_the_right_direction(cx: &mut TestAppContext) {
    let (app, _) = open(cx, 0, ItemTab::Versions).await;
    assert!(app.shows(cx, "Receive this version: V1.4.2"));
    assert!(app.shows(cx, "Go back to this version: V1.4.0"));
    assert!(!app.shows(cx, "Go back to this version: V1.4.1"), "the installed one");
    let (details, edit) = ("Details: V1.4.2, Released: December 28, 2026", "Edit version information: V1.4.2");
    assert!(!app.shows(cx, edit));
    app.click(cx, details);
    app.click(cx, edit);
    assert!(app.has_dialog(cx));
    app.press(cx, "escape");
    app.click(cx, details);
    assert!(!app.shows(cx, edit));
}

#[gpui_kit::test]
async fn tab_reaches_the_end_of_a_history_that_is_longer_than_the_window(cx: &mut TestAppContext) {
    let (app, _) = open_sized(cx, 0, ItemTab::Versions, 560.0).await;
    let last = "Follow new versions: Ahmad: tell me";
    assert!(!app.shows(cx, last), "far below the window, so it is not drawn");
    app.tab_to(cx, last);
    let bottom = app.act(cx, |window, _| window.find_by_label(last).bounds().bottom());
    assert!(bottom <= px(560.0), "scrolled into view: {bottom:?}");
}

#[gpui_kit::test]
async fn what_to_keep_and_whom_to_follow_are_saved(cx: &mut TestAppContext) {
    let (app, id) = open_sized(cx, 0, ItemTab::Versions, 900.0).await;
    let item = |app: &App| app.backend.item(id).expect("item");
    app.tab_to(cx, "Keep previous versions: The last 3");
    app.press(cx, "enter");
    app.click(cx, "All of them");
    assert_eq!(item(&app).retention, RetentionPolicy::KeepAll);

    app.tab_to(cx, "Follow new versions: Ahmad: tell me");
    app.press(cx, "enter");
    app.click(cx, "Off");
    assert!(item(&app).following.is_none());
    // Installing by itself is never one click away.
    app.click(cx, "Follow new versions: Off");
    app.click(cx, "Install Alex's versions automatically…");
    assert!(item(&app).following.is_none());
    app.press(cx, "enter");
    assert!(item(&app).following.is_none(), "Enter does not agree to it");
    app.click(cx, "Follow new versions: Off");
    app.click(cx, "Install Alex's versions automatically…");
    app.click(cx, "Install automatically");
    assert_eq!(item(&app).following.map(|f| f.mode), Some(FollowMode::Install));
}

#[gpui_kit::test]
async fn save_is_offered_only_for_a_change_and_settles_the_name(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Versions).await;
    let build = app.backend.versions(id).expect("versions")[0].build;
    app.dialog(cx, Dialog::VersionInfo { item: id, build });
    // Nothing changed yet: Enter neither saves nor closes.
    app.press(cx, "enter");
    assert!(app.has_dialog(cx));
    // The name has the focus once it is there.
    app.input(cx, "Harbour Fix");
    app.press(cx, "enter");
    assert!(!app.has_dialog(cx));
    assert_eq!(app.title(id, build), "Harbour Fix");
}

#[gpui_kit::test]
async fn information_that_cannot_be_saved_stays_in_the_form(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Versions).await;
    let build = app.backend.versions(id).expect("versions")[0].build;
    app.dialog(cx, Dialog::VersionInfo { item: id, build });
    app.input(cx, "Harbour Fix");
    app.backend.set_mode(DemoState::Error);
    app.press(cx, "enter");
    assert!(app.shows(cx, "Details"), "says what went wrong");
    app.backend.set_mode(DemoState::Full);
    app.click(cx, "Save information");
    assert!(!app.has_dialog(cx));
    assert_eq!(app.title(id, build), "Harbour Fix");
}

#[gpui_kit::test]
async fn a_dialog_that_cannot_load_tries_again(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Versions).await;
    let build = app.backend.versions(id).expect("versions")[0].build;
    for (dialog, content) in [
        (Dialog::VersionInfo { item: id, build }, "Version number"),
        (Dialog::Relate { item: id, build }, "Compared with: V1.4.1"),
    ] {
        app.backend.set_mode(DemoState::Error);
        app.dialog(cx, dialog);
        assert!(!app.shows(cx, content), "an empty form would look as if nothing were known");
        app.backend.set_mode(DemoState::Full);
        app.click(cx, "Try again");
        assert!(app.shows(cx, content));
        app.press(cx, "escape");
    }
}

#[gpui_kit::test]
async fn a_disputed_date_is_settled_by_choosing(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Versions).await;
    let disputed = app.backend.versions(id).expect("versions").into_iter().find(|v| !v.conflicts.is_empty());
    let build = disputed.expect("one is disputed").build;
    app.dialog(cx, Dialog::VersionInfo { item: id, build });
    app.click(cx, "September 9, 2026 · from Alex");
    app.click(cx, "Save information");
    assert!(!app.has_dialog(cx));
    let settled = app.backend.versions(id).expect("versions").into_iter().find(|v| v.build == build);
    let settled = settled.expect("still known");
    assert!(settled.conflicts.is_empty());
    assert_eq!(settled.dates.released.map(|r| r.value.iso()), Some("2026-09-09".into()));
}

#[gpui_kit::test]
async fn an_order_against_the_release_history_cannot_be_saved(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Versions).await;
    let newest = app.backend.versions(id).expect("versions")[0].build;
    app.dialog(cx, Dialog::Relate { item: id, build: newest });
    app.click(cx, "Older");
    app.click(cx, "Save");
    app.press(cx, "enter");
    assert!(app.has_dialog(cx));
    app.click(cx, "Newer");
    app.click(cx, "Save");
    assert!(!app.has_dialog(cx));
}

#[gpui_kit::test]
async fn a_statement_about_another_version_changes_what_is_offered(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Versions).await;
    let relationship = |app: &App, build| {
        let versions = app.backend.versions(id).expect("versions");
        versions.iter().find(|v| v.build == build).expect("known").relationship
    };
    let other = app.backend.versions(id).expect("versions")[1].build;
    app.dialog(cx, Dialog::Relate { item: id, build: other });
    // Enter says nothing as long as nothing is chosen.
    app.press(cx, "enter");
    assert!(app.has_dialog(cx));
    app.click(cx, "Older");
    app.click(cx, "Save");
    assert!(!app.has_dialog(cx));
    assert_eq!(relationship(&app, other), Relationship::Older(RelationBasis::Person));
    assert!(app.shows(cx, "Go back to this version: December Update"));
}

#[gpui_kit::test]
async fn changing_a_switch_on_the_active_profile_asks_to_apply(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Profiles).await;
    let active = |app: &App| app.profile(id, 0);
    assert!(!app.shows(cx, "Apply changes…"));
    // The one that does not fit cannot be switched on.
    app.click(cx, "Use Old HUD");
    assert!(!active(&app).packages[2].enabled);
    assert!(!app.shows(cx, "Apply changes…"));
    app.click(cx, "Use Better Lighting");
    assert!(!active(&app).packages[1].enabled);
    // The switch is small, so a little beside it is close enough, and counts once.
    app.act(cx, |window, cx| {
        let switch = window.find_by_label("Use HD Texture Pack").bounds();
        let above = gpui_kit::point(switch.center().x, switch.top() - px(5.0));
        window.pointer_down(above, MouseButton::Left, cx);
        window.pointer_up(above, MouseButton::Left, cx);
    });
    assert!(!active(&app).packages[0].enabled);
    assert!(active(&app).needs_apply);
    app.click(cx, "Apply changes…");
    assert!(app.has_dialog(cx));
}

#[gpui_kit::test]
async fn add_ons_are_reordered_by_button_key_and_dragging(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Profiles).await;
    let order = |app: &App| app.profile(id, 0).packages.iter().map(|e| e.package).collect::<Vec<_>>();
    let [textures, lighting, hud] = order(&app)[..] else { panic!("three add-ons") };

    app.tab_to(cx, "Move down: HD Texture Pack");
    app.press(cx, "enter");
    assert_eq!(order(&app), [lighting, textures, hud]);
    // At the end the pressed button is no longer possible; the other one has the focus.
    app.press(cx, "enter");
    assert_eq!(order(&app), [lighting, hud, textures]);
    assert!(app.has_focus(cx, "Move up: HD Texture Pack"));

    app.press(cx, "alt-up");
    app.press(cx, "alt-up");
    app.press(cx, "alt-up");
    assert_eq!(order(&app), [textures, lighting, hud]);
    app.press(cx, "up");
    app.press(cx, "down");
    assert_eq!(order(&app), [textures, lighting, hud], "only together with Alt");

    app.act(cx, |window, cx| {
        // The handle is to the left of the switch.
        let grip = |window: &Window, switch| {
            let switch = window.find_by_label(switch).bounds();
            gpui_kit::point(switch.left() - px(20.0), switch.center().y)
        };
        let (from, to) = (grip(window, "Use Old HUD"), grip(window, "Use HD Texture Pack"));
        window.drag(from, to, cx);
    });
    assert_eq!(order(&app), [hud, textures, lighting]);
}

#[gpui_kit::test]
async fn a_profile_is_renamed_duplicated_and_deleted(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Profiles).await;
    let names = |app: &App| app.backend.profiles(id).expect("profiles").into_iter().map(|p| p.name).collect::<Vec<_>>();
    app.click(cx, "Profile actions: Photo mode");
    app.click(cx, "Rename…");
    app.input(cx, "Screenshots");
    app.press(cx, "enter");
    assert_eq!(names(&app), ["HD textures", "Screenshots"]);

    app.click(cx, "Profile actions: Screenshots");
    app.click(cx, "Duplicate…");
    app.press(cx, "enter");
    assert_eq!(names(&app), ["HD textures", "Screenshots", "Screenshots copy"]);

    app.click(cx, "Profile actions: Screenshots copy");
    app.click(cx, "Delete profile…");
    app.press(cx, "enter");
    assert_eq!(names(&app).len(), 3, "Enter does not delete");
    app.click(cx, "Profile actions: Screenshots copy");
    app.click(cx, "Delete profile…");
    app.click(cx, "Delete profile");
    assert_eq!(names(&app), ["HD textures", "Screenshots"]);

    // The one in use cannot be deleted.
    app.click(cx, "Profile actions: HD textures");
    app.click(cx, "Delete profile (in use)");
    assert!(!app.has_dialog(cx));
}

#[gpui_kit::test]
async fn a_form_that_failed_stays_open_and_says_why(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Profiles).await;
    app.click(cx, "Profile actions: Photo mode");
    app.click(cx, "Rename…");
    app.input(cx, "Photo mode two");
    app.backend.set_mode(DemoState::Error);
    app.press(cx, "enter");
    assert!(app.shows(cx, "Details"), "says what went wrong");
    app.backend.set_mode(DemoState::Full);
    app.press(cx, "enter");
    assert!(!app.shows(cx, "Name of the profile"));
    assert_eq!(app.profile(id, 1).name, "Photo mode two");
}

#[gpui_kit::test]
async fn an_add_on_that_is_made_joins_the_profile_switched_off(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 1, ItemTab::Profiles).await;
    app.backend.create_profile(id, "Tuned", &[]).expect("created");
    cx.run_until_parked();
    app.click(cx, "Show Tuned");
    app.click(cx, "Add add-on…");
    app.click(cx, "What is changed in this folder now");
    app.click(cx, "Review files");
    app.advance(cx, 2.0);
    app.click(cx, "Add add-on");
    app.advance(cx, 10.0);
    // The profile that was open is the one that is offered.
    app.click(cx, "Add it to a profile");
    app.click(cx, "Add to profile");
    let entries = app.profile(id, 0).packages;
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].enabled, "nothing is switched on by itself");
}

#[gpui_kit::test]
async fn a_new_profile_needs_a_name_of_its_own(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Profiles).await;
    let count = |app: &App| app.backend.profiles(id).expect("profiles").len();
    app.click(cx, "New profile…");
    app.press(cx, "enter");
    app.input(cx, "Photo mode");
    app.press(cx, "enter");
    assert_eq!(count(&app), 2);
    app.input(cx, " two");
    app.press(cx, "enter");
    assert_eq!(count(&app), 3);
    // The new one is shown.
    assert!(app.shows(cx, "Profile actions: Photo mode two"));
}

#[gpui_kit::test]
async fn patterns_are_checked_before_they_are_saved(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Files).await;
    let patterns = |app: &App| app.backend.file_scope(id).expect("scope").patterns;
    assert!(!app.shows(cx, "Save and read again"));
    app.click(cx, "Add pattern");
    assert!(!app.shows(cx, "Save and read again"));
    app.click(cx, "Leave out *.log");
    app.click(cx, "Save and read again");
    assert_eq!(patterns(&app), ["*.log"]);
}

#[gpui_kit::test]
async fn removing_from_the_library_asks_first_and_says_the_files_stay(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Overview).await;
    app.click(cx, "More actions");
    app.click(cx, "Remove from library…");
    assert!(app.has_dialog(cx));
    // Cancel has the focus, so Enter removes nothing.
    app.press(cx, "enter");
    assert!(app.backend.item(id).is_ok());
    app.click(cx, "More actions");
    app.click(cx, "Remove from library…");
    app.click(cx, "Remove from library");
    assert!(app.backend.item(id).is_err());
    assert_eq!(app.page(cx), Page::Library);
}

#[gpui_kit::test]
async fn an_empty_folder_says_so_and_offers_nothing_that_cannot_work(cx: &mut TestAppContext) {
    let app = App::open(cx, 1400.0).await;
    let offer = app.backend.shared_items().expect("offers");
    let offer = offer.iter().find(|offer| offer.name == "Voxel Workshop").expect("offered");
    let id = offer.collection;
    app.backend.link_shared_item(id, udm_api::LinkTarget::NewFolder("D:/Games/new".into())).expect("linked");
    cx.run_until_parked();
    app.go(cx, Page::Item { id, tab: ItemTab::Overview });
    assert!(app.is_disabled(cx, "Share this folder"));
    app.click(cx, "See versions");
    app.go(cx, Page::Item { id, tab: ItemTab::Profiles });
    assert!(!app.shows(cx, "Add add-on…"));
}
