//! The panel and its dialogs, driven through the real shell as a person would.

use gpui_kit::{ClipboardItem, TestAppContext};
use udm_api::{Audience, Backend, Channel, CollectionId, Confidence, FollowMode, Friend, ItemDetail, JobKind, Role};

use crate::cli::DemoState;
use crate::nav::{Dialog, ItemTab, Panel, Place};
use crate::panels::people::words;
use crate::shell::Start;
use crate::testing::App;

/// Tall, so that everything in a dialog can be clicked.
async fn open(cx: &mut TestAppContext, mode: DemoState) -> App {
    open_sized(cx, mode, 1120.0, 1080.0).await
}

async fn open_sized(cx: &mut TestAppContext, mode: DemoState, width: f32, height: f32) -> App {
    App::start(cx, mode, Start::default(), width, height).await
}

async fn with_panel(cx: &mut TestAppContext) -> App {
    let app = open(cx, DemoState::Full).await;
    app.panel(cx, Panel::People);
    app
}

impl App {
    /// As the switch in the settings does it.
    fn sharing_off(&self, cx: &mut TestAppContext) {
        self.act(cx, |_, cx| {
            crate::app::store(cx).update(cx, |store, cx| store.change_settings(|s| s.sharing_enabled = false, cx));
        });
        self.advance(cx, 1.0);
    }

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
async fn the_panel_lists_people_and_offers_a_way_in_when_there_are_none(cx: &mut TestAppContext) {
    let app = with_panel(cx).await;
    for label in ["More actions: Alex", "More actions: Priya", "Group: Friday Crew", "Get this folder: Voxel Workshop"]
    {
        assert!(app.seek(cx, label).is_some(), "{label}");
    }

    let empty = open(cx, DemoState::Empty).await;
    empty.panel(cx, Panel::People);
    if empty.shows(cx, "Turn on sharing") {
        empty.click(cx, "Turn on sharing");
    }
    for label in ["Invite a friend", "Enter invitation…", "New group…"] {
        assert!(empty.seek(cx, label).is_some(), "{label}");
    }

    let broken = open(cx, DemoState::Error).await;
    broken.panel(cx, Panel::People);
    assert!(broken.shows(cx, "Try again"));
    broken.backend.set_mode(DemoState::Full);
    broken.click(cx, "Try again");
    assert!(broken.shows(cx, "More actions: Alex"));
}

/// Every control of the panel, by Tab alone.
#[gpui_kit::test]
async fn the_keyboard_reaches_everything_in_the_panel(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let meridian = app.meridian();
    app.go(cx, Place::Folder { id: meridian, tab: ItemTab::Files });
    app.panel(cx, Panel::People);
    for label in [
        "More actions: Project Meridian",
        "Following Robin: Project Meridian",
        "More actions: Alex",
        "More actions: Priya",
        "Invite a friend",
        "Enter invitation…",
    ] {
        app.tab_to(cx, label);
    }
    // What opens something, by its place after a control that tells its focus.
    let opened = |app: &App, cx: &mut TestAppContext, from: &str, tabs: usize, button: &str| {
        app.tab_to(cx, from);
        for _ in 0..tabs {
            app.press(cx, "tab");
        }
        app.press(cx, "enter");
        assert!(app.shows(cx, button), "{button} is in the dialog");
        app.press(cx, "escape");
        assert!(!app.has_dialog(cx));
    };
    opened(&app, cx, "Following Robin: Project Meridian", 1, "Compare and continue");
    opened(&app, cx, "Enter invitation…", 1, "Create group");
    opened(&app, cx, "Enter invitation…", 2, "Leave group…");
    // What is in a menu is reached too.
    app.tab_to(cx, "More actions: Priya");
    for key in ["enter", "down", "enter"] {
        app.press(cx, key);
    }
    assert!(!app.friends().iter().any(|friend| friend.blocked), "Unblock is the first entry");
}

#[gpui_kit::test]
async fn with_sharing_off_the_panel_is_one_sentence_and_one_button(cx: &mut TestAppContext) {
    let app = with_panel(cx).await;
    app.sharing_off(cx);
    assert!(!app.shows(cx, "Invite a friend"));
    assert!(!app.shows(cx, "More actions: Alex"));
    app.click(cx, "Turn on sharing");
    assert!(app.backend.settings().expect("settings").sharing_enabled);
    assert!(app.shows(cx, "Invite a friend"));
}

#[gpui_kit::test]
async fn removing_and_blocking_a_friend_ask_first(cx: &mut TestAppContext) {
    let app = with_panel(cx).await;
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
    app.click(cx, "More actions: Sam");
    app.click(cx, "Unblock");
    assert!(!blocked(&app));
}

#[gpui_kit::test]
async fn the_open_folder_is_followed_and_sharing_ends_from_the_panel(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let nebula = app
        .backend
        .library()
        .expect("library")
        .into_iter()
        .find(|item| item.name == "Nebula Cinematic Asset Library")
        .expect("in the library")
        .id;
    app.go(cx, Place::Folder { id: nebula, tab: ItemTab::Versions });
    app.panel(cx, Panel::People);
    // Shared with a group, in which only Robin may share new versions.
    app.click(cx, "Follow: Nebula Cinematic Asset Library");
    assert!(app.find(cx, "Tell me about Alex's versions").is_none());
    app.click(cx, "Tell me about Robin's versions");
    assert_eq!(app.item(nebula).following.map(|f| f.mode), Some(FollowMode::Notify));

    // Installing without asking is asked about.
    app.click(cx, "Following Robin: Nebula Cinematic Asset Library");
    app.click(cx, "Install Robin's versions automatically…");
    app.press(cx, "enter");
    assert_eq!(app.item(nebula).following.map(|f| f.mode), Some(FollowMode::Notify));
    app.click(cx, "Following Robin: Nebula Cinematic Asset Library");
    app.click(cx, "Stop following");
    assert_eq!(app.item(nebula).following, None);

    app.click(cx, "More actions: Nebula Cinematic Asset Library");
    app.click(cx, "Stop sharing with Friday Crew…");
    assert!(!app.item(nebula).shared_with.is_empty());
    app.click(cx, "Stop sharing");
    assert!(app.item(nebula).shared_with.is_empty());
    assert!(!app.shows(cx, "Stop sharing with Friday Crew…"));
}

#[gpui_kit::test]
async fn an_invitation_is_created_and_copied(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    app.dialog(cx, Dialog::Invite { group: None });
    app.press(cx, "enter");
    let copied = cx.read_from_clipboard().and_then(|item| item.text()).expect("copied");
    assert!(copied.contains("udm1") && copied.len() > 300, "{copied}");
    assert!(copied.contains("Paste invitation"), "it says what to do with it: {copied}");
    cx.write_to_clipboard(ClipboardItem::new_string("other".into()));
    app.click(cx, "Copy again");
    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), Some(copied));
    app.click(cx, "Done");
    assert!(!app.has_dialog(cx));
}

#[gpui_kit::test]
async fn an_invitation_that_cannot_be_made_can_be_tried_again(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    app.dialog(cx, Dialog::Invite { group: None });
    assert!(!app.tells_failure(cx));
    app.backend.set_mode(DemoState::Error);
    app.click(cx, "Copy invitation");
    assert!(app.tells_failure(cx), "what went wrong is in the dialog");
    app.backend.set_mode(DemoState::Full);
    app.click(cx, "Copy invitation");
    assert!(app.shows(cx, "Copy again"));
}

#[gpui_kit::test]
async fn an_invitation_is_shown_before_it_is_accepted(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let friends = app.friends().len();
    app.dialog(cx, Dialog::AcceptInvitation { text: Some("udm1-expired".into()) });
    assert!(app.shows(cx, "This invitation has expired"));
    assert!(app.shows(cx, "Ask Morgan for a new one."));
    assert!(!app.shows(cx, "Accept"), "it has expired");
    app.press(cx, "enter");
    app.finish_jobs(cx);
    assert_eq!(app.friends().len(), friends);

    cx.write_to_clipboard(ClipboardItem::new_string("hello".into()));
    app.dialog(cx, Dialog::AcceptInvitation { text: None });
    assert!(app.shows(cx, "There is no invitation to paste"));
    assert!(!app.shows(cx, "Accept"), "nothing to accept");
    cx.write_to_clipboard(ClipboardItem::new_string("  udm1-friend\n".into()));
    app.click(cx, "Try again");
    assert!(app.shows(cx, "Morgan invites you"));
    assert_eq!(app.friends().len(), friends, "pasting accepts nothing");
    app.click(cx, "Accept");
    assert!(app.shows(cx, "Stop waiting"), "the other side has to confirm");
    assert!(app.shows(cx, "Morgan's PC has to have UDM open now."));
    app.finish_jobs(cx);
    assert_eq!(app.friends().len(), friends + 1);
    assert!(!app.has_dialog(cx), "the window goes");
}

#[gpui_kit::test]
async fn a_whole_chat_message_can_be_pasted_and_a_huge_one_changes_nothing(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let own = app.backend.create_invitation(None, Role::Member).expect("made").text;
    let paste = |cx: &mut TestAppContext, text: String| {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        app.dialog(cx, Dialog::AcceptInvitation { text: None });
    };
    paste(cx, format!("Paste invitation:\n{own}\nsee you"));
    assert!(app.shows(cx, "This is your own invitation"));
    assert!(app.shows(cx, "Send it to a friend, it works on their PC."));
    paste(cx, "udm1-friend ".repeat(1 << 18));
    assert!(app.shows(cx, "There is no invitation to paste"));
    assert!(!app.shows(cx, "Accept"));
    paste(cx, "Hello,\nudm1-friend\nbye".into());
    assert!(app.shows(cx, "Accept"));
}

#[gpui_kit::test]
async fn an_invitation_that_is_not_for_oneself_cannot_be_accepted(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let own = app.backend.create_invitation(None, Role::Member).expect("made").text;
    let cases = [
        (own.as_str(), "This is your own invitation"),
        ("udm1-robin", "You and Robin are friends already"),
        ("udm1-crew", "You are in Friday Crew already"),
        ("udm1-priya", "You have blocked Priya"),
    ];
    for (text, said) in cases {
        app.dialog(cx, Dialog::AcceptInvitation { text: Some(text.into()) });
        assert!(app.shows(cx, said), "{said}");
        assert!(!app.shows(cx, "Accept"), "{said}");
    }
    app.click(cx, "Unblock");
    assert!(app.shows(cx, "You and Priya are friends already"), "unblocked here, she is a friend as before");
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
    assert!(app.shows(cx, "Invite people…"), "goes on with the group");
    assert!(app.shows(cx, "Nobody is in Book club yet"));

    assert!(!app.shows(cx, "Leave group…"), "a group needs an owner, and there is nobody else");

    let theirs = made.iter().find(|group| group.my_role == Role::Member).expect("a member of one").id;
    app.dialog(cx, Dialog::Group { id: Some(theirs) });
    app.click(cx, "Leave group…");
    app.press(cx, "enter");
    assert_eq!(groups(&app).len(), before + 1, "Enter goes back");
    app.click(cx, "Leave group…");
    app.click(cx, "Leave group");
    assert_eq!(groups(&app).len(), before);
}

#[gpui_kit::test]
async fn an_owner_hands_a_group_on_before_leaving_it(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let group = |app: &App| app.backend.groups().expect("groups").remove(0);
    let id = group(&app).id;
    app.dialog(cx, Dialog::Group { id: Some(id) });
    app.click(cx, "Leave group…");
    assert!(app.is_disabled(cx, "Leave group"), "not before there is another owner");
    app.click(cx, "Robin");
    assert!(!app.is_disabled(cx, "Leave group"), "with a successor it can be left");
    app.click(cx, "Back");
    assert_eq!(group(&app).my_role, Role::Owner, "nothing was handed over");
    app.click(cx, "Role of Alex: Member");
    app.click(cx, "Make owner…");
    app.press(cx, "enter");
    assert_eq!(group(&app).my_role, Role::Owner, "Enter goes back");
    app.click(cx, "Role of Alex: Member");
    app.click(cx, "Make owner…");
    app.click(cx, "Make owner");
    assert_eq!(group(&app).my_role, Role::Admin);
    assert!(!app.shows(cx, "Role of Alex: Owner"), "nobody changes the owner");
    app.click(cx, "Role of Robin: Publisher");
    assert!(!app.shows(cx, "Administrator, Can also invite people, remove them and change roles."));
    app.press(cx, "escape");
    app.click(cx, "Leave group…");
    app.click(cx, "Leave group");
    assert!(app.backend.groups().expect("groups").iter().all(|group| group.id != id));
}

#[gpui_kit::test]
async fn an_invitation_asks_for_a_role_only_in_a_group(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    app.dialog(cx, Dialog::Invite { group: None });
    assert!(!app.shows(cx, "Details: what they may do"), "friends have no roles");
    let crew = app.backend.groups().expect("groups").remove(0).id;
    app.dialog(cx, Dialog::Invite { group: Some(crew) });
    app.click(cx, "Details: what they may do");
    app.click(cx, "Publisher");
    app.click(cx, "Copy invitation");
    let copied = cx.read_from_clipboard().and_then(|item| item.text()).expect("copied");
    let info = app.backend.inspect_invitation(&copied).expect("an invitation");
    assert_eq!((info.role, info.group.as_deref()), (Role::Publisher, Some("Friday Crew")));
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
    for member in &groups[1].members {
        let role = format!("Role of {}: {}", member.name, words::role_name(member.role));
        assert!(!app.shows(cx, &role), "a member manages nobody");
    }
    app.dialog(cx, Dialog::Group { id: Some(mine) });
    app.click(cx, "Role of Alex: Member");
    app.click(cx, "Publisher, Can also offer versions.");
    assert_eq!(member(&app, "Alex"), Some(Role::Publisher));
    app.click(cx, "Role of Alex: Publisher");
    app.click(cx, "Remove from the group…");
    app.press(cx, "enter");
    assert!(member(&app, "Alex").is_some(), "Enter goes back");
    app.click(cx, "Role of Alex: Publisher");
    app.click(cx, "Remove from the group…");
    app.click(cx, "Remove from group");
    assert_eq!(member(&app, "Alex"), None);
}

#[gpui_kit::test]
async fn sharing_needs_people_and_consent(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    // Hollow Reach has not been shared before.
    let hollow = app.item_id(1);
    let toasts = app.toasts_from_before(cx);
    app.dialog(cx, Dialog::Share { item: hollow, with: Vec::new() });
    assert!(app.is_disabled(cx, "Share version"), "nobody chosen");
    app.click(cx, "Friday Crew (group)");
    assert!(app.is_disabled(cx, "Share version"), "no consent yet");
    // To the files that look private and back; from then on Enter means sharing.
    app.press(cx, "enter");
    app.press(cx, "enter");
    assert!(app.is_disabled(cx, "Share version"), "back in the form");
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
    app.dialog(cx, Dialog::Share { item: hollow, with: Vec::new() });
    assert!(!app.is_disabled(cx, "Share version"));
    app.press(cx, "escape");
    app.sharing_off(cx);
    app.dialog(cx, Dialog::Share { item: hollow, with: Vec::new() });
    assert!(!app.shows(cx, "Let them download from this PC"), "agreed to already; that it turns sharing on is said");
    app.click(cx, "Share version");
    assert!(app.backend.settings().expect("settings").sharing_enabled);
}

#[gpui_kit::test]
async fn private_looking_files_are_seen_without_scrolling(cx: &mut TestAppContext) {
    let app = open_sized(cx, DemoState::Full, 860.0, 560.0).await;
    app.dialog(cx, Dialog::Share { item: app.item_id(1), with: Vec::new() });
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
        app.dialog(cx, Dialog::Share { item: archive, with: Vec::new() });
        if !app.item(archive).shared_with.is_empty() {
            assert!(confirm);
        } else {
            app.click(cx, "Alex");
            app.click(cx, "Let them download from this PC");
        }
        if confirm {
            app.click(cx, "Use this date");
            // Rarely needed, so it waits in the details.
            app.click(cx, "Details");
            app.click(cx, "Early version");
        }
        app.click(cx, "Share version");
        app.finish_jobs(cx);
        assert_eq!(app.item(archive).shared_with.len(), 1);
    };
    let channel = |app: &App| app.item(archive).versions.into_iter().find(|v| v.is_current).and_then(|v| v.channel);
    share(cx, false);
    assert_eq!(known(&app), None, "the guess stays a guess");
    assert_eq!(channel(&app), Some(Channel::Stable));
    share(cx, true);
    assert_eq!(channel(&app), Some(Channel::Development));
    assert_eq!(known(&app), Some(guess.value));
}

#[gpui_kit::test]
async fn a_share_that_fails_keeps_the_form(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let hollow = app.item_id(1);
    app.dialog(cx, Dialog::Share { item: hollow, with: Vec::new() });
    app.click(cx, "Alex");
    app.click(cx, "Let them download from this PC");
    assert!(!app.tells_failure(cx));
    app.backend.set_mode(DemoState::Error);
    app.click(cx, "Share version");
    assert!(app.tells_failure(cx), "what went wrong is in the dialog");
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
    app.dialog(cx, Dialog::Share { item: meridian, with: Vec::new() });
    assert!(!app.shows(cx, "Friday Crew (group)"), "has access, so there is nothing to tick");
    assert!(app.shows(cx, "Already shared with Friday Crew and Robin"));
    assert!(!app.shows(cx, "Let them download from this PC"), "agreed to before");
    app.click(cx, "Alex");
    app.click(cx, "Share version");
    app.finish_jobs(cx);
    assert_eq!(app.item(meridian).shared_with.len(), before.len() + 1);
}

#[gpui_kit::test]
async fn enter_alone_does_not_share_private_looking_files(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let sharing = |app: &App| app.backend.jobs().expect("jobs").iter().any(|job| job.kind == JobKind::Share);
    // Shared before, so that nothing is missing and *Share version* can be pressed.
    app.dialog(cx, Dialog::Share { item: app.meridian(), with: Vec::new() });
    assert!(!app.is_disabled(cx, "Share version"));
    app.press(cx, "enter");
    assert!(app.shows(cx, "Files that look private") && !sharing(&app), "it leads to the files instead");
    app.press(cx, "enter");
    app.press(cx, "enter");
    assert!(sharing(&app), "and after that it shares");
}

#[gpui_kit::test]
async fn looking_at_the_files_keeps_what_was_typed(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let hollow = app.item_id(1);
    app.dialog(cx, Dialog::Share { item: hollow, with: Vec::new() });
    app.click(cx, "Alex");
    app.click(cx, "Let them download from this PC");
    app.click(cx, "Review files");
    assert!(app.shows(cx, "Files that look private"));
    app.click(cx, "Back to sharing");
    assert!(!app.is_disabled(cx, "Share version"), "still filled in");
    app.click(cx, "Review files");
    app.click(cx, "Open the Files tab");
    assert!(!app.has_dialog(cx));
    app.dialog(cx, Dialog::Share { item: hollow, with: Vec::new() });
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
    app.click(cx, "Details: more choices");
    app.click(cx, "Tell me when Alex shares a new version");
    app.click(cx, "Compare and continue");
    let item = app.item(offer.collection);
    assert_eq!(item.item.path, suggested);
    assert_eq!(item.following.map(|f| f.mode), Some(FollowMode::Notify));
}

#[gpui_kit::test]
async fn an_owner_may_choose_the_successor_while_leaving(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let id = app.backend.groups().expect("groups").remove(0).id;
    app.dialog(cx, Dialog::Group { id: Some(id) });
    app.click(cx, "Leave group…");
    app.click(cx, "Alex");
    app.press(cx, "enter");
    assert!(app.backend.groups().expect("groups").iter().any(|group| group.id == id), "Enter does not leave");
    app.click(cx, "Leave group…");
    app.click(cx, "Alex");
    app.click(cx, "Leave group");
    assert!(app.backend.groups().expect("groups").iter().all(|group| group.id != id));
}
