//! Two people, each at a window of their own over an engine of their own. They
//! meet on this computer only.

use gpui_kit::{ClipboardItem, TestAppContext};
use udm_api::{Audience, Channel, ItemStatus, LinkTarget, Presence, Role, Settings, ShareRequest, VersionEdit};
use udm_engine::testing::{TestEngine, assert_folder, wait_for};

use super::ends::{click_and_go, close, is_gone, start};
use super::*;
use crate::desktop::TrayEvent;
use crate::nav::SettingsSection;

/// An engine that others can reach, with the name they see. It waits for them as
/// long as the app does, so that a slow computer does not pass for a lost one.
fn person(name: &str) -> TestEngine {
    let test = TestEngine::with(|_| ());
    test.engine.set_display_name(name).expect("a name");
    test
}

/// Waits for something on the screen, also where the app itself waits a moment.
#[track_caller]
fn wait_to_see(app: &Real, cx: &mut TestAppContext, label: &str) {
    wait(app, cx, label, |app, cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        app.shows(cx, label)
    });
}

/// The invitation made in the open dialog, as it was copied.
fn invitation(app: &Real, cx: &mut TestAppContext) -> String {
    wait_for_button(app, cx, "Copy invitation");
    app.click(cx, "Copy invitation");
    wait_to_see(app, cx, "Copy again");
    let copied = cx.read_from_clipboard().and_then(|item| item.text()).expect("copied");
    app.click(cx, "Done");
    copied
}

/// Pastes the invitation, accepts it and waits until the window has gone.
#[track_caller]
fn accept(app: &Real, cx: &mut TestAppContext, text: &str) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
    app.dialog(cx, Dialog::AcceptInvitation { text: None });
    wait_for_button(app, cx, "Accept");
    app.click(cx, "Accept");
    wait(app, cx, "the connection", |app, cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        !app.has_dialog(cx)
    });
}

/// Ada invites Ben, who accepts.
fn befriend(ada: (&Real, &mut TestAppContext), ben: (&Real, &mut TestAppContext)) {
    ada.0.dialog(ada.1, Dialog::Invite { group: None });
    let text = invitation(ada.0, ada.1);
    accept(ben.0, ben.1, &text);
}

/// Offers the installed version to Ben, which gets a name on the way. Whether it
/// is `newer` than another one is only said if there is one, with a tick that is
/// off.
fn offer(app: &Real, cx: &mut TestAppContext, item: CollectionId, name: &str, newer: Option<(&str, bool)>) {
    app.go(cx, Place::Offer { item, build: None, to: None });
    wait_for_button(app, cx, "Offer to Ben");
    app.tab_to(cx, "Name");
    app.input(cx, name);
    match newer {
        Some((than, said)) => {
            let than = format!("Newer than {than}");
            wait_to_see(app, cx, &than);
            assert!(!app.is_checked(cx, &than), "nobody has said it yet");
            if said {
                app.click(cx, &than);
            }
        }
        None => assert!(!app.labels(cx).iter().any(|label| label.starts_with("Newer than"))),
    }
    app.click(cx, "Offer to Ben");
    wait_to_see(app, cx, "Offered to Ben");
}

#[gpui_kit::test]
async fn a_friend_gets_a_shared_folder_and_then_its_update(ada_cx: &mut TestAppContext, ben_cx: &mut TestAppContext) {
    let (ada, ben) = (person("Ada"), person("Ben"));
    let folder = ada.folder("Game", &v1());
    let id = ada.add(&folder);
    // New folders go where Ben has one.
    ben.add(&ben.folder("Tools", &Tree::new().file("tool.exe", random_bytes(8, 20_000))));
    let (hers, his) = (open(ada_cx, &ada).await, open(ben_cx, &ben).await);
    befriend((&hers, ada_cx), (&his, ben_cx));
    offer(&hers, ada_cx, id, "V1", None);

    wait_to_see(&his, ben_cx, "Get V1 from Ada");
    his.click(ben_cx, "Get V1 from Ada");
    let copy = ben.path("Game");
    wait_to_see(&his, ben_cx, &format!("Goes to {}", copy.display()));
    wait_for_button(&his, ben_cx, "Get V1");
    assert!(!copy.exists(), "nothing is made or downloaded before he agrees");
    his.click(ben_cx, "Get V1");
    wait_to_see(&his, ben_cx, "Offer V1 to a friend");
    assert_folder(&copy, &v1());
    wait_to_see(&hers, ada_cx, "Ben has V1");

    // What Ada changes reaches him once she offers it, and not before.
    ada.folder("Game", &v2());
    for gone in ["data/old.bin", "data/renamed-before.bin"] {
        std::fs::remove_file(folder.join(gone)).expect("removed");
    }
    ada.done(ada.engine.scan(id).expect("started"));
    offer(&hers, ada_cx, id, "V2", Some(("V1", false)));
    wait_for("the update", || matches!(ben.item(id).status, ItemStatus::OtherVersionAvailable { .. }).then_some(()));
    his.go(ben_cx, Place::Folder { id, tab: ItemTab::Versions });
    // Ada has not said that it is newer, so it is not called an update.
    wait_to_see(&his, ben_cx, "Get V2");
    assert!(his.shows(ben_cx, "Which one is newer is not known."));
    assert!(!his.shows(ben_cx, "Update to V2"));

    // Once she says so it is one.
    hers.click(ada_cx, "Take it back");
    wait_for_button(&hers, ada_cx, "Offer to Ben");
    hers.click(ada_cx, "Newer than V1");
    hers.click(ada_cx, "Offer to Ben");
    wait_to_see(&his, ben_cx, "Update to V2");
    assert!(!his.shows(ben_cx, "Which one is newer is not known."));
    assert!(his.shows(ben_cx, "Details of V1"), "what he has keeps its name, though nobody offers it any more");
    let versions = ben.engine.versions(id).expect("versions");
    let next = versions.iter().find(|version| !version.is_current).expect("V2");
    let order = crate::pages::item::order_words(next);
    assert_eq!(order.as_deref(), Some("Newer than the installed one, according to Ada"));
    his.click(ben_cx, "Update to V2");
    wait_for_button(&his, ben_cx, "Update");
    his.click(ben_cx, "Update");
    // The page itself says that it is done.
    wait_to_see(&his, ben_cx, "Offer V2 to a friend");
    assert_folder(&copy, &v2());
}

#[gpui_kit::test]
async fn what_is_no_longer_shared_is_no_longer_offered(ada_cx: &mut TestAppContext, ben_cx: &mut TestAppContext) {
    let (ada, ben) = (person("Ada"), person("Ben"));
    let id = ada.add(&ada.folder("Game", &v1()));
    let (hers, his) = (open(ada_cx, &ada).await, open(ben_cx, &ben).await);
    befriend((&hers, ada_cx), (&his, ben_cx));
    offer(&hers, ada_cx, id, "V1", None);
    wait_to_see(&his, ben_cx, "Get V1 from Ada");

    assert!(!hers.shows(ada_cx, "Ben, Online, not shared yet"));
    hers.click(ada_cx, "Take it back");
    wait(&his, ben_cx, "the offer to go", |app, cx| !app.shows(cx, "Get V1 from Ada"));

    wait_for_button(&hers, ada_cx, "Offer to Ben");

    // Blocked people stay in the list, with the way back.
    hers.go(ada_cx, Place::Home);
    hers.dialog(ada_cx, Dialog::Settings(SettingsSection::Friends));
    wait_for_button(&hers, ada_cx, "Invite someone…");
    hers.click(ada_cx, "More about Ben");
    hers.click(ada_cx, "Block Ben…");
    hers.click(ada_cx, "Block");
    wait_for_button(&hers, ada_cx, "Unblock Ben");
    wait_for("the end of the connection", || {
        (ben.engine.friends().expect("friends")[0].presence == Presence::Offline).then_some(())
    });
    hers.click(ada_cx, "Unblock Ben");
    wait(&hers, ada_cx, "Ben to be a friend again", |app, _| {
        app.backend.friends().expect("friends").iter().all(|friend| !friend.blocked)
    });
}

#[gpui_kit::test]
async fn a_group_changes_its_owner_before_the_first_one_leaves(
    ada_cx: &mut TestAppContext,
    ben_cx: &mut TestAppContext,
) {
    let (ada, ben) = (person("Ada"), person("Ben"));
    let (hers, his) = (open(ada_cx, &ada).await, open(ben_cx, &ben).await);
    hers.dialog(ada_cx, Dialog::Group { id: None });
    hers.input(ada_cx, "Crew");
    hers.click(ada_cx, "Create group");
    wait_for_button(&hers, ada_cx, "Invite people…");
    assert!(!hers.shows(ada_cx, "Leave group…"), "she is its owner and alone");
    hers.click(ada_cx, "Invite people…");
    wait_for_button(&hers, ada_cx, "Details: what they may do");
    hers.click(ada_cx, "Details: what they may do");
    hers.click(ada_cx, "Publisher");
    let text = invitation(&hers, ada_cx);
    accept(&his, ben_cx, &text);

    let group = ada.engine.groups().expect("groups")[0].id;
    hers.dialog(ada_cx, Dialog::Group { id: Some(group) });
    wait_to_see(&hers, ada_cx, "Role of Ben: Publisher");
    hers.click(ada_cx, "Leave group…");
    assert!(hers.is_disabled(ada_cx, "Leave group"), "a group needs an owner");
    hers.click(ada_cx, "Back");
    hers.click(ada_cx, "Role of Ben: Publisher");
    hers.click(ada_cx, "Make owner…");
    hers.click(ada_cx, "Make owner");
    wait_for("the new owner", || (ben.engine.groups().ok()?[0].my_role == Role::Owner).then_some(()));
    wait(&hers, ada_cx, "her new role", |app, cx| !app.shows(cx, "Role of Ben: Publisher"));
    hers.click(ada_cx, "Leave group…");
    hers.click(ada_cx, "Leave group");
    wait(&hers, ada_cx, "her to be out", |app, _| app.backend.groups().expect("groups").is_empty());
    wait_for("the others to hear", || (ben.engine.groups().ok()?[0].members.len() == 1).then_some(()));
    assert!(!hers.tells_failure(ada_cx) && !his.tells_failure(ben_cx));
}

/// Ben has a folder for what Ada shares, and nothing in it yet. What he gets
/// comes so slowly that it does not end within a test.
fn about_to_download(ada: &TestEngine, ben: &TestEngine) -> (UpdateSource, PathBuf) {
    let id = ada.add(&ada.folder("Game", &v1()));
    let invitation = ada.engine.create_invitation(None, Role::Member).expect("made");
    ben.done(ben.engine.accept_invitation(&invitation.text).expect("started"));
    let audience = vec![Audience::Friend { id: ben.engine.my_device().expect("read").id, name: String::new() }];
    let request = ShareRequest {
        item: id,
        audience,
        version: VersionEdit::default(),
        follows: Vec::new(),
        channel: Channel::Stable,
        allow_uploads: true,
    };
    ada.done(ada.engine.share(request).expect("started"));
    let offer = wait_for("the offer", || ben.engine.shared_items().expect("read").pop());
    let folder = ben.path("Copy");
    ben.engine.link_shared_item(id, LinkTarget::NewFolder(folder.clone())).expect("linked");
    let slow = Settings { download_limit: Some(4 << 10), ..ben.engine.settings().expect("read") };
    ben.engine.save_settings(slow).expect("saved");
    (UpdateSource::Version { item: id, build: offer.versions[0].build }, folder)
}

#[gpui_kit::test]
async fn closing_during_a_download_asks_first_and_leaves_no_half_of_it(cx: &mut TestAppContext) {
    for paused in [true, false] {
        let (ada, mut ben) = (person("Ada"), person("Ben"));
        let (source, folder) = about_to_download(&ada, &ben);
        let app = start(cx, &ben).await;
        app.dialog(cx, Dialog::Preview(source.clone()));
        wait_for_button(&app, cx, "Get it");
        app.click(cx, "Get it");
        let UpdateSource::Version { item: id, .. } = source else { unreachable!("made above") };
        app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
        wait_for_button(&app, cx, "Pause");
        if paused {
            app.click(cx, "Pause");
            wait_for_button(&app, cx, "Resume");
        }
        let active = app.backend.jobs().expect("jobs").iter().any(|job| job.state.is_active());
        assert!(active, "paused: {paused}");
        // To the tray without a word; only quitting asks, and comes up for it.
        assert!(!close(&app, cx));
        assert!(!app.shows(cx, "Quit UDM"), "going to the tray asks nothing");
        let shell = app.shell.clone();
        cx.update_window(app.window, |_, window, cx| {
            shell.update(cx, |shell, cx| shell.tray_event(TrayEvent::Quit, window, cx));
        })
        .expect("still open");
        cx.run_until_parked();
        assert!(!cx.read(|cx| app.shell.read(cx).is_hidden()), "paused: {paused}");
        assert!(app.shows(cx, "Quit UDM"), "paused: {paused}");
        let asked = Instant::now();
        click_and_go(&app, cx, "Quit UDM");
        assert!(is_gone(&app, cx), "paused: {paused}");
        // That would take three quarters of a minute.
        assert!(asked.elapsed() < Duration::from_secs(20), "nobody waits for the rest of the download");

        ben.reopen();
        assert!(ben.engine.interrupted_updates().expect("read").is_empty(), "nothing was replaced yet");
        assert!(!folder.exists() || Tree::read_from(&folder).0.is_empty(), "paused: {paused}");
    }
}
