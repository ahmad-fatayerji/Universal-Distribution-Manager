//! Getting something from Home, and what its rows say about friends.

use gpui_kit::TestAppContext;
use udm_api::{Backend as _, JobKind, OfferState};

use crate::cli::DemoState;
use crate::nav::{Dialog, ItemTab, Place};
use crate::shell::Start;
use crate::testing::App;

async fn calm(cx: &mut TestAppContext) -> App {
    App::start(cx, DemoState::Calm, Start::default(), 1120.0, 900.0).await
}

fn row(app: &App, cx: &mut TestAppContext, folder: &str) -> String {
    let labels = app.labels(cx);
    let row = labels.iter().find(|label| label.starts_with(&format!("{folder}, ")));
    row.unwrap_or_else(|| panic!("no row of {folder}: {labels:?}")).clone()
}

#[gpui_kit::test]
async fn a_game_that_only_saved_its_own_files_is_as_usual(cx: &mut TestAppContext) {
    let app = calm(cx).await;
    assert_eq!(row(&app, cx, "Skyline Racers"), "Skyline Racers, Season 3, 64 GB");
    assert!(row(&app, cx, "Team Templates").contains("files changed"));
}

#[gpui_kit::test]
async fn getting_a_version_from_home_stays_there(cx: &mut TestAppContext) {
    let app = calm(cx).await;
    app.click(cx, "Update to Milestone 12 from Robin");
    app.advance(cx, 3.0);
    assert!(matches!(app.open_dialog(cx), Some(Dialog::Decide(_))), "the old version would be lost");
    app.click(cx, "Update");
    app.advance(cx, 1.0);
    assert_eq!(app.place(cx), Place::Home);
    assert!(row(&app, cx, "Orbital Sandbox").contains("Getting Milestone 12 from Robin"));
    app.click(cx, "Cancel work on Orbital Sandbox");
    app.advance(cx, 1.0);
    assert_eq!(row(&app, cx, "Orbital Sandbox"), "Orbital Sandbox, Milestone 11, 28 GB");
}

#[gpui_kit::test]
async fn a_comparison_can_be_stopped_and_goes_on_where_the_folder_is_opened(cx: &mut TestAppContext) {
    let app = calm(cx).await;
    app.click(cx, "Update to Milestone 12 from Robin");
    assert!(row(&app, cx, "Orbital Sandbox").contains("Comparing"));
    app.click(cx, "Cancel work on Orbital Sandbox");
    app.advance(cx, 5.0);
    assert!(!app.has_dialog(cx), "nothing is asked any more");
    assert!(row(&app, cx, "Orbital Sandbox").contains("Milestone 11"));

    app.click(cx, "Update to Milestone 12 from Robin");
    let compared = row(&app, cx, "Orbital Sandbox");
    app.click(cx, &compared);
    assert!(matches!(app.place(cx), Place::Folder { .. }));
    app.advance(cx, 5.0);
    assert!(matches!(app.open_dialog(cx), Some(Dialog::Decide(_))), "asked on its page");
}

#[gpui_kit::test]
async fn a_question_waits_until_home_is_in_front_again(cx: &mut TestAppContext) {
    let app = calm(cx).await;
    app.click(cx, "Update to Milestone 12 from Robin");
    app.go(cx, Place::Activity);
    app.advance(cx, 5.0);
    assert!(!app.has_dialog(cx), "nothing pops up over another page");
    app.go(cx, Place::Home);
    assert!(matches!(app.open_dialog(cx), Some(Dialog::Decide(_))));
}

#[gpui_kit::test]
async fn how_an_offer_ended_is_said_until_its_folder_was_opened(cx: &mut TestAppContext) {
    let app = calm(cx).await;
    let library = app.backend.library().expect("library");
    let nebula = library.iter().find(|item| item.name.starts_with("Nebula")).expect("in the sample");
    assert!(row(&app, cx, &nebula.name).contains("Alex said not now"));
    app.go(cx, Place::Folder { id: nebula.id, tab: ItemTab::Versions });
    app.go(cx, Place::Home);
    assert!(!row(&app, cx, &nebula.name).contains("Alex"), "that is known now");
}

#[gpui_kit::test]
async fn a_folder_that_is_not_here_leads_to_the_page_that_says_where_it_goes(cx: &mut TestAppContext) {
    let app = calm(cx).await;
    assert!(row(&app, cx, "Sam's Photo Archive").contains("Unknown version, not on this PC yet"));
    app.click(cx, "Get 0.9 preview from Alex");
    let shared = app.backend.shared_items().expect("shared")[0].collection;
    assert_eq!(app.place(cx), Place::Folder { id: shared, tab: ItemTab::Versions });
    assert!(app.labels(cx).iter().any(|label| label.starts_with("Goes to ")));
}

#[gpui_kit::test]
async fn an_offer_stands_above_the_ways_to_begin(cx: &mut TestAppContext) {
    let app = calm(cx).await;
    for item in app.backend.library().expect("library") {
        app.backend.remove_item(item.id).expect("removed");
    }
    cx.run_until_parked();
    let labels = app.labels(cx);
    let at = |start: &str| labels.iter().position(|label| label.starts_with(start));
    let offered = at("Voxel Workshop, ").unwrap_or_else(|| panic!("no row of the offer: {labels:?}"));
    assert!(at("Add a folder, ").is_some_and(|begin| offered < begin), "{labels:?}");
    app.click(cx, "Get 0.9 preview from Alex");
    assert!(matches!(app.place(cx), Place::Folder { .. }));
}

#[gpui_kit::test]
async fn without_sharing_home_says_nothing_about_friends(cx: &mut TestAppContext) {
    for state in [DemoState::Private, DemoState::Alone] {
        let app = App::start(cx, state, Start::default(), 1120.0, 2_000.0).await;
        let labels = app.labels(cx).join("\n");
        for word in ["Robin", "Alex", "Sam", "not on this PC", "have it", "offered", "Friends", "Get "] {
            assert!(!labels.contains(word), "{word}: {labels}");
        }
    }
}

#[gpui_kit::test]
async fn a_friend_who_gets_the_installed_version_has_a_seam_in_its_row(cx: &mut TestAppContext) {
    let app = App::start(cx, DemoState::Full, Start::default(), 1120.0, 1_600.0).await;
    let sends = app.backend.jobs().expect("jobs").iter().any(|job| job.kind == JobKind::Upload);
    let offers = app.backend.offers().expect("offers");
    let gets = |state: OfferState| matches!(state, OfferState::Getting { .. });
    assert!(sends && offers.iter().flat_map(|offer| &offer.people).any(|person| gets(person.state)));
    let label = row(&app, cx, "Project Meridian");
    assert!(label.contains("V1.4.1, 1 of 3 have it"), "{label}");
    assert!(!app.shows(cx, "Cancel work on Project Meridian"), "it is not mine to stop from here");
}
