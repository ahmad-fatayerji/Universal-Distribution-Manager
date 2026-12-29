//! The offer page as a person uses it, and what it says.

use gpui_kit::TestAppContext;
use udm_api::{Audience, Backend as _, BuildId, CollectionId, JobKind, Offer, OfferState, Relationship, Settings};
use udm_core::version::RelationBasis;

use super::model::{Facts, Row, Size, says};
use crate::cli::DemoState;
use crate::nav::{ItemTab, OfferTo, Place};
use crate::store::People;
use crate::testing::App;
use crate::ui::seam::SeamState;

fn page(app: &App, version: &str) -> Place {
    let (item, build) = app.version(version);
    Place::Offer { item, build: Some(build), to: None }
}

fn offers_of(app: &App, build: BuildId) -> Vec<Offer> {
    let offers = app.backend.offers().expect("offers");
    offers.into_iter().filter(|offer| offer.version.build == build).collect()
}

fn folder(app: &App, name: &str) -> (CollectionId, BuildId) {
    let library = app.backend.library().expect("library");
    let item = library.iter().find(|item| item.name == name).expect("a sample folder").id;
    let versions = app.backend.versions(item).expect("versions");
    (item, versions.iter().find(|version| version.is_current).expect("one is installed").build)
}

#[gpui_kit::test]
async fn whoever_has_an_older_version_is_chosen_and_nothing_goes_out_before_the_button(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (item, build) = app.version("V1.4.0");
    app.go(cx, page(&app, "V1.4.0"));
    assert!(app.has_focus(cx, "Sam, Offline, has V1.3.9"));
    assert!(app.shows(cx, "Robin, Online, has V1.4.0, Has it"));
    assert!(app.shows(cx, "Alex, Online, has the newer V1.4.1"));
    assert!(offers_of(&app, build).is_empty());

    // Enter on the chosen one is the main button.
    app.press(cx, "enter");
    let sent = offers_of(&app, build);
    assert_eq!(sent.len(), 1);
    assert!(matches!(&sent[0].audience[..], [Audience::Friend { name, .. }] if name == "Sam"));
    assert!(app.shows(cx, "Waits for Sam"));
    assert!(app.shows(cx, "Sam is offline. It goes out once both PCs have UDM open."));

    app.click(cx, "Take it back");
    assert!(offers_of(&app, build).is_empty());
    assert!(app.shows(cx, "Offer to Sam"), "it can be offered again");

    app.click(cx, "Offer to Sam");
    app.click(cx, "Done");
    assert_eq!(app.place(cx), Place::Folder { id: item, tab: ItemTab::Versions });
}

#[gpui_kit::test]
async fn done_does_not_leave_the_page_in_the_way_back(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (item, _) = app.version("V1.4.0");
    app.go(cx, Place::Folder { id: item, tab: ItemTab::Versions });
    app.click(cx, "Offer V1.4.0 to a friend");
    app.click(cx, "Offer to Sam");
    app.click(cx, "Done");
    assert_eq!(app.place(cx), Place::Folder { id: item, tab: ItemTab::Versions });
    app.press(cx, "alt-left");
    assert_eq!(app.place(cx), Place::Home);
}

#[gpui_kit::test]
async fn the_arrows_choose_and_pass_over_who_has_something_newer(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, page(&app, "V1.4.0"));
    app.press(cx, "home");
    assert!(app.has_focus(cx, "Robin, Online, has V1.4.0"));
    assert!(app.shows(cx, "Robin has V1.4.0"), "{:?}", app.labels(cx));
    assert!(!app.shows(cx, "Take it back") && app.shows(cx, "Done"), "there is nothing to offer");
    // Alex has a newer one.
    app.press(cx, "down");
    assert!(app.has_focus(cx, "Sam, Offline, has V1.3.9"));
    app.press(cx, "down");
    assert!(app.has_focus(cx, "Friday Crew, 3 people"), "the members open on Enter, not in passing");
}

#[gpui_kit::test]
async fn a_group_shows_its_members_and_escape_leads_back_step_by_step(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (item, build) = app.version("V1.4.1");
    let crew = app.backend.groups().expect("groups")[0].id;
    app.go(cx, Place::Folder { id: item, tab: ItemTab::Versions });
    app.go(cx, Place::Offer { item, build: Some(build), to: Some(OfferTo::Group(crew)) });
    assert!(app.shows(cx, "All friends"));
    assert!(app.shows(cx, "Alex, Has it") && app.shows(cx, "Sam, Offline, it waits"));
    assert!(app.shows(cx, "1 of 3 have it"));
    assert!(app.shows(cx, "Robin is getting it, Sam is offline."));

    app.press(cx, "escape");
    assert!(app.has_focus(cx, "Friday Crew, 3 people"), "{:?}", app.labels(cx));
    app.press(cx, "enter");
    assert!(app.shows(cx, "All friends"), "Enter opens them again");
    app.click(cx, "All friends");
    app.press(cx, "escape");
    assert_eq!(app.place(cx), Place::Folder { id: item, tab: ItemTab::Versions });
}

#[gpui_kit::test]
async fn an_open_offer_of_another_version_is_shown_and_can_be_replaced(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (item, old) = app.version("V1.4.0");
    let (_, new) = app.version("V1.4.1");
    let crew = app.backend.groups().expect("groups")[0].id;
    app.go(cx, Place::Offer { item, build: Some(old), to: Some(OfferTo::Group(crew)) });
    assert!(app.shows(cx, "1 of 3 have it"), "that is about V1.4.1");
    app.click(cx, "Offer V1.4.0 instead");
    assert!(offers_of(&app, new).is_empty() && offers_of(&app, old).len() == 1);
    assert!(app.shows(cx, "All friends"), "its members, with what they say");
    assert!(app.shows(cx, "Done") && app.shows(cx, "Take it back"));
}

#[gpui_kit::test]
async fn a_line_goes_out_with_the_offer(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (_, build) = app.version("V1.4.0");
    app.go(cx, page(&app, "V1.4.0"));
    app.click(cx, "Add a line…");
    app.press(cx, "escape");
    assert!(app.shows(cx, "Add a line…"), "Escape closes the field, not the page");
    app.click(cx, "Add a line…");
    app.input(cx, &"x".repeat(200));
    app.press(cx, "enter");
    let sent = offers_of(&app, build);
    assert_eq!(sent[0].text.as_deref().map(str::len), Some(super::LONGEST_LINE));
}

#[gpui_kit::test]
async fn a_version_without_a_name_can_get_one_here(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let library = app.backend.library().expect("library");
    let unnamed = |item: CollectionId| {
        let versions = app.backend.versions(item).expect("versions");
        versions.into_iter().find(|version| version.is_current && version.title.is_none())
    };
    let (item, build) =
        library.iter().find_map(|item| Some((item.id, unnamed(item.id)?.build))).expect("a folder without a name");
    app.go(cx, Place::Offer { item, build: None, to: None });
    app.click(cx, "Name");
    app.input(cx, "Harbour fix");
    app.press(cx, "enter");
    if app.has_dialog(cx) {
        app.click(cx, "Offer anyway");
    }
    assert_eq!(offers_of(&app, build)[0].version.title.as_deref(), Some("Harbour fix"));
}

/// What an offer has said about the installed version and that one.
fn order(app: &App, title: &str) -> Relationship {
    let versions = app.backend.versions(app.meridian()).expect("versions");
    versions.iter().find(|version| version.title() == title).expect("known").relationship
}

#[gpui_kit::test]
async fn an_order_that_is_known_is_ticked_and_one_that_is_not_waits_to_be_said(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    for offer in app.backend.offers().expect("offers") {
        app.backend.withdraw_offer(offer.id).expect("taken back");
    }
    let friends = app.backend.friends().expect("friends");
    let sam = friends.iter().find(|friend| friend.name == "Sam").expect("a sample friend").id;
    app.go(cx, Place::Offer { item: app.meridian(), build: None, to: Some(OfferTo::Friend(sam)) });
    // Its release says it.
    assert!(app.is_checked(cx, "Newer than V1.4.0"));

    let unknown = |app: &App, cx: &mut TestAppContext| {
        app.backend.edit_versions(app.meridian(), |versions| {
            versions.iter_mut().for_each(|version| {
                if !version.is_current {
                    (version.relationship, version.order_from) = (Relationship::Unknown, None);
                }
            });
        });
        cx.run_until_parked();
    };
    unknown(&app, cx);
    assert!(!app.is_checked(cx, "Newer than V1.4.0"));
    app.click(cx, "Offer to Sam");
    assert_eq!(order(&app, "V1.4.0"), Relationship::Unknown, "nobody has said it");
    assert!(!app.shows(cx, "Newer than V1.4.0"), "what went out is not asked about");

    app.click(cx, "Take it back");
    app.click(cx, "Newer than V1.4.0");
    app.click(cx, "Offer to Sam");
    assert_eq!(order(&app, "V1.4.0"), Relationship::Older(RelationBasis::Person));

    // It is known from now on, and can be taken back like it was said.
    app.click(cx, "Take it back");
    assert!(app.is_checked(cx, "Newer than V1.4.0"));
    app.click(cx, "Newer than V1.4.0");
    app.click(cx, "Offer to Sam");
    assert_eq!(order(&app, "V1.4.0"), Relationship::Unknown);
}

#[gpui_kit::test]
async fn another_version_is_compared_with_what_was_before_it(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, page(&app, "V1.4.1"));
    app.click(cx, "Someone new…");
    assert!(app.shows(cx, "Newer than V1.4.0"));
    app.click(cx, "Version: V1.4.1");
    app.click_containing(cx, "V1.4.0, ");
    assert!(app.shows(cx, "Version: V1.4.0") && !app.shows(cx, "Newer than V1.4.0"), "{:?}", app.labels(cx));
    assert!(!app.shows(cx, "Newer than V1.4.1"), "it is known to be older");
}

#[gpui_kit::test]
async fn a_file_is_made_here_for_somebody_who_is_offline(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, page(&app, "V1.4.0"));
    app.click(cx, "Create a file instead");
    assert!(app.shows(cx, "Creating a file for Sam"));
    // Nobody else is chosen while it is about Sam.
    app.press(cx, "home");
    assert!(app.shows(cx, "Creating a file for Sam"));
    app.advance(cx, 600.0);
    let labels = app.labels(cx);
    assert!(labels.iter().any(|label| label == "Patch file for Sam"), "{labels:?}");
    assert!(labels.iter().any(|label| label.starts_with("V1.3.9 to V1.4.0, ")));
    assert!(labels.iter().any(|label| label == "Show in folder"));
    assert!(!labels.iter().any(|label| label.starts_with("Patch created")), "no toast repeats it: {labels:?}");
    let made = app.backend.jobs().expect("jobs").into_iter().find(|job| job.kind == JobKind::CreatePatch);
    assert!(made.is_some());
}

#[gpui_kit::test]
async fn a_cancelled_file_leads_back_to_the_offer(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, page(&app, "V1.4.0"));
    app.click(cx, "Create a file instead");
    app.advance(cx, 0.5);
    app.click(cx, "Cancel this task");
    app.advance(cx, 0.5);
    assert!(app.shows(cx, "Offer to Sam"), "{:?}", app.labels(cx));
}

#[gpui_kit::test]
async fn private_files_are_asked_about_before_anybody_can_get_a_folder(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (item, build) = folder(&app, "Skyline Racers");
    app.go(cx, Place::Offer { item, build: None, to: None });
    app.press(cx, "enter");
    assert!(app.shows(cx, "2 files look private"));
    // Enter alone shows them, and back, and offers nothing.
    app.press(cx, "enter");
    assert!(app.shows(cx, "Files that look private") && app.shows(cx, "Leave files out…"));
    app.press(cx, "enter");
    assert!(app.shows(cx, "Review files") && offers_of(&app, build).is_empty());
    app.click(cx, "Cancel");
    assert!(offers_of(&app, build).is_empty() && !app.has_dialog(cx));
    app.press(cx, "enter");
    app.click(cx, "Offer anyway");
    assert_eq!(offers_of(&app, build).len(), 1);
    assert!(!app.has_dialog(cx));
}

#[gpui_kit::test]
async fn a_look_at_the_files_leads_back_to_the_offer_as_it_was(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (item, build) = folder(&app, "Skyline Racers");
    app.go(cx, Place::Offer { item, build: None, to: None });
    app.click(cx, "Add a line…");
    app.input(cx, "Sunday?");
    app.press(cx, "enter");
    app.click(cx, "Review files");
    app.click(cx, "Leave files out…");
    assert_eq!(app.place(cx), Place::Folder { id: item, tab: ItemTab::Files });
    app.click(cx, "Back");
    app.press(cx, "enter");
    app.click(cx, "Offer anyway");
    let offers = offers_of(&app, build);
    assert_eq!(offers.iter().map(|offer| offer.text.as_deref()).collect::<Vec<_>>(), [Some("Sunday?")]);
}

#[gpui_kit::test]
async fn sharing_ends_from_the_menu_of_a_person(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let shared = |app: &App| app.backend.item(app.meridian()).expect("item").shared_with.len();
    let before = shared(&app);
    app.go(cx, page(&app, "V1.4.0"));
    app.click(cx, "More about Robin");
    app.click(cx, "Stop sharing this folder…");
    assert_eq!(shared(&app), before, "asks first");
    app.click(cx, "Stop sharing");
    assert_eq!(shared(&app), before - 1);
}

#[gpui_kit::test]
async fn somebody_new_is_invited_and_the_page_goes_on_with_them(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (_, build) = app.version("V1.4.0");
    app.go(cx, page(&app, "V1.4.0"));
    app.click(cx, "Someone new…");
    assert!(!app.shows(cx, "They see you as"), "that was asked when sharing was turned on");
    app.click(cx, "Copy invitation");
    let copied = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
    assert!(copied.contains("udm1"), "{copied}");
    assert!(app.shows(cx, "Invitation copied") && app.shows(cx, "Copy again"));
    assert_eq!(offers_of(&app, build).len(), 1, "the version goes with it");

    app.advance(cx, 600.0);
    assert!(app.shows(cx, "Offered to Kim"), "{:?}", app.labels(cx));
    assert!(app.shows(cx, "Kim has used your invitation, and decides when to get it."));
    assert!(app.shows(cx, "Kim, Online, not shared yet") || app.shows(cx, "Kim, Online"));
}

#[gpui_kit::test]
async fn an_open_invitation_can_take_a_version_along_or_be_withdrawn(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (_, build) = app.version("V1.4.0");
    app.go(cx, page(&app, "V1.4.0"));
    app.press(cx, "end");
    assert!(app.shows(cx, "An invitation is open"));
    app.click(cx, "Offer it with the invitation");
    assert!(app.shows(cx, "The invitation was not used yet"));
    assert_eq!(offers_of(&app, build).len(), 1);
    app.click(cx, "More about the invitation");
    app.click(cx, "Withdraw invitation");
    assert!(offers_of(&app, build).is_empty(), "what waited for it ends with it");
    assert!(!app.labels(cx).iter().any(|label| label.starts_with("Someone new, Invited")));
}

#[gpui_kit::test]
async fn with_sharing_off_friends_are_not_listed_until_it_is_on_again(cx: &mut TestAppContext) {
    let app = App::start(cx, DemoState::Private, crate::shell::Start::default(), 1120.0, 900.0).await;
    let (item, _) = app.version("V1.4.0");
    app.go(cx, Place::Offer { item, build: None, to: None });
    assert!(app.shows(cx, "Sharing is off"));
    assert!(!app.labels(cx).iter().any(|label| label.starts_with("Robin")));
    app.press(cx, "enter");
    assert!(app.backend.settings().expect("settings").sharing_enabled);
    assert!(app.labels(cx).iter().any(|label| label.starts_with("Robin, Online")), "{:?}", app.labels(cx));
}

#[gpui_kit::test]
async fn the_first_friend_ever_turns_sharing_on(cx: &mut TestAppContext) {
    let app = App::start(cx, DemoState::Alone, crate::shell::Start::default(), 1120.0, 900.0).await;
    let settings = app.backend.settings().expect("settings");
    app.backend.save_settings(Settings { sharing_enabled: false, ..settings }).expect("saved");
    cx.run_until_parked();
    let (item, build) = app.version("V1.4.1");
    app.go(cx, Place::Offer { item, build: None, to: None });
    assert!(app.shows(cx, "They see you as"));
    assert!(app.shows(cx, "Create a file instead"));
    app.press(cx, "enter");
    app.click(cx, "Offer anyway");
    assert!(app.shows(cx, "Invitation copied"), "{:?}", app.labels(cx));
    assert!(app.backend.settings().expect("settings").sharing_enabled);
    assert_eq!(offers_of(&app, build).len(), 1);
}

/// What the page knows of the first folder in the sample world.
fn with_sample<R>(change: impl FnOnce(&mut People), read: impl FnOnce(&Facts) -> R) -> R {
    let backend = crate::demo::DemoBackend::manual(DemoState::Full);
    let item = backend.library().expect("library")[0].id;
    let versions = backend.versions(item).expect("versions");
    let build = versions.iter().find(|version| version.is_current).expect("installed").build;
    let mut people = People {
        friends: backend.friends().expect("friends"),
        groups: backend.groups().expect("groups"),
        offers: backend.offers().expect("offers"),
        ..People::default()
    };
    change(&mut people);
    let have = backend.friend_versions(item).expect("friend versions");
    let shared_with = backend.preview_share(item, None).expect("preview").shared_with;
    read(&Facts { item, build, versions: &versions, have: &have, shared_with: &shared_with, people: &people })
}

fn is_robin(row: &Row) -> bool {
    row.name() == "Robin"
}

#[test]
fn every_state_of_an_offer_is_said_once_and_in_words_that_stay_true() {
    let cases = [
        (OfferState::NotReached, "Waits for Robin", SeamState::Rest),
        (OfferState::Offered, "Offered to Robin", SeamState::Waiting),
        (OfferState::Getting { done_bytes: 1, total_bytes: 4 }, "Robin is getting it", SeamState::Sewing(0.25)),
        (OfferState::HasIt, "Robin has V1.4.1", SeamState::Done),
        (OfferState::NotNow, "Robin said not now", SeamState::Rest),
        (OfferState::AppTooOld, "Offered to Robin", SeamState::Rest),
    ];
    for (state, headline, seam) in cases {
        let to_robin = |people: &mut People| {
            let robin = people.friends.iter().find(|friend| friend.name == "Robin").expect("Robin").clone();
            let offer = &mut people.offers[0];
            offer.audience = vec![Audience::Friend { id: robin.id, name: robin.name }];
            offer.people.retain(|person| person.who.id == robin.id);
            offer.people[0].state = state;
        };
        with_sample(to_robin, |facts| {
            let row = facts.rows().into_iter().find(is_robin).expect("Robin is listed");
            let says = says(facts, row, Some("V1.4.1"), Size::Unknown);
            assert_eq!((says.headline.concat().as_str(), says.seam), (headline, seam));
            assert_eq!(says.take_back.is_some(), state != OfferState::HasIt, "{state:?}");
            assert!(!says.offer);
        });
    }
}

#[test]
fn an_offer_whose_version_is_gone_says_so() {
    with_sample(
        |people| people.offers[0].available = false,
        |facts| {
            let row = facts.rows().into_iter().find(|row| row.name() == "Friday Crew").expect("the group");
            let says = says(facts, row, Some("V1.4.1"), Size::Unknown);
            assert_eq!(says.headline[1], "V1.4.1 is no longer on this PC");
            assert_eq!(says.line.as_deref(), Some("Nobody can get it now."));
            assert!(says.take_back.is_some());
        },
    );
}

#[test]
fn a_size_that_is_not_known_exactly_is_not_said_as_if_it_were() {
    with_sample(
        |people| people.offers.clear(),
        |facts| {
            let row = facts.rows().into_iter().find(is_robin).expect("Robin is listed");
            let head = |size| says(facts, row, Some("V1.4.1"), size).headline.concat();
            assert_eq!(head(Size::About(1_400 << 20)), "About 1.4 GB for Robin");
            assert_eq!(head(Size::AtMost(48 << 30)), "At most 48 GB for Robin");
            assert_eq!(head(Size::Unknown), "V1.4.1 for Robin");
            assert_eq!(says(facts, row, None, Size::Unknown).headline.concat(), "This version for Robin");
        },
    );
}

#[gpui_kit::test]
async fn tab_stops_at_the_menu_of_the_chosen_one_only(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, page(&app, "V1.4.0"));
    assert!(app.has_focus(cx, "Sam, Offline, has V1.3.9"));
    app.press(cx, "tab");
    assert!(app.has_focus(cx, "More about Sam"));
    app.press(cx, "tab");
    assert!(app.has_focus(cx, "Someone new…"));
}
