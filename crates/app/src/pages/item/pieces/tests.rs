//! What the folder says while a version is got, afterwards, and when it does not
//! work out.

use gpui_kit::TestAppContext;
use udm_api::{Backend as _, CollectionId, Relationship};

use crate::cli::DemoState;
use crate::nav::{Dialog, ItemTab, Place};
use crate::shell::Start;
use crate::testing::App;

async fn meridian(cx: &mut TestAppContext, mode: DemoState) -> (App, CollectionId) {
    let app = App::start(cx, mode, Start::default(), 1120.0, 900.0).await;
    let id = app.meridian();
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    (app, id)
}

/// From *Update to V1.4.2* to the work.
fn get(app: &App, cx: &mut TestAppContext) {
    app.click(cx, "Update to V1.4.2");
    assert!(app.shows(cx, "Comparing"));
    app.advance(cx, 3.0);
    assert!(matches!(app.open_dialog(cx), Some(Dialog::Decide(_))), "an add-on would be switched off");
    app.click(cx, "Update");
    assert!(!app.has_dialog(cx));
}

/// Something the page says that begins and ends so.
fn says(app: &App, cx: &mut TestAppContext, begin: &str, end: &str) -> bool {
    app.labels(cx).iter().any(|label| label.starts_with(begin) && label.ends_with(end))
}

#[gpui_kit::test]
async fn the_folder_itself_shows_the_work_and_what_came_of_it(cx: &mut TestAppContext) {
    let (app, id) = meridian(cx, DemoState::Calm).await;
    assert!(app.shows(cx, "Robin offers") && app.shows(cx, "Go back: V1.4.0"));
    get(&app, cx);
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "Getting it from Robin"));
    assert!(says(&app, cx, "", "of 1.9 GB,") && app.shows(cx, "48 GB on this PC"));
    assert!(!app.shows(cx, "Go back: V1.4.0"), "nothing else can change the folder meanwhile");
    app.click(cx, "Pause");
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "Paused") && !app.shows(cx, "Pause"));
    app.click(cx, "Resume");
    app.advance(cx, 60.0);
    assert!(app.shows(cx, "Before") && app.shows(cx, "Go back to V1.4.1"));
    assert_eq!(app.toasts(cx), 0, "the page says it");

    // Another version, then the way back, which is no way to something older.
    app.click(cx, "Go back to V1.4.1");
    app.advance(cx, 3.0);
    if app.has_dialog(cx) {
        app.click(cx, "Go back");
    }
    assert!(app.shows(cx, "Going back"));
    app.advance(cx, 60.0);
    assert!(app.shows(cx, "Before") && app.shows(cx, "Update to V1.4.2"));
    // It is only said until the page is left.
    app.go(cx, Place::Home);
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    assert!(!app.shows(cx, "Before"));
}

#[gpui_kit::test]
async fn a_cancelled_change_leaves_the_folder_as_it_was(cx: &mut TestAppContext) {
    let (app, _) = meridian(cx, DemoState::Calm).await;
    app.click(cx, "Update to V1.4.2");
    app.click(cx, "Cancel");
    app.advance(cx, 5.0);
    assert!(!app.has_dialog(cx) && app.shows(cx, "Update to V1.4.2"));
    get(&app, cx);
    app.advance(cx, 1.0);
    app.click(cx, "Cancel this task");
    app.advance(cx, 3.0);
    assert!(app.shows(cx, "Update to V1.4.2") && app.shows(cx, "Installed") && !app.shows(cx, "Before"));
    assert_eq!(app.toasts(cx), 0);
}

#[gpui_kit::test]
async fn what_failed_is_said_there_and_can_be_tried_again(cx: &mut TestAppContext) {
    let (app, _) = meridian(cx, DemoState::Calm).await;
    get(&app, cx);
    app.backend.break_latest();
    app.advance(cx, 60.0);
    assert!(app.shows(cx, "Try again") && app.shows(cx, "Details") && app.shows(cx, "Installed"));
    assert_eq!(app.toasts(cx), 0, "the page says it");
    app.click(cx, "Details");
    assert!(app.has_dialog(cx), "all of it");
    app.press(cx, "escape");
    app.click(cx, "Try again");
    assert!(app.shows(cx, "Comparing"));
    app.advance(cx, 3.0);
    app.click(cx, "Update");
    app.advance(cx, 60.0);
    assert!(app.shows(cx, "Go back to V1.4.1"));
}

#[gpui_kit::test]
async fn an_offer_that_is_taken_back_meanwhile_is_no_failure(cx: &mut TestAppContext) {
    let (app, id) = meridian(cx, DemoState::Calm).await;
    get(&app, cx);
    app.advance(cx, 0.5);
    app.backend.take_back(id);
    app.backend.break_latest();
    app.advance(cx, 60.0);
    assert!(app.shows(cx, "V1.4.2 is no longer offered"), "{:?}", app.labels(cx));
    assert!(says(&app, cx, "Robin took it back", "Your files were not changed."));
    assert!(!app.shows(cx, "Try again"));
}

#[gpui_kit::test]
async fn not_now_is_told_and_the_version_can_still_be_got(cx: &mut TestAppContext) {
    let (app, id) = meridian(cx, DemoState::Calm).await;
    app.click(cx, "Not now");
    cx.run_until_parked();
    assert!(says(&app, cx, "Robin is told: not now", ""));
    assert!(app.shows(cx, "Available from Robin") && !app.shows(cx, "Not now"));
    let offers = app.backend.incoming_offers().expect("offers");
    let offer = offers.iter().find(|offer| offer.item == id).expect("it stays");
    assert_eq!(offer.state, udm_api::IncomingState::NotNow);
    get(&app, cx);
}

#[gpui_kit::test]
async fn nobody_can_be_asked_who_is_not_there(cx: &mut TestAppContext) {
    let (app, _) = meridian(cx, DemoState::Private).await;
    assert!(!app.shows(cx, "Update to V1.4.2"), "sharing is off");
    let labels = app.labels(cx).join("\n");
    for word in ["Robin", "Offer ", "offers", "Get it: "] {
        assert!(!labels.contains(word), "{word}: {labels}");
    }
}

#[gpui_kit::test]
async fn an_order_that_is_not_known_is_never_implied(cx: &mut TestAppContext) {
    let said = [
        (Relationship::Unknown, "Which one is newer is not known."),
        (Relationship::Divergent, "Neither one is newer."),
        (Relationship::Alternative, "Neither one is newer."),
    ];
    let (app, id) = meridian(cx, DemoState::Calm).await;
    let (_, offered) = app.version("V1.4.2");
    for (relationship, words) in said {
        app.backend.edit_versions(id, |versions| {
            let mut versions = versions.iter_mut().filter(|version| version.build == offered);
            versions.next().expect("offered").relationship = relationship;
        });
        cx.run_until_parked();
        let labels = app.labels(cx);
        assert!(app.shows(cx, words), "{relationship:?}: {labels:?}");
        assert!(!labels.iter().any(|label| label.starts_with("Update")), "{relationship:?}: {labels:?}");
    }
}
