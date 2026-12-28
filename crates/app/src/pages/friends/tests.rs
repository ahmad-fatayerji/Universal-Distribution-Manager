//! The page and its dialogs, driven through the real shell as a person would.

use gpui_kit::{ClipboardItem, TestAppContext, px};
use udm_api::{Audience, Backend, CollectionId, Confidence, FollowMode, Friend, ItemDetail, Role};

use crate::cli::DemoState;
use crate::nav::{Dialog, Page};
use crate::shell::Start;
use crate::testing::App;

/// Tall, so that everything in a dialog can be clicked.
async fn open(cx: &mut TestAppContext, mode: DemoState) -> App {
    open_sized(cx, mode, 1120.0, 1080.0).await
}

async fn open_sized(cx: &mut TestAppContext, mode: DemoState, width: f32, height: f32) -> App {
    App::start(cx, mode, Start::default(), width, height).await
}

async fn on_the_page(cx: &mut TestAppContext) -> App {
    let app = open(cx, DemoState::Full).await;
    app.go(cx, Page::Friends);
    app
}

impl App {
    fn finish_jobs(&self, cx: &mut TestAppContext) {
        self.advance(cx, 30.0);
    }

    /// Their number once everything has ended that was under way at the start.
    fn toasts_from_before(&self, cx: &mut TestAppContext) -> usize {
        for _ in 0..10 {
            self.finish_jobs(cx);
        }
        self.toasts(cx)
    }

    fn friends(&self) -> Vec<Friend> {
        self.backend.friends().expect("friends")
    }

    /// The library's items in the order of the sample world.
    fn item_id(&self, at: usize) -> CollectionId {
        self.backend.library().expect("library")[at].id
    }

    fn item(&self, id: CollectionId) -> ItemDetail {
        self.backend.item(id).expect("item")
    }
}

#[gpui_kit::test]
async fn the_page_lists_people_and_offers_a_way_in_when_there_are_none(cx: &mut TestAppContext) {
    let app = on_the_page(cx).await;
    for label in ["More actions: Alex", "Unblock: Priya", "Members: Friday Crew", "Get this folder: Voxel Workshop"] {
        assert!(app.shows(cx, label), "{label}");
    }
    assert!(app.shows(cx, "Invite into: Friday Crew"));
    assert!(app.find(cx, "Invite into: Modding Lab").is_none(), "members cannot invite");
    app.scroll_down(cx, 2400.0);
    assert!(app.shows(cx, "Share my version: Project Meridian"));

    let empty = open(cx, DemoState::Empty).await;
    empty.go(cx, Page::Friends);
    for label in ["Invite a friend", "Accept invitation…", "New group…", "Create offline patch…"] {
        assert!(empty.shows(cx, label), "{label}");
    }

    let broken = open(cx, DemoState::Error).await;
    broken.go(cx, Page::Friends);
    assert!(broken.shows(cx, "Try again"));
    broken.backend.set_mode(DemoState::Full);
    broken.click(cx, "Try again");
    assert!(broken.shows(cx, "More actions: Alex"));
}

#[gpui_kit::test]
async fn the_keyboard_reaches_every_row_and_keeps_it_on_screen(cx: &mut TestAppContext) {
    let app = open_sized(cx, DemoState::Full, 860.0, 560.0).await;
    app.go(cx, Page::Friends);
    let last = "More actions: Nebula Cinematic Asset Library";
    assert!(!app.shows(cx, last), "the page is longer than the window");
    let stops = [
        "Get this folder: Voxel Workshop",
        "More actions: Ahmad",
        "Unblock: Priya",
        "New group…",
        "Members: Friday Crew",
        "Members: Modding Lab",
        "Share my version: Project Meridian",
        last,
    ];
    for stop in stops {
        let reached = (0..12).any(|_| {
            app.press(cx, "tab");
            app.has_focus(cx, stop)
        });
        assert!(reached, "Tab gets to {stop}");
        let bounds = app.find(cx, stop).expect("it has the focus").bounds();
        assert!(bounds.top() > px(0.0) && bounds.bottom() < px(560.0), "{stop} can be seen: {bounds:?}");
    }
}

#[gpui_kit::test]
async fn removing_and_blocking_a_friend_ask_first(cx: &mut TestAppContext) {
    let app = on_the_page(cx).await;
    let before = app.friends().len();
    app.click(cx, "More actions: Alex");
    app.click(cx, "Remove friend…");
    // Cancel has the focus.
    app.press(cx, "enter");
    assert_eq!(app.friends().len(), before);
    app.click(cx, "More actions: Alex");
    app.click(cx, "Remove friend…");
    app.click(cx, "Remove friend");
    assert_eq!(app.friends().len(), before - 1);
    assert!(!app.shows(cx, "More actions: Alex"));

    let blocked = |app: &App| app.friends().iter().find(|f| f.name == "Sam").expect("Sam").blocked;
    app.click(cx, "More actions: Sam");
    app.click(cx, "Block…");
    assert!(!blocked(&app), "asks first");
    app.click(cx, "Block");
    assert!(blocked(&app));
    app.click(cx, "Unblock: Sam");
    assert!(!blocked(&app));
}

#[gpui_kit::test]
async fn this_pc_is_renamed_in_place(cx: &mut TestAppContext) {
    let app = on_the_page(cx).await;
    let name = |app: &App| app.backend.my_device().expect("device").display_name;
    let before = name(&app);
    app.click(cx, "Rename this PC");
    app.press(cx, "ctrl-a");
    app.press(cx, "backspace");
    app.press(cx, "enter");
    assert_eq!(name(&app), before, "a name is needed");
    app.input(cx, "Kitchen PC");
    app.press(cx, "escape");
    assert_eq!(name(&app), before);
    assert!(app.has_focus(cx, "Rename this PC"), "the keyboard goes on where it was");
    app.click(cx, "Rename this PC");
    app.press(cx, "ctrl-a");
    app.input(cx, "Kitchen PC");
    app.press(cx, "enter");
    assert_eq!(name(&app), "Kitchen PC");
}

#[gpui_kit::test]
async fn the_sharing_switch_turns_once_per_click(cx: &mut TestAppContext) {
    let app = on_the_page(cx).await;
    let on = |app: &App| app.backend.settings().expect("settings").sharing_enabled;
    assert!(on(&app));
    app.click(cx, "Sharing with friends and groups");
    assert!(!on(&app));
    assert!(app.shows(cx, "Create offline patch…"), "says that everything local still works");
    app.click(cx, "Sharing with friends and groups");
    assert!(on(&app));
}

#[gpui_kit::test]
async fn a_friend_is_followed_and_sharing_ends_from_the_page(cx: &mut TestAppContext) {
    let app = on_the_page(cx).await;
    let nebula = app
        .backend
        .library()
        .expect("library")
        .into_iter()
        .find(|item| item.name == "Nebula Cinematic Asset Library")
        .expect("in the library")
        .id;
    app.scroll_down(cx, 2400.0);
    // Shared with a group, in which only Ahmad may share new versions.
    app.click(cx, "Follow: Nebula Cinematic Asset Library");
    assert!(app.find(cx, "Tell me about Alex's versions").is_none());
    app.click(cx, "Tell me about Ahmad's versions");
    assert_eq!(app.item(nebula).following.map(|f| f.mode), Some(FollowMode::Notify));

    // Installing without asking is asked about.
    app.click(cx, "Following: Nebula Cinematic Asset Library");
    app.click(cx, "Install Ahmad's versions automatically…");
    app.press(cx, "enter");
    assert_eq!(app.item(nebula).following.map(|f| f.mode), Some(FollowMode::Notify));
    app.click(cx, "Following: Nebula Cinematic Asset Library");
    app.click(cx, "Stop following");
    assert_eq!(app.item(nebula).following, None);

    app.click(cx, "More actions: Nebula Cinematic Asset Library");
    app.click(cx, "Stop sharing with Friday Crew…");
    assert!(!app.item(nebula).shared_with.is_empty());
    app.click(cx, "Stop sharing");
    assert!(app.item(nebula).shared_with.is_empty());
    assert!(!app.shows(cx, "Share my version: Nebula Cinematic Asset Library"));
}

#[gpui_kit::test]
async fn an_invitation_is_created_and_copied(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    app.dialog(cx, Dialog::Invite { group: None });
    app.press(cx, "enter");
    app.click(cx, "Copy invitation");
    let copied = cx.read_from_clipboard().and_then(|item| item.text()).expect("copied");
    assert!(copied.starts_with("udm-invite:friend"), "{copied}");
    assert!(app.shows(cx, "Copied"), "the button says so");
}

#[gpui_kit::test]
async fn an_invitation_that_cannot_be_made_can_be_tried_again(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    app.dialog(cx, Dialog::Invite { group: None });
    app.backend.set_mode(DemoState::Error);
    app.click(cx, "Create invitation");
    assert!(app.shows(cx, "Details"), "what went wrong is in the dialog");
    app.backend.set_mode(DemoState::Full);
    app.click(cx, "Create invitation");
    assert!(app.shows(cx, "Copy invitation"));
}

#[gpui_kit::test]
async fn an_invitation_is_shown_before_it_is_accepted(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let friends = app.friends().len();
    let toasts = app.toasts_from_before(cx);
    app.dialog(cx, Dialog::AcceptInvitation { text: Some("udm-invite:expired".into()) });
    assert!(app.is_disabled(cx, "Accept invitation"), "it has expired");
    app.press(cx, "enter");
    app.finish_jobs(cx);
    assert_eq!(app.friends().len(), friends);

    app.dialog(cx, Dialog::AcceptInvitation { text: None });
    app.input(cx, "hello");
    assert!(app.is_disabled(cx, "Accept invitation"), "nothing to accept");
    cx.write_to_clipboard(ClipboardItem::new_string("  udm-invite:friend\n".into()));
    app.click(cx, "Paste");
    assert_eq!(app.friends().len(), friends, "pasting accepts nothing");
    app.click(cx, "Accept invitation");
    assert!(app.shows(cx, "Stop waiting"), "the other side has to confirm");
    app.finish_jobs(cx);
    assert_eq!(app.friends().len(), friends + 1);
    assert_eq!(app.toasts(cx), toasts, "the dialog says it already");
    app.press(cx, "enter");
    assert!(!app.has_dialog(cx), "Enter presses Done");
}

#[gpui_kit::test]
async fn a_group_needs_a_name_and_leaving_it_asks_first(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let groups = |app: &App| app.backend.groups().expect("groups");
    let before = groups(&app).len();
    app.dialog(cx, Dialog::Group { id: None });
    app.press(cx, "enter");
    assert_eq!(groups(&app).len(), before);
    app.input(cx, "Book club");
    app.press(cx, "enter");
    let made = groups(&app);
    assert_eq!(made.len(), before + 1);
    assert_eq!(made.iter().find(|g| g.name == "Book club").expect("made").my_role, Role::Owner);
    assert!(app.shows(cx, "Invite someone…"), "goes on with the group");

    app.click(cx, "Leave group…");
    app.press(cx, "enter");
    assert_eq!(groups(&app).len(), before + 1, "Enter goes back");
    app.click(cx, "Leave group…");
    app.click(cx, "Leave group");
    assert_eq!(groups(&app).len(), before);
}

#[gpui_kit::test]
async fn roles_are_changed_and_members_removed_by_those_who_may(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let groups = app.backend.groups().expect("groups");
    let (mine, theirs) = (groups[0].id, groups[1].id);
    let member = |app: &App, name: &str| {
        let groups = app.backend.groups().expect("groups");
        groups[0].members.iter().find(|m| m.name == name).map(|m| m.role)
    };
    app.dialog(cx, Dialog::Group { id: Some(theirs) });
    assert!(!app.shows(cx, "Remove from the group: Alex"), "a member manages nobody");
    app.dialog(cx, Dialog::Group { id: Some(mine) });
    app.click(cx, "Role of Alex: Member");
    app.click(cx, "Publisher: Can receive, and share new versions.");
    assert_eq!(member(&app, "Alex"), Some(Role::Publisher));
    app.click(cx, "Remove from the group: Alex");
    app.press(cx, "enter");
    assert!(member(&app, "Alex").is_some(), "Enter goes back");
    app.click(cx, "Remove from the group: Alex");
    app.click(cx, "Remove from group");
    assert_eq!(member(&app, "Alex"), None);
}

#[gpui_kit::test]
async fn sharing_needs_people_and_consent(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    // Hollow Reach has not been shared before.
    let hollow = app.item_id(1);
    let toasts = app.toasts_from_before(cx);
    app.dialog(cx, Dialog::Share { item: hollow });
    assert!(app.is_disabled(cx, "Share version"), "nobody chosen");
    app.click(cx, "Friday Crew (group)");
    assert!(app.is_disabled(cx, "Share version"), "no consent yet");
    app.press(cx, "enter");
    app.finish_jobs(cx);
    assert!(app.item(hollow).shared_with.is_empty());
    app.click(cx, "Let them download from this PC");
    app.click(cx, "Share version");
    app.finish_jobs(cx);
    assert_eq!(app.toasts(cx), toasts, "the dialog says it already");
    let shared_with = app.item(hollow).shared_with;
    assert!(matches!(shared_with.as_slice(), [Audience::Group { name, .. }] if name == "Friday Crew"));
    app.press(cx, "enter");
    assert!(!app.has_dialog(cx), "Enter presses Done");

    // Everything is filled in the next time, except after sharing was turned off.
    app.dialog(cx, Dialog::Share { item: hollow });
    assert!(!app.is_disabled(cx, "Share version"));
    app.press(cx, "escape");
    app.go(cx, Page::Friends);
    app.click(cx, "Sharing with friends and groups");
    app.dialog(cx, Dialog::Share { item: hollow });
    assert!(!app.shows(cx, "Let them download from this PC"), "agreed to already; that it turns sharing on is said");
    app.click(cx, "Share version");
    assert!(app.backend.settings().expect("settings").sharing_enabled);
}

#[gpui_kit::test]
async fn private_looking_files_are_seen_without_scrolling(cx: &mut TestAppContext) {
    let app = open_sized(cx, DemoState::Full, 860.0, 560.0).await;
    app.dialog(cx, Dialog::Share { item: app.item_id(1) });
    assert!(app.shows(cx, "Review files"));
    assert!(app.shows(cx, "Friday Crew (group)"));
}

#[gpui_kit::test]
async fn a_guessed_release_date_is_shared_only_when_confirmed(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    // The archive with the long name: only its file dates are known.
    let archive = app.item_id(4);
    let known = |app: &App| {
        let item = app.item(archive);
        let current = item.versions.into_iter().find(|v| v.is_current).expect("installed");
        current.dates.released.filter(|date| date.confidence >= Confidence::Detected).map(|date| date.value)
    };
    let guess = app.backend.preview_share(archive).expect("preview").suggested_date.expect("a guess");
    assert_eq!((guess.confidence, known(&app)), (Confidence::Estimate, None));
    let share = |cx: &mut TestAppContext, confirm: bool| {
        app.dialog(cx, Dialog::Share { item: archive });
        if !app.item(archive).shared_with.is_empty() {
            assert!(confirm);
        } else {
            app.click(cx, "Alex");
            app.click(cx, "Let them download from this PC");
        }
        if confirm {
            app.click(cx, &format!("Yes, it was released on {}", guess.value));
        }
        app.click(cx, "Share version");
        app.finish_jobs(cx);
        assert_eq!(app.item(archive).shared_with.len(), 1);
    };
    share(cx, false);
    assert_eq!(known(&app), None, "the guess stays a guess");
    share(cx, true);
    assert_eq!(known(&app), Some(guess.value));
}

#[gpui_kit::test]
async fn a_share_that_fails_keeps_the_form(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let hollow = app.item_id(1);
    app.dialog(cx, Dialog::Share { item: hollow });
    app.click(cx, "Alex");
    app.click(cx, "Let them download from this PC");
    app.backend.set_mode(DemoState::Error);
    app.click(cx, "Share version");
    assert!(app.shows(cx, "Details"), "what went wrong is in the dialog");
    app.backend.set_mode(DemoState::Full);
    app.click(cx, "Share version");
    app.finish_jobs(cx);
    assert_eq!(app.item(hollow).shared_with.len(), 1);
}

/// Lets the dialog look at the folder that was typed.
fn look(cx: &mut TestAppContext) {
    cx.executor().advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn who_has_access_is_said_and_only_others_can_be_added(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let meridian = app.meridian();
    let before = app.item(meridian).shared_with;
    app.dialog(cx, Dialog::Share { item: meridian });
    assert!(!app.shows(cx, "Friday Crew (group)"), "has access, so there is nothing to tick");
    assert!(app.shows(cx, "Friday Crew and Ahmad can receive it already."));
    assert!(!app.shows(cx, "Let them download from this PC"), "agreed to before");
    app.click(cx, "Alex");
    app.click(cx, "Share version");
    app.finish_jobs(cx);
    assert_eq!(app.item(meridian).shared_with.len(), before.len() + 1);
}

#[gpui_kit::test]
async fn looking_at_the_files_keeps_what_was_typed(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let hollow = app.item_id(1);
    app.dialog(cx, Dialog::Share { item: hollow });
    app.click(cx, "Alex");
    app.click(cx, "Let them download from this PC");
    app.click(cx, "Review files");
    assert!(app.shows(cx, "Files that look private"));
    app.click(cx, "Back to sharing");
    assert!(!app.is_disabled(cx, "Share version"), "still filled in");
    app.click(cx, "Review files");
    app.click(cx, "Open the Files tab");
    assert!(!app.has_dialog(cx));
    app.dialog(cx, Dialog::Share { item: hollow });
    assert!(!app.is_disabled(cx, "Share version"), "and again after the Files tab");
}

#[gpui_kit::test]
async fn a_shared_folder_needs_a_place_and_then_shows_the_preview(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let offer = app.backend.shared_items().expect("offers")[1].clone();
    let count = app.backend.library().expect("library").len();
    app.dialog(cx, Dialog::LinkItem { collection: offer.collection });
    assert!(app.is_disabled(cx, "Compare and continue"), "no folder chosen");
    // The field for it has the focus.
    app.input(cx, "Pictures");
    assert!(app.is_disabled(cx, "Compare and continue"), "not a full path");
    app.press(cx, "ctrl-a");
    app.input(cx, "D:\\Pictures\\Sam");
    look(cx);
    assert!(app.is_disabled(cx, "Compare and continue"), "that folder has files");
    app.press(cx, "ctrl-a");
    app.input(cx, "D:\\Pictures\\new");
    look(cx);
    app.click(cx, "Compare and continue");
    assert_eq!(app.backend.library().expect("library").len(), count + 1);
    assert!(app.has_dialog(cx), "the preview asks before anything is downloaded");
}

#[gpui_kit::test]
async fn a_folder_that_looks_right_is_only_used_when_somebody_says_so(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let offer = app.backend.shared_items().expect("offers")[0].clone();
    let suggested = offer.suggested_match.expect("a suggestion");
    app.dialog(cx, Dialog::LinkItem { collection: offer.collection });
    assert!(app.is_disabled(cx, "Compare and continue"), "a suggestion is not a choice");
    app.click(cx, &suggested.display().to_string());
    assert!(app.is_disabled(cx, "Compare and continue"), "which of the two versions is not for the app to say");
    app.click(cx, "0.8");
    assert!(!app.is_disabled(cx, "Compare and continue"));
    app.click(cx, "Another folder I already have");
    app.input(cx, "D:\\Games\\Other");
    look(cx);
    assert!(!app.is_disabled(cx, "Compare and continue"), "typing goes into the field");
    app.click(cx, &suggested.display().to_string());
    app.click(cx, "Tell me when Alex shares a new version");
    app.click(cx, "Compare and continue");
    let item = app.item(offer.collection);
    assert_eq!(item.item.path, suggested);
    assert_eq!(item.following.map(|f| f.mode), Some(FollowMode::Notify));
}
