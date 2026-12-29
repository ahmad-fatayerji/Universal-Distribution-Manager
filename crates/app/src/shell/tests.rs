//! What the window itself does: its pages and the way back, what goes on while
//! they are left, and drops.

use gpui_kit::test::TestEventExt as _;
use gpui_kit::{EntityId, MouseButton, NavigationDirection, TestAppContext, px};
use udm_api::{Backend as _, JobState, PatchBase, PatchTarget};

use super::{Shell, Start};
use crate::cli::DemoState;
use crate::nav::{Dialog, ItemTab, Panel, PatchSides, Place, SettingsSection};
use crate::store::{StoreEvent, UsedInvitation};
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
    app.press(cx, "ctrl-j");
    let new = places(&app, cx)[2].clone();
    assert_eq!(places(&app, cx)[..2], [Place::Home, folder(id)]);
    assert!(matches!(&new, Place::NewPatch(sides) if sides.to.is_some()), "it begins with the folder: {new:?}");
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
async fn the_back_button_of_the_mouse_goes_back(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    app.go(cx, folder(app.meridian()));
    app.act(cx, |window, cx| {
        let back = MouseButton::Navigate(NavigationDirection::Back);
        window.pointer_down(gpui_kit::point(px(400.0), px(500.0)), back, cx);
        window.pointer_up(gpui_kit::point(px(400.0), px(500.0)), back, cx);
    });
    assert_eq!(app.place(cx), Place::Home);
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

/// The create page of a folder, with its installed version as the new side.
fn create(app: &App, from: Option<PatchBase>) -> Place {
    let id = app.meridian();
    let build = app
        .backend
        .library()
        .expect("library")
        .iter()
        .find(|item| item.id == id)
        .and_then(|item| item.version.as_ref().map(|version| version.build));
    let to = Some(PatchTarget::KnownVersion { item: id, build: build.expect("a version") });
    Place::NewPatch(PatchSides { from, to })
}

fn view(app: &App, cx: &mut TestAppContext) -> EntityId {
    cx.read(|cx| app.shell.read(cx).view().expect("a page").any().entity_id())
}

#[gpui_kit::test]
async fn a_create_page_is_there_as_it_was_left_until_other_sides_are_asked_for(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    let asked = create(&app, None);
    app.go(cx, asked.clone());
    let page = view(&app, cx);
    // One side is chosen on the page.
    let chosen = create(&app, Some(PatchBase::OldFolder("D:/Old".into())));
    app.act(cx, |window, cx| crate::nav::page_shows(page, chosen.clone(), window, cx));
    app.press(cx, "ctrl-w");
    app.go(cx, asked);
    assert_eq!((view(&app, cx), app.place(cx)), (page, chosen));
    app.press(cx, "ctrl-w");
    app.go(cx, create(&app, Some(PatchBase::OldFolder("D:/Other".into()))));
    assert_ne!(view(&app, cx), page);
}

#[gpui_kit::test]
async fn the_create_page_of_a_removed_folder_goes_with_it(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    let id = app.meridian();
    app.go(cx, folder(id));
    app.go(cx, create(&app, None));
    app.press(cx, "ctrl-j");
    app.backend.remove_item(id).expect("removed");
    cx.run_until_parked();
    assert_eq!(places(&app, cx), [Place::Home, Place::Activity], "neither is on the way back");
}

#[gpui_kit::test]
async fn friends_and_activity_are_pages_that_close_again(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    app.panel(cx, Panel::People);
    assert_eq!(panel(&app, cx), Some(Panel::People));
    app.press(cx, "ctrl-j");
    assert_eq!(panel(&app, cx), Some(Panel::Activity));
    app.click(cx, "Back");
    app.click(cx, "Back");
    assert_eq!(app.place(cx), Place::Home);
}

#[gpui_kit::test]
async fn a_version_that_came_while_one_looked_elsewhere_is_named(cx: &mut TestAppContext) {
    let app = App::start(cx, DemoState::Calm, Start::default(), 1120.0, 760.0).await;
    app.click(cx, "Get Milestone 12 from Robin");
    app.advance(cx, 2.0);
    app.click(cx, "Update");
    app.go(cx, folder(app.meridian()));
    app.advance(cx, 60.0);
    assert!(app.shows(cx, "Orbital Sandbox is now Milestone 12"));
    app.click(cx, "Open");
    let library = app.backend.library().expect("library");
    let orbital = library.iter().find(|item| item.name == "Orbital Sandbox").expect("in the sample");
    assert_eq!(app.place(cx), folder(orbital.id));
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

#[gpui_kit::test]
async fn a_toast_offers_no_way_to_the_page_one_is_on(cx: &mut TestAppContext) {
    let app = App::open(cx, 740.0).await;
    let id = app.meridian();
    for (place, opens) in [(Place::Folder { id, tab: ItemTab::Versions }, false), (Place::Home, true)] {
        app.go(cx, place);
        app.backend.scan(id).expect("started");
        app.advance(cx, 8.0);
        let labels = app.labels(cx);
        assert!(labels.iter().any(|label| label.ends_with("Project Meridian")), "it says so: {labels:?}");
        assert_eq!(app.shows(cx, "Open"), opens, "{labels:?}");
    }
}

#[gpui_kit::test]
async fn a_toast_never_lies_on_the_buttons_of_a_dialog(cx: &mut TestAppContext) {
    let app = App::open(cx, 740.0).await;
    app.backend.scan(app.meridian()).expect("started");
    app.advance(cx, 8.0);
    let below = app.top_of(cx, "Dismiss");
    app.dialog(cx, Dialog::Group { id: None });
    assert!(app.top_of(cx, "Dismiss") < app.top_of(cx, "Cancel"));
    app.press(cx, "escape");
    app.act(cx, |_, _| ());
    assert_eq!(app.top_of(cx, "Dismiss"), below);
}

#[gpui_kit::test]
async fn who_used_an_invitation_is_told_unless_the_page_shows_it(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    let used = |group: Option<&str>, offered: Option<&str>| {
        StoreEvent::InvitationUsed(UsedInvitation {
            by: "Robin".into(),
            group: group.map(str::to_string),
            offered: offered.map(str::to_string),
        })
    };
    let toasts = app.toasts(cx);
    let tell = |cx: &mut TestAppContext, event: StoreEvent| {
        app.act(cx, |_, cx| crate::app::store(cx).update(cx, |_, cx| cx.emit(event)));
        app.toasts(cx) - toasts
    };
    assert_eq!(tell(cx, used(None, Some("V1.4.1"))), 0, "Home shows what is offered");
    app.dialog(cx, Dialog::Settings(SettingsSection::Friends));
    assert_eq!(tell(cx, used(None, None)), 0, "the list shows it");
    app.press(cx, "escape");

    app.go(cx, folder(app.meridian()));
    assert_eq!(tell(cx, used(None, Some("V1.4.1"))), 1);
    let line = |cx: &mut TestAppContext| cx.read(|cx| app.shell.read(cx).last_result().map(str::to_string));
    assert_eq!(line(cx).as_deref(), Some("Robin is your friend now"));
    assert_eq!(tell(cx, used(Some("Friday Crew"), None)), 2);
    assert_eq!(line(cx).as_deref(), Some("Robin is in Friday Crew now"));
}
