//! Getting a folder that somebody offers, from its page.

use std::path::{Path, PathBuf};

use gpui_kit::TestAppContext;
use udm_api::{Backend as _, IncomingState, LinkTarget};

use super::model::{Kind, Place, parents, picked, short_path};
use crate::cli::DemoState;
use crate::demo::DemoBackend;
use crate::nav::{self, ItemTab};
use crate::testing::App;

fn page(id: udm_api::CollectionId) -> nav::Place {
    nav::Place::Folder { id, tab: ItemTab::default() }
}

#[gpui_kit::test]
async fn a_folder_goes_where_it_is_told_and_its_page_goes_on_with_it(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let shared = app.backend.shared_items().expect("shared")[0].clone();
    let count = app.backend.library().expect("library").len();
    app.go(cx, page(shared.collection));
    app.click(cx, "Goes to D:\\Games\\Voxel Workshop");
    app.click_containing(cx, "Voxel Workshop 2");
    assert!(app.shows(cx, "Goes to D:\\Games\\Voxel Workshop 2"), "{:?}", app.labels(cx));
    assert_eq!(app.backend.library().expect("library").len(), count, "nothing is linked by choosing");

    app.click(cx, "Get 0.9 preview");
    assert_eq!(app.backend.library().expect("library").len(), count + 1);
    let item = app.backend.item(shared.collection).expect("linked").item;
    assert_eq!(item.path, Path::new("D:\\Games\\Voxel Workshop 2"));
    assert_eq!(app.place(cx), page(shared.collection), "the same page goes on");
    app.advance(cx, 2.0);
    assert!(app.shows(cx, "Pause"), "with getting it: {:?}", app.labels(cx));
    app.advance(cx, 2_000.0);
    let version = app.backend.item(shared.collection).expect("item").item.version;
    assert_eq!(version.and_then(|version| version.title).as_deref(), Some("0.9 preview"));
}

#[gpui_kit::test]
async fn nothing_can_be_got_from_somebody_who_is_offline(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let shared = app.backend.shared_items().expect("shared")[1].clone();
    app.go(cx, page(shared.collection));
    let labels = app.labels(cx);
    assert!(labels.iter().any(|label| label == "Goes to D:\\Games\\Sam's Photo Archive"), "{labels:?}");
    assert!(!labels.iter().any(|label| label.starts_with("Get ")), "{labels:?}");
    assert!(app.shows(cx, "Not now"), "which can be said all the same");
}

#[gpui_kit::test]
async fn a_folder_that_looks_like_it_is_suggested_and_another_version_can_be_chosen(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let shared = app.backend.shared_items().expect("shared")[0].clone();
    let like = shared.suggested_match.clone().expect("a suggestion");
    app.go(cx, page(shared.collection));
    let goes_to = format!("Goes to {}", like.display());
    assert!(app.shows(cx, &goes_to));
    assert!(app.labels(cx).iter().any(|label| label == "Get 0.9 preview"), "{:?}", app.labels(cx));
    // The offer names one version; the other one can still be chosen.
    app.click(cx, "Version: 0.9 preview");
    app.click_containing(cx, "0.8, ");
    assert!(app.shows(cx, "Get 0.8"));

    app.click(cx, "Get 0.8");
    let item = app.backend.item(shared.collection).expect("linked").item;
    assert_eq!(item.path, like);
}

#[gpui_kit::test]
async fn not_now_leads_home_and_the_folder_can_still_be_got(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let offers = app.backend.incoming_offers().expect("offers");
    let shared = app.backend.shared_items().expect("shared")[0].clone();
    let offer = offers.iter().find(|offer| offer.item == shared.collection).expect("offered").id;
    app.go(cx, page(shared.collection));
    app.click(cx, "Not now");
    assert_eq!(app.place(cx), nav::Place::Home);
    let state = |app: &App| {
        let offers = app.backend.incoming_offers().expect("offers");
        offers.into_iter().find(|known| known.id == offer).expect("it stays").state
    };
    assert_eq!(state(&app), IncomingState::NotNow);
    app.go(cx, page(shared.collection));
    assert!(!app.shows(cx, "Not now"), "that was said already");
    assert!(app.labels(cx).iter().any(|label| label.starts_with("Get ")));
}

#[gpui_kit::test]
async fn a_folder_linked_elsewhere_has_its_own_page_at_once(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let shared = app.backend.shared_items().expect("shared")[1].clone();
    app.go(cx, page(shared.collection));
    app.backend.link_shared_item(shared.collection, LinkTarget::NewFolder("D:\\Pictures\\new".into())).expect("linked");
    cx.run_until_parked();
    assert!(app.shows(cx, "More actions"), "{:?}", app.labels(cx));
}

#[test]
fn new_folders_are_suggested_where_most_folders_are() {
    let library = DemoBackend::manual(DemoState::Full).library().expect("library");
    let found = parents(&library, None);
    assert_eq!(found.first().map(PathBuf::as_path), Some(Path::new("D:\\Games")));
    assert!(found.len() <= 3);
    let documents = PathBuf::from("C:\\Documents");
    assert_eq!(parents(&[], Some(documents.clone())), [documents]);
}

#[test]
fn a_picked_folder_is_the_place_itself_or_holds_the_new_one() {
    let backend = DemoBackend::manual(DemoState::Full);
    let kinds = |folder: &str| {
        let places = picked(&backend, Path::new(folder), "Sam's Photo Archive").expect("looked at");
        places.into_iter().map(|place| (place.kind, place.path.display().to_string())).collect::<Vec<_>>()
    };
    assert_eq!(kinds("D:\\Pictures\\new"), [(Kind::New, "D:\\Pictures\\new".to_string())]);
    // With files in it the new folder comes into it, unless it is called the same.
    assert_eq!(
        kinds("D:\\Pictures"),
        [(Kind::New, "D:\\Pictures\\Sam's Photo Archive".to_string()), (Kind::Existing, "D:\\Pictures".to_string())]
    );
    assert!(picked(&backend, Path::new("D:\\nowhere"), "Sam's Photo Archive").is_err());
}

#[test]
fn what_does_not_fit_says_how_much_is_missing() {
    let place = Place { path: "E:\\Games\\New".into(), kind: Kind::New, free: Some(12 << 30) };
    assert_eq!(place.shortage(31 << 30).as_deref(), Some("It needs 31 GB, 12 GB are free."));
    assert_eq!(place.shortage(12 << 30), None);
    let there = Place { kind: Kind::Existing, ..place };
    assert_eq!(there.shortage(31 << 30), None, "what it lacks is not known yet");
}

#[test]
fn a_long_path_keeps_its_drive_and_its_last_name() {
    let path = Path::new("E:\\Games\\Racing\\Skyline Racers");
    assert_eq!(short_path(path, 40), "E:\\Games\\Racing\\Skyline Racers");
    assert_eq!(short_path(path, 20), "E:\\…\\Skyline Racers");
}
