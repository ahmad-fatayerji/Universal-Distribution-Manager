//! The item page and its dialogs, driven like a person would.

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{MouseButton, TestAppContext, Window, px};
use udm_api::{
    Availability, Backend, BuildId, CollectionId, CopyState, PatchBase, PatchTarget, ProfileInfo, Relationship,
    RetentionPolicy,
};
use udm_core::version::RelationBasis;

use crate::cli::DemoState;
use crate::nav::{Dialog, ItemTab, PatchSides, Place};
use crate::shell::Start;
use crate::testing::App;

/// Opened on a tab of the sample item `at` in the order of `--item`, in a window
/// tall enough for most of it.
async fn open(cx: &mut TestAppContext, at: usize, tab: ItemTab) -> (App, CollectionId) {
    open_sized(cx, at, tab, 2400.0).await
}

async fn open_sized(cx: &mut TestAppContext, at: usize, tab: ItemTab, height: f32) -> (App, CollectionId) {
    let app = App::open(cx, height).await;
    let id = app.backend.library().expect("sample library")[at].id;
    app.go(cx, Place::Folder { id, tab });
    (app, id)
}

impl App {
    /// Where something is, to compare places on the page.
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
    let (app, id) = open(cx, 0, ItemTab::Versions).await;
    let name = |app: &App| app.backend.item(id).expect("item").item.name;
    let rename = |cx: &mut TestAppContext| {
        app.click(cx, "More actions");
        app.click(cx, "Rename…");
    };
    rename(cx);
    app.input(cx, "HD");
    app.press(cx, "escape");
    assert_eq!(name(&app), "Project Meridian");

    // The old name is selected, so typing replaces it.
    rename(cx);
    app.input(cx, "Meridian Gold");
    app.press(cx, "enter");
    assert_eq!(name(&app), "Meridian Gold");
}

#[gpui_kit::test]
async fn the_notice_offers_what_others_have_and_sharing_stays_beside_it(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 4, ItemTab::Versions).await;
    assert!(!app.is_disabled(cx, "Offer Unknown version to a friend"));
    // Who has it is offline, so there is nothing to press yet.
    assert!(!app.shows(cx, "Get Sam's colour-graded copy"));
    app.backend.edit_versions(id, |versions| {
        versions.iter_mut().flat_map(|version| &mut version.peers).for_each(|peer| {
            peer.presence = udm_api::Presence::Direct;
        });
    });
    cx.run_until_parked();
    app.click(cx, "Get Sam's colour-graded copy");
    app.backend.advance(1.0);
    cx.run_until_parked();
    assert!(app.has_dialog(cx));
}

#[gpui_kit::test]
async fn only_the_most_urgent_notice_is_shown(cx: &mut TestAppContext) {
    // An add-on was switched off and others have something: each is said once, in
    // its own piece.
    let (app, id) = open(cx, 0, ItemTab::Versions).await;
    let offered = |app: &App, cx: &mut TestAppContext| {
        app.act(cx, |window, _| window.find_all_by_label("Update to V1.4.2").len())
    };
    assert_eq!(offered(&app, cx), 1);
    assert!(!app.shows(cx, "Update: V1.4.2"), "not again among the other versions");
    assert!(app.shows(cx, "Review add-ons"));
    // The other parts of the folder are not about versions.
    app.go(cx, Place::Folder { id, tab: ItemTab::Files });
    assert_eq!(offered(&app, cx), 0);
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    app.backend.edit_versions(id, |versions| versions.retain(|version| version.peers.is_empty()));
    cx.run_until_parked();
    app.click(cx, "Review add-ons");
    assert!(matches!(app.place(cx), Place::Folder { id: at, tab: ItemTab::Profiles } if at == id));
}

#[gpui_kit::test]
async fn an_offered_version_is_announced_with_a_way_to_it(cx: &mut TestAppContext) {
    let app = App::open(cx, 760.0).await;
    // Before anything else is announced, which would lie on top of it.
    let announced = (0..60).any(|_| {
        app.advance(cx, 1.0);
        app.shows(cx, "Open")
    });
    assert!(announced);
    // It slides in.
    cx.executor().advance_clock(std::time::Duration::from_millis(500));
    app.click(cx, "Open");
    assert!(matches!(app.place(cx), Place::Folder { tab: ItemTab::Versions, .. }));
}

#[gpui_kit::test]
async fn changed_files_can_be_recorded_or_put_back(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 1, ItemTab::Versions).await;
    let before = app.backend.versions(id).expect("versions").len();
    // The launcher does not say that it has updated the folder.
    app.backend.launcher_says_nothing(id);
    cx.run_until_parked();
    // A launcher's folder offers *Restore* only once the version is kept here.
    assert!(!app.shows(cx, "Restore files"));
    store_installed(&app, id, cx);
    app.click(cx, "Restore files");
    assert!(app.has_dialog(cx), "shows first what is put back");
    app.press(cx, "escape");
    app.click(cx, "Keep as a new version");
    app.click(cx, "Keep as a version");
    app.backend.advance(120.0);
    cx.run_until_parked();
    assert_eq!(app.backend.versions(id).expect("versions").len(), before + 1);
    assert!(!app.shows(cx, "Restore files"));
}

#[gpui_kit::test]
async fn a_folder_that_its_launcher_updated_says_so_and_keeps_the_state_in_one_click(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 1, ItemTab::Versions).await;
    let before = app.backend.versions(id).expect("versions").len();
    assert!(app.shows(cx, "Installed by Steam") && app.shows(cx, "Before"));
    assert!(app.shows(cx, "Steam replaced its files. You can\u{2019}t go back to it."));
    assert!(!app.shows(cx, "Go back to Build 2231"));
    assert!(app.shows(cx, "Keep a copy next time…"), "the message offers it");
    assert_eq!(app.toasts(cx), 1);
    // From what was recorded to what is there now, also before that is recorded.
    let from = Some(PatchBase::KnownVersion { item: id, build: installed(&app, id) });
    let to = Some(PatchTarget::Folder(app.backend.item(id).expect("item").item.path));
    for button in ["Create patch from Build 2231", "Create patch"] {
        app.click(cx, button);
        assert_eq!(app.place(cx), Place::NewPatch(PatchSides { from: from.clone(), to: to.clone() }), "{button}");
        assert!(app.labels(cx).iter().any(|label| label.contains("What is installed now")), "{:?}", app.labels(cx));
        // The offer would lie on the button of this page. It is made once.
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        app.act(cx, |_, _| ());
        assert_eq!(app.toasts(cx), 0, "{button}");
        app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    }
    // One click, without a question.
    app.click(cx, "Keep as a new version");
    assert!(!app.has_dialog(cx));
    app.advance(cx, 120.0);
    assert_eq!(app.backend.versions(id).expect("versions").len(), before + 1);
    assert!(app.shows(cx, "Installed by Steam") && app.shows(cx, "Create patch from Build 2231"));
    assert!(!app.shows(cx, "Keep as a new version"));
    assert!(!app.shows(cx, "Remembered the files of Hollow Reach as a version"), "the page shows it");
    let to = Some(PatchTarget::KnownVersion { item: id, build: installed(&app, id) });
    app.click(cx, "Create patch");
    assert_eq!(app.place(cx), Place::NewPatch(PatchSides { from: from.clone(), to: to.clone() }));
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    assert!(!app.shows(cx, "Installed by Steam"), "nobody says so any more");
}

fn installed(app: &App, id: CollectionId) -> BuildId {
    app.backend.item(id).expect("item").item.version.expect("installed").build
}

/// All files of the installed version are kept here.
fn store_installed(app: &App, id: CollectionId, cx: &mut TestAppContext) {
    app.backend.edit_versions(id, |versions| {
        versions.iter_mut().filter(|version| version.is_current).for_each(|version| version.kept_bytes = 1);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn a_version_that_is_got_over_changed_files_is_not_the_launchers(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 1, ItemTab::Versions).await;
    app.backend.edit_versions(id, |versions| {
        let mut other = versions[0].clone();
        (other.build, other.is_current, other.title) = (BuildId([77; 32]), false, Some("Build 2300".into()));
        (other.availability, other.relationship) = (Availability::Offline, Relationship::Unknown);
        other.kept_bytes = 1;
        versions.push(other);
    });
    cx.run_until_parked();
    assert!(app.shows(cx, "Installed by Steam"));
    app.click(cx, "Switch: Build 2300");
    app.advance(cx, 3.0);
    assert!(app.has_dialog(cx), "{:?}", app.labels(cx));
    app.click(cx, "Switch");
    app.advance(cx, 60.0);
    assert_eq!(installed(&app, id), BuildId([77; 32]));
    assert!(!app.shows(cx, "Installed by Steam"), "{:?}", app.labels(cx));
}

#[gpui_kit::test]
async fn with_the_version_stored_one_can_go_back_from_an_update(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 1, ItemTab::Versions).await;
    store_installed(&app, id, cx);
    app.click(cx, "Go back to Build 2231");
    app.advance(cx, 3.0);
    assert!(app.has_dialog(cx), "shows first what is lost");
    assert!(app.shows(cx, "Steam may update it again the next time it runs."), "{:?}", app.labels(cx));
    // The files that go are not the user's own.
    assert!(app.labels(cx).iter().any(|label| label.starts_with("What is installed now is not kept")));
    assert!(!app.labels(cx).iter().any(|label| label.contains("Your changes")), "{:?}", app.labels(cx));
}

/// The Steam game of the sample, as it was recorded once its own files are left
/// out.
async fn racers(cx: &mut TestAppContext) -> (App, CollectionId) {
    let app = App::start(cx, DemoState::Calm, Start::default(), 1120.0, 900.0).await;
    let library = app.backend.library().expect("library");
    let id = library.iter().find(|item| item.name == "Skyline Racers").expect("a sample folder").id;
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    app.click(cx, "Leave them out");
    app.advance(cx, 20.0);
    (app, id)
}

const KEEP_COPY: &str = "Keep a copy before Steam updates…, Off";
const COPY_ON: &str = "Keep a copy before Steam updates…, On";

fn switch_on(app: &App, cx: &mut TestAppContext) {
    app.click(cx, "More actions");
    app.click(cx, KEEP_COPY);
    assert!(app.has_dialog(cx), "it says first what it takes");
    app.click(cx, "Keep a copy");
}

#[gpui_kit::test]
async fn a_copy_is_asked_for_made_and_gone_back_to_after_an_update(cx: &mut TestAppContext) {
    let (app, id) = racers(cx).await;
    let copy = |app: &App| app.backend.item(id).expect("item").copy;
    assert!(app.shows(cx, "64 GB on this PC"));
    switch_on(&app, cx);
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "Copying Season 3") && app.shows(cx, "Cancel this task"));
    assert!(!app.shows(cx, "64 GB on this PC, and a copy"), "only once it is complete");
    app.advance(cx, 20.0);
    assert!(app.shows(cx, "64 GB on this PC, and a copy") && matches!(copy(&app), CopyState::Complete(_)));
    // Then Steam updates the game, as it does in the sample.
    app.advance(cx, 30.0);
    assert!(app.shows(cx, "Installed by Steam") && app.shows(cx, "Go back to Season 3"));
    assert!(!app.shows(cx, "Keep a copy next time…"));
    app.click(cx, "Keep as a new version");
    app.advance(cx, 120.0);
    // Then the new version is copied.
    app.advance(cx, 20.0);
    assert!(matches!(copy(&app), CopyState::Complete(label) if label.title.is_none()));
    app.click(cx, "Go back to Season 3");
    app.advance(cx, 3.0);
    // One question, though nobody knows which of the two is newer.
    assert!(app.has_dialog(cx) && app.shows(cx, "Steam may update it again the next time it runs."));
    app.click(cx, "Cancel");
    assert!(app.shows(cx, "Before"), "nothing was done: {:?}", app.labels(cx));
    app.click(cx, "Go back to Season 3");
    app.advance(cx, 3.0);
    app.click(cx, "Go back");
    app.advance(cx, 60.0);
    assert!(!app.has_dialog(cx));
    let library = app.backend.library().expect("library");
    let installed = library.iter().find(|item| item.id == id).and_then(|item| item.version.as_ref());
    assert_eq!(installed.and_then(|version| version.title.as_deref()), Some("Season 3"));
    // What Steam brought stays, and what is installed now is copied in its turn.
    let versions = app.backend.versions(id).expect("versions");
    assert!(versions.iter().any(|version| version.title.is_none() && version.availability == Availability::Offline));
    // The page says what that is, and does not call it going back once more.
    assert!(app.shows(cx, "Details of What Steam had installed"), "{:?}", app.labels(cx));
    assert!(app.shows(cx, "Before") && app.shows(cx, "First seen December 28, 2026"), "{:?}", app.labels(cx));
    assert!(app.shows(cx, "Switch to Unknown version") && !app.shows(cx, "Go back to Unknown version"));
    app.advance(cx, 20.0);
    app.advance(cx, 20.0);
    assert!(matches!(copy(&app), CopyState::Complete(label) if label.title() == "Season 3"), "{:?}", copy(&app));
}

#[gpui_kit::test]
async fn a_cancelled_first_copy_and_a_copy_switched_off(cx: &mut TestAppContext) {
    let (app, id) = racers(cx).await;
    let copy = |app: &App| app.backend.item(id).expect("item").copy;
    switch_on(&app, cx);
    app.advance(cx, 1.0);
    app.click(cx, "Cancel this task");
    app.advance(cx, 1.0);
    assert_eq!(copy(&app), CopyState::Off, "nothing is behind it, so it is off");
    // Cancelled from Activity it is the same.
    switch_on(&app, cx);
    app.advance(cx, 1.0);
    app.go(cx, Place::Activity);
    app.click(cx, "Cancel: Skyline Racers");
    app.advance(cx, 1.0);
    assert_eq!(copy(&app), CopyState::Off);
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });

    switch_on(&app, cx);
    app.advance(cx, 20.0);
    app.click(cx, "More actions");
    app.click(cx, COPY_ON);
    app.click(cx, "Stop");
    assert_eq!(copy(&app), CopyState::Off);
    // It stays until space is freed up, which names it.
    let preview = app.backend.preview_cleanup(Some(id)).expect("preview");
    assert_eq!(preview.removed_copies, ["Skyline Racers"]);
}

#[gpui_kit::test]
async fn a_copy_that_was_stopped_or_failed_can_be_made_again(cx: &mut TestAppContext) {
    let (app, id) = racers(cx).await;
    let copy = |app: &App| app.backend.item(id).expect("item").copy;
    switch_on(&app, cx);
    app.backend.break_latest();
    app.advance(cx, 20.0);
    assert!(app.shows(cx, "64 GB on this PC. The copy could not be made. Activity says why."), "{:?}", app.labels(cx));
    app.click(cx, "Copy again");
    app.advance(cx, 20.0);
    let CopyState::Complete(_) = copy(&app) else { panic!("{:?}", copy(&app)) };
}

#[gpui_kit::test]
async fn a_later_copy_that_is_cancelled_leaves_the_first_one(cx: &mut TestAppContext) {
    let (app, id) = racers(cx).await;
    switch_on(&app, cx);
    app.advance(cx, 20.0);
    app.advance(cx, 30.0);
    app.click(cx, "Keep as a new version");
    let begun = (0..60).any(|_| {
        app.advance(cx, 1.0);
        matches!(app.backend.item(id).expect("item").copy, CopyState::Making { complete: Some(_), .. })
    });
    assert!(begun);
    app.click(cx, "Cancel this task");
    app.advance(cx, 1.0);
    let CopyState::Behind { complete: Some(first), .. } = app.backend.item(id).expect("item").copy else {
        panic!("it stays on, with the copy of before")
    };
    assert_eq!(first.title(), "Season 3");
    assert!(app.shows(cx, "Go back to Season 3") && app.shows(cx, "64 GB on this PC. Not copied yet."));
    app.click(cx, "Copy now");
    app.advance(cx, 20.0);
    assert!(app.shows(cx, "64 GB on this PC, and a copy"), "{:?}", app.labels(cx));
}

#[gpui_kit::test]
async fn keeping_a_folder_that_is_as_it_was_looks_first_and_says_so(cx: &mut TestAppContext) {
    let (app, id) = racers(cx).await;
    let versions = |app: &App| app.backend.versions(id).expect("versions").len();
    let before = versions(&app);
    app.click(cx, "More actions");
    app.click(cx, "Keep as a new version");
    assert!(!app.has_dialog(cx), "there may be nothing to keep");
    app.advance(cx, 60.0);
    assert!(app.shows(cx, "Nothing has changed in Skyline Racers"), "{:?}", app.labels(cx));
    assert_eq!(versions(&app), before);
}

#[gpui_kit::test]
async fn a_copy_switched_on_after_an_update_says_when_it_is_made(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 1, ItemTab::Versions).await;
    app.click(cx, "Keep a copy next time…");
    let asks = app.labels(cx).into_iter().any(|label| label.contains("once you keep what is installed now"));
    assert!(asks, "{:?}", app.labels(cx));
    app.click(cx, "Keep a copy");
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "Not kept as a version or copied yet"));
    // Without the launcher's word it is one of several things to be said.
    app.backend.launcher_says_nothing(id);
    cx.run_until_parked();
    assert!(app.shows(cx, "The copy waits until you keep or restore the changed files."), "{:?}", app.labels(cx));
}

#[gpui_kit::test]
async fn a_folder_without_another_program_has_no_copy_entry(cx: &mut TestAppContext) {
    let (app, _) = open(cx, 0, ItemTab::Versions).await;
    app.click(cx, "More actions");
    assert!(!app.labels(cx).iter().any(|label| label.starts_with("Keep a copy before")));
}

#[gpui_kit::test]
async fn a_copy_that_is_behind_says_why_once(cx: &mut TestAppContext) {
    // The single file of the sample: its copy waits for a program.
    let (app, _) = open(cx, 3, ItemTab::Versions).await;
    let said = app.labels(cx).into_iter().filter(|label| label.contains("The copy waits")).count();
    assert_eq!(said, 1, "{:?}", app.labels(cx));
}

#[gpui_kit::test]
async fn a_long_name_leaves_the_menu_in_a_narrow_window(cx: &mut TestAppContext) {
    // A folder of the sample with a long path.
    let app = App::start(cx, DemoState::Full, Start::default(), 760.0, 560.0).await;
    let library = app.backend.library().expect("sample library");
    let id = library.iter().find(|item| item.name == "Hollow Reach").expect("a long path").id;
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    let more = app.find(cx, "More actions").expect("the menu").bounds();
    assert!(more.right() <= px(760.0), "{more:?}");
    // Nor does the menu lose its last entry below the edge.
    app.click(cx, "More actions");
    let (first, last) = ("Open in Explorer", "Remove from library…");
    let [first, last] = [first, last].map(|label| app.find(cx, label).expect("in the menu").bounds());
    assert!(first.top() >= px(0.0) && last.bottom() <= px(560.0), "{first:?} {last:?}");
}

/// The two versions of the sample folder that stand in it, and one below.
const NEWEST: &str = "Details of V1.4.2";
const INSTALLED: &str = "Details of V1.4.1";
const DECEMBER: &str = "December Update, Released December 20, 2026, 3.4 GB from Alex";
const OLDER: &str = "V1.4.0, Released October 14, 2026, On this PC";
const OLDEST: &str = "V1.3.9, Release date disputed, On this PC";

#[gpui_kit::test]
async fn a_version_opens_its_details_and_offers_the_right_direction(cx: &mut TestAppContext) {
    let (app, _) = open(cx, 0, ItemTab::Versions).await;
    assert!(app.shows(cx, "Update to V1.4.2"));
    assert!(app.shows(cx, "Go back: V1.4.0"));
    assert!(!app.shows(cx, "Go back: V1.4.1"), "the installed one");
    assert!(!app.shows(cx, "Update: V1.4.2"), "it stands in the folder");
    assert!(app.top_of(cx, NEWEST) < app.top_of(cx, OLDER), "the folder, then the others");
    assert!(app.top_of(cx, OLDER) < app.top_of(cx, OLDEST), "newest first where that is known");
    assert!(app.top_of(cx, OLDEST) < app.top_of(cx, DECEMBER), "and last what went a separate way");
    let edit = "Edit version information: V1.4.2";
    assert!(!app.shows(cx, edit));
    app.click(cx, NEWEST);
    app.click(cx, edit);
    assert!(app.has_dialog(cx));
    app.press(cx, "escape");
    app.click(cx, NEWEST);
    assert!(!app.shows(cx, edit));
}

#[gpui_kit::test]
async fn a_patch_from_a_row_goes_from_the_older_one(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Versions).await;
    let build = |title: &str| {
        let versions = app.backend.versions(id).expect("versions");
        versions.iter().find(|v| v.title() == title).expect("known").build
    };
    app.click(cx, "Create patch: V1.4.0");
    let sides = PatchSides {
        from: Some(PatchBase::KnownVersion { item: id, build: build("V1.4.0") }),
        to: Some(PatchTarget::KnownVersion { item: id, build: build("V1.4.1") }),
    };
    assert_eq!(app.place(cx), Place::NewPatch(sides));
}

#[gpui_kit::test]
async fn a_patch_needs_the_files_of_the_version_here(cx: &mut TestAppContext) {
    let (app, _) = open(cx, 0, ItemTab::Versions).await;
    assert!(app.shows(cx, "Create patch: V1.4.0"));
    assert!(!app.shows(cx, "Create patch: V1.4.2"));
    assert!(!app.shows(cx, "Create patch: December Update"));
}

#[gpui_kit::test]
async fn the_list_is_worked_with_the_keyboard(cx: &mut TestAppContext) {
    let (app, _) = open(cx, 0, ItemTab::Versions).await;
    let edit = |title: &str| format!("Edit version information: {title}");
    app.tab_to(cx, OLDER);
    app.press(cx, "down");
    assert!(app.has_focus(cx, OLDEST), "down goes to the next row");
    app.press(cx, "enter");
    assert!(app.shows(cx, &edit("V1.3.9")));
    app.press(cx, "enter");
    assert!(!app.shows(cx, &edit("V1.3.9")));
    app.press(cx, "space");
    assert!(app.shows(cx, &edit("V1.3.9")));
    app.press(cx, "escape");
    assert!(!app.shows(cx, &edit("V1.3.9")), "Escape closes the details");
    app.press(cx, "down");
    app.press(cx, "enter");
    assert!(app.shows(cx, &edit("December Update")));
}

#[gpui_kit::test]
async fn what_stands_in_the_folder_opens_its_details_too(cx: &mut TestAppContext) {
    let (app, _) = open(cx, 0, ItemTab::Versions).await;
    app.click(cx, INSTALLED);
    assert!(app.shows(cx, "Edit version information: V1.4.1"));
    app.press(cx, "escape");
    assert!(!app.shows(cx, "Edit version information: V1.4.1"));
}

#[gpui_kit::test]
async fn the_keyboard_reaches_the_end_of_a_history_of_a_hundred_versions(cx: &mut TestAppContext) {
    let (app, id) = open_sized(cx, 8, ItemTab::Versions, 560.0).await;
    app.backend.edit_versions(id, |versions| {
        let installed = versions[0].clone();
        versions.extend((1..=99).map(|n: u8| {
            let mut version = installed.clone();
            version.build = BuildId([n; 32]);
            version.custom_name.as_mut().expect("the sample has a name").value = format!("Kit {n}");
            version.title = Some(format!("Kit {n}"));
            // Released on the days before, one after the other.
            let day = installed.dates.released.as_ref().expect("dated").value.to_unix() - i64::from(n) * 86_400;
            let released = version.dates.released.as_mut().expect("dated");
            released.value = udm_api::CalendarDate::from_unix(day).expect("a valid day");
            version.is_current = false;
            version.relationship = Relationship::Older(RelationBasis::ReleaseHistory);
            version.availability = udm_api::Availability::Offline;
            version
        }));
    });
    cx.run_until_parked();
    // So low a window has no room for a list until it is wanted.
    app.click(cx, "Other versions: Kit 1, Kit 2, Kit 3 and 96 more");
    let rows = |app: &App, cx: &mut TestAppContext| {
        let named = |n| format!("Go back: Kit {n}");
        (1..=99).filter(|n| app.shows(cx, &named(*n))).collect::<Vec<_>>()
    };
    let drawn = rows(&app, cx);
    assert!(drawn.first() == Some(&1) && drawn.len() < 40, "only what is near is drawn: {drawn:?}");
    let day = app.backend.versions(id).expect("versions");
    let first = day.iter().find(|version| version.build == BuildId([1; 32])).expect("made");
    let first = format!("Kit 1, {}, On this PC", crate::pages::item::date_line(first, &day));
    app.tab_to(cx, &first);
    for _ in 0..99 {
        app.press(cx, "down");
    }
    let last = app.find(cx, "Go back: Kit 99").expect("the last one is drawn");
    assert!(last.visible() && last.bounds().bottom() <= px(560.0), "and in view: {:?}", last.bounds());
    // The last one and the installed one make a patch.
    app.click(cx, "Create patch: Kit 99");
    let from = Some(PatchBase::KnownVersion { item: id, build: BuildId([99; 32]) });
    let installed = app.backend.versions(id).expect("versions").into_iter().find(|v| v.is_current).expect("installed");
    let to = Some(PatchTarget::KnownVersion { item: id, build: installed.build });
    assert_eq!(app.place(cx), Place::NewPatch(PatchSides { from, to }));
}

#[gpui_kit::test]
async fn the_focus_stays_on_the_parts_while_the_arrows_go_through_them(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Versions).await;
    for _ in 0..40 {
        if app.has_focus(cx, "Versions") {
            break;
        }
        app.press(cx, "tab");
    }
    for (key, tab, label) in [
        ("right", ItemTab::Profiles, "Add-ons"),
        ("right", ItemTab::Files, "Files"),
        ("left", ItemTab::Profiles, "Add-ons"),
        ("left", ItemTab::Versions, "Versions"),
    ] {
        app.press(cx, key);
        assert_eq!(app.place(cx), Place::Folder { id, tab });
        assert!(app.has_focus(cx, label), "{label}");
    }
    app.press(cx, "tab");
    app.tab_to(cx, OLDER);
}

#[gpui_kit::test]
async fn one_fast_scroll_goes_to_the_end_of_a_long_history(cx: &mut TestAppContext) {
    let (app, _) = open_sized(cx, 2, ItemTab::Versions, 560.0).await;
    app.click(cx, "Other versions: Delivery 99, Delivery 98, Delivery 97 and 96 more");
    assert!(app.shows(cx, "Go back: Delivery 99") && !app.shows(cx, "Go back: Delivery 1"));
    app.scroll_down(cx, 20_000.0);
    cx.run_until_parked();
    let last = app.find(cx, "Go back: Delivery 1").expect("the last one is drawn");
    assert!(last.visible() && last.bounds().bottom() <= px(560.0), "and in view: {:?}", last.bounds());
}

#[gpui_kit::test]
async fn a_single_version_stands_alone_in_the_folder(cx: &mut TestAppContext) {
    let (app, _) = open(cx, 8, ItemTab::Versions).await;
    assert!(app.shows(cx, "Details of Winter refresh"));
    assert!(!app.shows(cx, "Other versions"));
}

#[gpui_kit::test]
async fn a_disputed_release_date_is_not_shown_as_a_date(cx: &mut TestAppContext) {
    let (app, _) = open(cx, 0, ItemTab::Versions).await;
    app.click(cx, "V1.3.9, Release date disputed, On this PC");
    app.click(cx, "Choose which is right: V1.3.9");
    assert!(app.shows(cx, "September 9, 2026, from Alex"));
}

#[gpui_kit::test]
async fn how_many_versions_stay_is_chosen_in_the_menu(cx: &mut TestAppContext) {
    let (app, id) = open_sized(cx, 0, ItemTab::Versions, 1000.0).await;
    let kept = |app: &App| app.backend.item(id).expect("item").retention;
    assert_ne!(kept(&app), RetentionPolicy::KeepAll);
    app.click(cx, "More actions");
    app.click(cx, "Keep previous versions");
    app.click_containing(cx, "All of them, ");
    assert_eq!(kept(&app), RetentionPolicy::KeepAll, "nothing can be lost by keeping more");

    // Keeping fewer can cost V1.3.9, so it is asked, and Enter does not agree.
    let fewer = |cx: &mut TestAppContext| {
        app.click(cx, "More actions");
        app.click(cx, "Keep previous versions");
        app.click_containing(cx, "Only the installed one, ");
    };
    fewer(cx);
    app.press(cx, "enter");
    assert_eq!(kept(&app), RetentionPolicy::KeepAll);
    fewer(cx);
    app.click(cx, "Keep fewer");
    assert_eq!(kept(&app), RetentionPolicy::LatestOnly);
}

#[gpui_kit::test]
async fn one_person_is_followed_from_the_menu_with_the_keyboard_as_well(cx: &mut TestAppContext) {
    let (app, id) = open_sized(cx, 0, ItemTab::Versions, 1000.0).await;
    let mode = |app: &App| app.backend.item(id).expect("item").following.map(|following| following.mode);
    app.click(cx, "More actions");
    app.click(cx, "New versions from friends");
    app.click(cx, "Back from New versions from friends");
    assert!(app.shows(cx, "Open in Explorer"), "the entries before are back");
    app.click(cx, "New versions from friends");
    app.click(cx, "Alex");
    app.press(cx, "left");
    app.click(cx, "Alex");
    // What replaces files without asking is asked about, and Enter does not agree.
    app.click(cx, "Install them automatically…");
    app.press(cx, "enter");
    assert_ne!(mode(&app), Some(udm_api::FollowMode::Install));
    app.click(cx, "More actions");
    app.click(cx, "New versions from friends");
    app.click(cx, "Alex");
    app.click(cx, "Only show them");
    assert!(!app.shows(cx, "Alex"), "a choice closes the menu");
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
    assert!(app.tells_failure(cx), "says what went wrong");
    app.backend.set_mode(DemoState::Full);
    app.click(cx, "Save");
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
    app.click(cx, "September 9, 2026, from Alex");
    app.click(cx, "Save");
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
    assert!(app.shows(cx, "Go back: December Update"));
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
        // What is named is the whole area: near its top, above the drawn switch.
        let above = gpui_kit::point(switch.center().x, switch.top() + px(3.0));
        window.pointer_down(above, MouseButton::Left, cx);
        window.pointer_up(above, MouseButton::Left, cx);
    });
    assert!(!active(&app).packages[0].enabled);
    assert!(active(&app).needs_apply);
    app.click(cx, "Apply changes…");
    assert!(app.has_dialog(cx));
}

#[gpui_kit::test]
async fn add_ons_are_reordered_by_menu_key_and_dragging(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Profiles).await;
    let order = |app: &App| app.profile(id, 0).packages.iter().map(|e| e.package).collect::<Vec<_>>();
    let [textures, lighting, hud] = order(&app)[..] else { panic!("three add-ons") };

    app.click(cx, "More actions: HD Texture Pack");
    app.click(cx, "Move down, Alt+Down");
    assert_eq!(order(&app), [lighting, textures, hud]);

    app.tab_to(cx, "Use HD Texture Pack");
    app.press(cx, "alt-up");
    app.press(cx, "alt-up");
    assert_eq!(order(&app), [textures, lighting, hud]);
    app.press(cx, "up");
    app.press(cx, "down");
    assert_eq!(order(&app), [textures, lighting, hud], "only together with Alt");

    app.act(cx, |window, cx| {
        // The handle is at the left of the row, beside the tile.
        let grip = |window: &Window, row| {
            let row = window.find_by_label(row).bounds();
            gpui_kit::point(row.left() + px(17.0), row.center().y)
        };
        let (from, to) = (grip(window, "Old HUD"), grip(window, "HD Texture Pack"));
        window.drag(from, to, cx);
    });
    assert_eq!(order(&app), [hud, textures, lighting]);
}

/// Chooses another profile in the menu that is named after the one shown.
fn show_profile(app: &App, cx: &mut TestAppContext, shown: &str, name: &str) {
    app.click(cx, &format!("Profile: {shown}"));
    app.click(cx, name);
    assert!(app.shows(cx, &format!("Profile: {name}")));
}

#[gpui_kit::test]
async fn a_profile_is_renamed_duplicated_and_deleted(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Profiles).await;
    let names = |app: &App| app.backend.profiles(id).expect("profiles").into_iter().map(|p| p.name).collect::<Vec<_>>();
    show_profile(&app, cx, "HD textures", "Photo mode");
    app.click(cx, "Profile actions");
    app.click(cx, "Rename…");
    app.input(cx, "Screenshots");
    app.press(cx, "enter");
    assert_eq!(names(&app), ["HD textures", "Screenshots"]);

    app.click(cx, "Profile actions");
    app.click(cx, "Duplicate…");
    app.press(cx, "enter");
    assert_eq!(names(&app), ["HD textures", "Screenshots", "Screenshots copy"]);

    app.click(cx, "Profile actions");
    app.click(cx, "Delete profile…");
    app.press(cx, "enter");
    assert_eq!(names(&app).len(), 3, "Enter does not delete");
    app.click(cx, "Profile actions");
    app.click(cx, "Delete profile…");
    app.click(cx, "Delete profile");
    assert_eq!(names(&app), ["HD textures", "Screenshots"]);

    // The one in use cannot be deleted.
    assert!(app.shows(cx, "Profile: HD textures"), "the one in use is shown again");
    app.click(cx, "Profile actions");
    app.click(cx, "Delete profile…, In use");
    assert!(!app.has_dialog(cx));
}

#[gpui_kit::test]
async fn a_form_that_failed_stays_open_and_says_why(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Profiles).await;
    show_profile(&app, cx, "HD textures", "Photo mode");
    app.click(cx, "Profile actions");
    app.click(cx, "Rename…");
    app.input(cx, "Photo mode two");
    app.backend.set_mode(DemoState::Error);
    app.press(cx, "enter");
    assert!(app.tells_failure(cx), "says what went wrong");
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
    show_profile(&app, cx, "Original files", "Tuned");
    app.click(cx, "Add an add-on…");
    app.click(cx, "Other ways to add one");
    app.click(cx, "What changed in this folder, Since its version was read");
    app.advance(cx, 2.0);
    app.click(cx, "Add add-on");
    app.advance(cx, 10.0);
    // The profile that was open is the one offered first.
    app.click(cx, "Add to a profile");
    app.click(cx, "Tuned");
    let entries = app.profile(id, 0).packages;
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].enabled, "nothing is switched on by itself");
}

#[gpui_kit::test]
async fn a_new_profile_needs_a_name_of_its_own(cx: &mut TestAppContext) {
    let (app, id) = open(cx, 0, ItemTab::Profiles).await;
    let count = |app: &App| app.backend.profiles(id).expect("profiles").len();
    app.click(cx, "Profile actions");
    app.click(cx, "New profile…");
    app.press(cx, "enter");
    app.input(cx, "Photo mode");
    app.press(cx, "enter");
    assert_eq!(count(&app), 2);
    app.input(cx, " two");
    app.press(cx, "enter");
    assert_eq!(count(&app), 3);
    // The new one is shown.
    assert!(app.shows(cx, "Profile: Photo mode two"));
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
    let (app, id) = open(cx, 0, ItemTab::Versions).await;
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
    assert_eq!(app.place(cx), Place::Home);
}

#[gpui_kit::test]
async fn an_empty_folder_says_so_and_offers_nothing_that_cannot_work(cx: &mut TestAppContext) {
    let app = App::open(cx, 1400.0).await;
    let offer = app.backend.shared_items().expect("offers");
    let offer = offer.iter().find(|offer| offer.name == "Voxel Workshop").expect("offered");
    let id = offer.collection;
    app.backend.link_shared_item(id, udm_api::LinkTarget::NewFolder("D:/Games/new".into())).expect("linked");
    cx.run_until_parked();
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    assert!(!app.shows(cx, "Offer Unknown version to a friend"));
    assert!(app.is_disabled(cx, "Create patch"));
    app.go(cx, Place::Folder { id, tab: ItemTab::Profiles });
    assert!(!app.shows(cx, "Add add-on…"));
}

#[gpui_kit::test]
async fn an_interrupted_update_offers_both_ways_on_in_the_folder(cx: &mut TestAppContext) {
    let app = App::open(cx, 1400.0).await;
    let library = app.backend.library().expect("sample library");
    let item = library.iter().find(|item| item.status == udm_api::ItemStatus::NeedsRecovery).expect("one");
    app.go(cx, Place::Folder { id: item.id, tab: ItemTab::Versions });
    assert!(app.shows(cx, "Put everything back"));
    assert!(app.is_disabled(cx, "Create patch"));
    app.click(cx, "Finish the update");
    app.backend.advance(120.0);
    cx.run_until_parked();
    assert!(!app.shows(cx, "Finish the update"));
}

#[gpui_kit::test]
async fn with_very_little_room_create_patch_is_in_the_menu(cx: &mut TestAppContext) {
    // As wide as the smallest window with the largest text.
    let app = App::start(cx, DemoState::Calm, Start::default(), 585.0, 900.0).await;
    app.go(cx, Place::Folder { id: app.meridian(), tab: ItemTab::Versions });
    assert!(!app.shows(cx, "Create patch"));
    app.click(cx, "More actions");
    app.click(cx, "Create patch");
    assert!(matches!(app.place(cx), Place::NewPatch(sides) if sides.from.is_some() && sides.to.is_some()));
}
