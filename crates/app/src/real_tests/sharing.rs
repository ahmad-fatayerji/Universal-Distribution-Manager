//! Two people, each at a window of their own over an engine of their own. They
//! meet on this computer only.

use gpui_kit::{ClipboardItem, TestAppContext};
use udm_api::{Audience, Channel, ItemStatus, LinkTarget, Presence, Role, Settings, ShareRequest, VersionEdit};
use udm_engine::testing::{TestEngine, assert_folder, wait_for};

use super::ends::{click_and_go, close, is_gone, start};
use super::*;
use crate::desktop::TrayEvent;
use crate::nav::Panel;

/// An engine that others can reach, with the name they see.
fn person(name: &str) -> TestEngine {
    let test = TestEngine::with(|config| {
        let network = config.network.as_mut().expect("tests set their own network");
        network.connect_timeout = Duration::from_secs(2);
        network.request_timeout = Duration::from_secs(10);
        network.stall_timeout = Duration::from_secs(3);
    });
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

/// The text of an invitation made in the open dialog.
fn invitation(app: &Real, cx: &mut TestAppContext) -> String {
    wait_for_button(app, cx, "Create invitation");
    app.click(cx, "Create invitation");
    wait_for_button(app, cx, "Copy invitation");
    app.click(cx, "Copy invitation");
    let copied = cx.read_from_clipboard().and_then(|item| item.text()).expect("copied");
    app.click(cx, "Done");
    copied
}

/// Pastes the invitation, accepts it and waits for the end that says `accepted`.
#[track_caller]
fn accept(app: &Real, cx: &mut TestAppContext, text: &str, accepted: &str) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
    app.dialog(cx, Dialog::AcceptInvitation { text: None });
    app.click(cx, "Paste");
    wait_for_button(app, cx, "Accept invitation");
    app.click(cx, "Accept invitation");
    wait_to_see(app, cx, accepted);
    app.click(cx, "Done");
}

/// Ada invites Ben, who accepts.
fn befriend(ada: (&Real, &mut TestAppContext), ben: (&Real, &mut TestAppContext)) {
    ada.0.dialog(ada.1, Dialog::Invite { group: None });
    let text = invitation(ada.0, ada.1);
    let accepted = "Accepted. You and Ada are now friends. What Ada shares appears under Shared with you.";
    accept(ben.0, ben.1, &text, accepted);
}

/// Shares the folder with Ben for the first time, or once more.
fn share(app: &Real, cx: &mut TestAppContext, item: CollectionId, name: &str, first: bool) {
    app.dialog(cx, Dialog::Share { item, with: Vec::new() });
    wait_for_button(app, cx, "Version name");
    if first {
        app.click(cx, "Ben");
        app.click(cx, "Let them download from this PC");
    } else {
        assert!(app.shows(cx, "Already shared with Ben"));
        app.click(cx, "Details");
        app.click(cx, "This version follows V1");
    }
    app.tab_to(cx, "Version name");
    app.input(cx, name);
    wait_for_button(app, cx, "Share version");
    app.click(cx, "Share version");
    wait_to_see(app, cx, "Ben can now get it while this app is open");
    app.press(cx, "escape");
}

#[gpui_kit::test]
async fn a_friend_gets_a_shared_folder_and_then_its_update(ada_cx: &mut TestAppContext, ben_cx: &mut TestAppContext) {
    let (ada, ben) = (person("Ada"), person("Ben"));
    let folder = ada.folder("Game", &v1());
    let id = ada.add(&folder);
    let (hers, his) = (open(ada_cx, &ada).await, open(ben_cx, &ben).await);
    befriend((&hers, ada_cx), (&his, ben_cx));
    hers.panel(ada_cx, Panel::People);
    wait_to_see(&hers, ada_cx, "Ben, Online");
    share(&hers, ada_cx, id, "V1", true);
    wait_to_see(&hers, ada_cx, "Ben, Online, Gets Game from you");

    his.panel(ben_cx, Panel::People);
    wait_to_see(&his, ben_cx, "Get this folder: Game");
    his.click(ben_cx, "Get this folder: Game");
    let copy = ben.path("Copy");
    his.input(ben_cx, &copy.display().to_string());
    wait(&his, ben_cx, "the way on", |app, cx| {
        cx.executor().advance_clock(Duration::from_millis(300));
        app.find(cx, "Compare and continue").is_some_and(|button| button.disabled() != Some(true))
    });
    his.click(ben_cx, "Compare and continue");
    wait_for_button(&his, ben_cx, "Get it");
    assert!(!copy.join("game.exe").exists(), "nothing is downloaded before he agrees");
    his.click(ben_cx, "Get it");
    wait_to_see(&his, ben_cx, "Game is now V1");
    assert_folder(&copy, &v1());

    // What Ada changes reaches him once she shares it, and not before.
    ada.folder("Game", &v2());
    for gone in ["data/old.bin", "data/renamed-before.bin"] {
        std::fs::remove_file(folder.join(gone)).expect("removed");
    }
    ada.done(ada.engine.scan(id).expect("started"));
    share(&hers, ada_cx, id, "V2", false);
    wait_for("the update", || matches!(ben.item(id).status, ItemStatus::OtherVersionAvailable { .. }).then_some(()));
    his.go(ben_cx, Place::Folder { id, tab: ItemTab::Versions });
    wait_to_see(&his, ben_cx, "Get V2");
    his.click(ben_cx, "Get V2");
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
    share(&hers, ada_cx, id, "V1", true);
    his.panel(ben_cx, Panel::People);
    wait_to_see(&his, ben_cx, "Get this folder: Game");

    hers.go(ada_cx, Place::Folder { id, tab: ItemTab::Files });
    hers.panel(ada_cx, Panel::People);
    wait_to_see(&hers, ada_cx, "More actions: Game");
    hers.click(ada_cx, "More actions: Game");
    hers.click(ada_cx, "Stop sharing with Ben…");
    hers.click(ada_cx, "Stop sharing");
    wait(&his, ben_cx, "the offer to go", |app, cx| !app.shows(cx, "Get this folder: Game"));
    wait(&hers, ada_cx, "the menu to go", |app, cx| !app.shows(cx, "More actions: Game"));

    // Blocked people stay in the list, with the way back.
    hers.click(ada_cx, "More actions: Ben");
    hers.click(ada_cx, "Block…");
    hers.click(ada_cx, "Block");
    wait_to_see(&hers, ada_cx, "Ben, Blocked");
    wait_for("the end of the connection", || {
        (ben.engine.friends().expect("friends")[0].presence == Presence::Offline).then_some(())
    });
    hers.click(ada_cx, "More actions: Ben");
    assert!(!hers.shows(ada_cx, "Remove friend…"), "or nobody could unblock him");
    hers.click(ada_cx, "Unblock");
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
    wait_for_button(&hers, ada_cx, "Invite someone…");
    assert!(!hers.shows(ada_cx, "Leave group…"), "she is its owner and alone");
    hers.click(ada_cx, "Invite someone…");
    wait_for_button(&hers, ada_cx, "Details: what they may do");
    hers.click(ada_cx, "Details: what they may do");
    hers.click(ada_cx, "Publisher");
    let text = invitation(&hers, ada_cx);
    let accepted = "Accepted. You joined Crew. What Ada and the others share appears under Shared with you.";
    accept(&his, ben_cx, &text, accepted);

    let group = ada.engine.groups().expect("groups")[0].id;
    hers.dialog(ada_cx, Dialog::Group { id: Some(group) });
    wait_to_see(&hers, ada_cx, "Role of Ben: Publisher");
    hers.click(ada_cx, "Leave group…");
    assert!(!hers.shows(ada_cx, "Leave group"), "a group needs an owner");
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
        assert!(asked.elapsed() < Duration::from_secs(5), "nobody waits for the rest of the download");

        ben.reopen();
        assert!(ben.engine.interrupted_updates().expect("read").is_empty(), "nothing was replaced yet");
        assert!(!folder.exists() || Tree::read_from(&folder).0.is_empty(), "paused: {paused}");
    }
}
