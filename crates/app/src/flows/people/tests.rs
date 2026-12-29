//! Friends, groups and invitations: their menus, their dialogs and their list in the
//! settings, driven through the real shell as a person would.

use gpui_kit::{ClipboardItem, TestAppContext};
use udm_api::{Audience, Backend as _, Friend, OfferRequest, Role};

use super::{MenuItem, Whom, entries, what_removing_means, words};
use crate::cli::DemoState;
use crate::demo::DemoBackend;
use crate::nav::{Dialog, SettingsSection};
use crate::shell::Start;
use crate::store::People;
use crate::testing::App;

/// Tall, so that everything in a dialog can be clicked.
async fn open(cx: &mut TestAppContext, mode: DemoState) -> App {
    App::start(cx, mode, Start::default(), 1120.0, 1080.0).await
}

impl App {
    fn finish_jobs(&self, cx: &mut TestAppContext) {
        self.advance(cx, 30.0);
    }

    fn friends(&self) -> Vec<Friend> {
        self.backend.friends().expect("friends")
    }
}

fn names(items: &[MenuItem]) -> Vec<String> {
    let name = |item: &MenuItem| match item {
        MenuItem::Row(row) => row.name().to_string(),
        MenuItem::Line => "-".into(),
    };
    items.iter().map(name).collect()
}

#[test]
fn the_menu_has_what_makes_sense_for_whom_it_is() {
    let backend = DemoBackend::manual(DemoState::Full);
    let mut friend = backend.friends().expect("friends").into_iter().find(|friend| !friend.blocked).expect("one");
    friend.name = "Robin".into();
    let folder = (backend.library().expect("sample library")[0].id, "Project Meridian".to_string());
    let shared = entries(&Whom::Friend(friend.clone()), Some(&folder), Vec::new());
    assert_eq!(names(&shared), ["Stop sharing this folder…", "-", "Block Robin…", "Remove friend…"]);
    friend.blocked = true;
    assert_eq!(names(&entries(&Whom::Friend(friend), None, Vec::new())), ["Unblock Robin"]);

    let mut group = backend.groups().expect("groups").remove(0);
    group.my_role = udm_api::Role::Member;
    assert_eq!(names(&entries(&Whom::Group(group.clone()), None, Vec::new())), ["Who is in it…", "-", "Leave group…"]);
    group.my_role = udm_api::Role::Owner;
    assert_eq!(
        names(&entries(&Whom::Group(group.clone()), None, Vec::new())),
        ["Who is in it…", "Invite people…", "-", "Leave group…"]
    );
    // The owner of an empty group cannot hand it to anybody, and deletes it.
    group.members.retain(|member| member.is_me);
    assert_eq!(
        names(&entries(&Whom::Group(group), None, Vec::new())),
        ["Who is in it…", "Invite people…", "-", "Delete group…"]
    );
}

#[test]
fn removing_somebody_says_where_one_still_meets_them() {
    let backend = DemoBackend::manual(DemoState::Full);
    let groups = backend.groups().expect("groups");
    let member = groups[0].members.iter().find(|member| !member.is_me).expect("somebody").device;
    let people = People { groups, ..People::default() };
    let name = &people.groups[0].name;
    assert!(what_removing_means(&people, member).contains(&format!("You both stay in {name}")));
    assert!(!what_removing_means(&People::default(), member).contains("both stay in"));
}

#[gpui_kit::test]
async fn removing_and_blocking_a_friend_ask_first(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    app.dialog(cx, Dialog::Settings(SettingsSection::Friends));
    let before = app.friends().len();
    app.click(cx, "More about Alex");
    app.click(cx, "Remove friend…");
    // Cancel has the focus.
    app.press(cx, "enter");
    assert_eq!(app.friends().len(), before);
    app.click(cx, "More about Alex");
    app.click(cx, "Remove friend…");
    app.click(cx, "Remove friend");
    assert_eq!(app.friends().len(), before - 1);
    assert!(!app.shows(cx, "More about Alex"), "and the list is there again without them");
    assert!(app.shows(cx, "More about Sam"));

    let blocked = |app: &App| app.friends().iter().find(|f| f.name == "Sam").expect("Sam").blocked;
    app.click(cx, "More about Sam");
    app.click(cx, "Block Sam…");
    assert!(!blocked(&app), "asks first");
    app.click(cx, "Block");
    assert!(blocked(&app));
    app.click(cx, "Unblock Sam");
    assert!(!blocked(&app));
}

#[gpui_kit::test]
async fn a_friend_is_listed_with_what_was_only_offered_to_them(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    let library = app.backend.library().expect("library");
    let item = library.iter().find(|item| item.name == "Skyline Racers").expect("a sample folder").id;
    let versions = app.backend.versions(item).expect("versions");
    let build = versions.iter().find(|version| version.is_current).expect("one is installed").build;
    let alex = app.friends().into_iter().find(|friend| friend.name == "Alex").expect("Alex");
    let gets = |app: &App, cx: &mut TestAppContext| {
        app.dialog(cx, Dialog::Settings(SettingsSection::Friends));
        let is_named = app.labels(cx).iter().any(|label| label.starts_with("Alex") && label.contains("Skyline Racers"));
        app.press(cx, "escape");
        is_named
    };
    assert!(!gets(&app, cx));
    let audience = vec![Audience::Friend { id: alex.id, name: alex.name }];
    let request =
        OfferRequest { item, build, audience, invitation: None, follows: Vec::new(), text: None, allow_uploads: true };
    app.backend.offer(request).expect("offered");
    app.act(cx, |_, _| ());
    assert!(gets(&app, cx));
}

#[gpui_kit::test]
async fn the_keyboard_reaches_everybody_in_the_settings(cx: &mut TestAppContext) {
    let app = open(cx, DemoState::Full).await;
    app.dialog(cx, Dialog::Settings(SettingsSection::Friends));
    for label in ["More about Alex", "More about Friday Crew", "Invite someone…", "Paste invitation", "Unblock Priya"]
    {
        app.tab_to(cx, label);
    }
    app.press(cx, "enter");
    assert!(!app.friends().iter().any(|friend| friend.blocked));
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

    assert!(!app.shows(cx, "Leave group…"), "there is nobody to leave it to");
    app.click(cx, "Delete group…");
    app.press(cx, "enter");
    assert_eq!(groups(&app).len(), before + 1, "Enter goes back");
    app.click(cx, "Delete group…");
    app.click(cx, "Delete group");
    assert_eq!(groups(&app).len(), before, "with nobody else in it, leaving ends it");
    assert!(app.shows(cx, "The group was deleted"));
    app.dialog(cx, Dialog::Group { id: None });
    app.input(cx, "Book club");
    app.press(cx, "enter");
    let made = groups(&app);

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
