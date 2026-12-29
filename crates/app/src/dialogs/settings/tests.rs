//! The settings, the cleanup dialog and the shortcuts, driven through
//! the real shell. The window is tall, so that little needs scrolling.

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AppContext as _, MouseButton, TestAppContext};
use udm_api::{
    AccentChoice, AppUpdateState, Backend, Channel, JobKind, RetentionPolicy, TextScale, ThemeChoice, WhenClosed,
    WhenMinimized,
};

use super::storage::StorageSettings;
use crate::cli::{DemoState, PageArg};
use crate::desktop::StartState;
use crate::nav::{Dialog, Place, SettingsSection};
use crate::shell::Start;
use crate::system::System;
use crate::testing::App;

async fn settings(cx: &mut TestAppContext, section: &str) -> App {
    let start = Start { page: Some(PageArg::Settings), tab: Some(section.into()), ..Start::default() };
    App::start(cx, DemoState::Full, start, 1120.0, 1080.0).await
}

#[gpui_kit::test]
async fn f1_and_the_settings_button_show_the_shortcuts(cx: &mut TestAppContext) {
    let app = settings(cx, "general").await;
    app.press(cx, "escape");
    app.press(cx, "f1");
    assert!(app.has_dialog(cx));
    assert!(app.shows(cx, "Add a folder: Ctrl+D"));
    app.press(cx, "escape");
    assert!(!app.has_dialog(cx));
    app.press(cx, "ctrl-,");
    app.click(cx, "About & updates");
    app.click(cx, "Show shortcuts");
    assert_eq!(app.open_dialog(cx), Some(Dialog::Shortcuts));
    app.press(cx, "escape");
    let about = Dialog::Settings(SettingsSection::About);
    assert_eq!(app.open_dialog(cx), Some(about), "back in the settings it was opened from");
    app.press(cx, "escape");
    assert!(!app.has_dialog(cx), "and then they are closed");
}

#[gpui_kit::test]
async fn the_settings_are_closed_by_a_click_beside_them_and_one_is_where_one_was(cx: &mut TestAppContext) {
    let app = App::start(cx, DemoState::Full, Start::default(), 1120.0, 740.0).await;
    let folder = Place::Folder { id: app.meridian(), tab: Default::default() };
    app.go(cx, folder.clone());
    for close in ["beside", "escape", "ctrl-,", "button"] {
        app.press(cx, "ctrl-,");
        assert!(matches!(app.open_dialog(cx), Some(Dialog::Settings(_))), "{close}");
        match close {
            "beside" => app.click_beside(cx),
            "button" => app.click(cx, "Close dialog"),
            key => app.press(cx, key),
        }
        assert!(!app.has_dialog(cx), "{close}");
        assert_eq!(app.place(cx), folder, "{close}");
    }
}

#[gpui_kit::test]
async fn a_value_typed_halfway_is_kept_when_the_settings_are_closed(cx: &mut TestAppContext) {
    for close in ["beside", "escape", "ctrl-,"] {
        let app = settings(cx, "friends").await;
        // Leaving a field is only noticed in the window that is in use.
        app.act(cx, |window, _| window.activate_window());
        app.scroll_down(cx, 2000.0);
        app.click(cx, "Download limit");
        app.act(cx, |window, cx| window.input("5", cx));
        match close {
            "beside" => app.click_beside(cx),
            key => app.press(cx, key),
        }
        assert!(!app.has_dialog(cx), "{close}");
        let limit = app.backend.settings().expect("settings").download_limit;
        assert_eq!(limit, Some(5 * 1024 * 1024), "{close}");
    }
}

#[gpui_kit::test]
async fn the_keys_go_through_the_sections(cx: &mut TestAppContext) {
    let app = settings(cx, "general").await;
    app.tab_to(cx, "General");
    app.press(cx, "down");
    assert!(app.has_focus(cx, "Storage") && app.shows(cx, "Free up space…"));
    app.press(cx, "end");
    assert!(app.has_focus(cx, "About & updates") && app.shows(cx, "Check now"));
    app.press(cx, "home");
    assert!(app.has_focus(cx, "General") && app.shows(cx, "Reduce motion"));
}

#[gpui_kit::test]
async fn shortcuts_never_throw_away_an_open_dialog(cx: &mut TestAppContext) {
    let app = App::start(cx, DemoState::Full, Start::default(), 1120.0, 740.0).await;
    app.press(cx, "ctrl-d");
    assert!(app.has_dialog(cx));
    for key in ["f1", "ctrl-n", "ctrl-o", "ctrl-f", "ctrl-w", "ctrl-,"] {
        app.press(cx, key);
        assert!(matches!(app.open_dialog(cx), Some(Dialog::AddFolder { .. })), "{key}");
        assert_eq!(app.place(cx), Place::Home, "{key}");
    }
}

#[gpui_kit::test]
async fn a_change_is_saved_at_once(cx: &mut TestAppContext) {
    let app = settings(cx, "general").await;
    app.click(cx, "Reduce motion");
    assert!(app.backend.settings().expect("settings").reduce_motion);
    app.click(cx, "Text size: Large");
    assert_eq!(app.backend.settings().expect("settings").text_scale, TextScale::Large);
    app.click(cx, "Theme: Light");
    assert_eq!(app.backend.settings().expect("settings").theme, ThemeChoice::Light);
}

#[gpui_kit::test]
async fn the_accent_is_chosen_stored_and_applied_at_once(cx: &mut TestAppContext) {
    let app = settings(cx, "general").await;
    let accent = |cx: &mut TestAppContext| cx.read(|cx| crate::theme::tokens(cx).accent);
    let stored = |app: &App| app.backend.settings().expect("settings").accent;
    assert_eq!(stored(&app), AccentChoice::Graphite);
    let graphite = accent(cx);
    app.click(cx, "Accent colour: Teal");
    assert_eq!(stored(&app), AccentChoice::Teal);
    assert_ne!(accent(cx), graphite);
    app.click(cx, "Accent colour: Graphite");
    assert_eq!(accent(cx), graphite);
    assert!(!app.shows(cx, "Accent colour: Like Windows"), "Windows has none here");
}

#[gpui_kit::test]
async fn sections_are_chosen_at_the_left_and_the_name_is_saved(cx: &mut TestAppContext) {
    let app = settings(cx, "general").await;
    // Home has a button of that name as well, behind the dialog; the section is
    // the one higher up.
    app.act(cx, |window, cx| {
        let entries = window.find_all_by_label("Friends");
        let entry = entries.iter().find(|entry| entry.bounds().top() < gpui_kit::px(900.0)).expect("a section");
        let at = entry.bounds().center();
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    });
    assert!(app.has_dialog(cx));
    app.act(cx, |window, _| window.activate_window());
    app.scroll_down(cx, 350.0);
    app.click(cx, "Your name");
    app.press(cx, "ctrl-a");
    app.act(cx, |window, cx| window.input("Kitchen PC", cx));
    app.press(cx, "enter");
    assert_eq!(app.backend.my_device().expect("device").display_name, "Kitchen PC");
    app.press(cx, "ctrl-a");
    app.press(cx, "backspace");
    app.press(cx, "enter");
    assert!(app.shows(cx, "Enter a name, so that friends know who you are."));
    assert_eq!(app.backend.my_device().expect("device").display_name, "Kitchen PC");
}

#[gpui_kit::test]
async fn a_change_that_cannot_be_saved_is_taken_back(cx: &mut TestAppContext) {
    let app = settings(cx, "general").await;
    app.backend.set_mode(DemoState::Error);
    app.click(cx, "Theme: Light");
    let toasts = cx.update_window(app.window, |_, window, cx| window.notifications(cx).len()).expect("open");
    assert_eq!(toasts, 1);
    let shown = cx.read(|cx| crate::app::store(cx).read(cx).settings().ready().map(|settings| settings.theme));
    app.backend.set_mode(DemoState::Full);
    assert_eq!(shown, Some(app.backend.settings().expect("settings").theme));
    assert_ne!(shown, Some(ThemeChoice::Light));
}

#[gpui_kit::test]
async fn the_app_is_checked_for_updates_and_updated(cx: &mut TestAppContext) {
    let app = settings(cx, "about").await;
    let jobs =
        |app: &App| app.backend.jobs().expect("jobs").iter().filter(|job| job.kind == JobKind::AppUpdate).count();
    app.scroll_down(cx, 2000.0);
    app.click(cx, "Check now");
    // The button waits for the first check.
    app.click(cx, "Check now");
    assert_eq!(jobs(&app), 1);
    app.advance(cx, 2.0);
    app.scroll_down(cx, 2000.0);
    app.click(cx, "Download and install");
    app.advance(cx, 6.0);
    assert!(!app.shows(cx, "Download and install"));
    let state = app.backend.app_update().expect("status").state;
    assert!(matches!(state, AppUpdateState::ReadyToInstall { .. }));
    // Closing only puts UDM into the tray, so quitting is offered here, and asks as
    // everywhere: the sample world is at work.
    app.click(cx, "Quit and install");
    assert!(app.shows(cx, "Quit UDM"));
}

/// The app looks for updates by itself, also just before somebody opens this.
#[gpui_kit::test]
async fn a_search_that_runs_already_is_not_called_a_download(cx: &mut TestAppContext) {
    // Nothing else is running that would show how far it is.
    let app = App::start(cx, DemoState::Calm, Start::default(), 1120.0, 1080.0).await;
    app.backend.check_for_app_update().expect("started");
    app.advance(cx, 0.5);
    app.dialog(cx, Dialog::Settings(SettingsSection::About));
    assert!(app.is_disabled(cx, "Check now"), "it is being done");
    assert!(!app.shows(cx, "The update of UDM"));
    app.advance(cx, 2.0);
    app.press(cx, "escape");
    app.backend.install_app_update().expect("started");
    app.advance(cx, 0.5);
    app.dialog(cx, Dialog::Settings(SettingsSection::About));
    assert!(app.shows(cx, "The update of UDM"));
}

#[gpui_kit::test]
async fn an_app_update_that_fails_says_so_in_its_place(cx: &mut TestAppContext) {
    let app = settings(cx, "about").await;
    app.scroll_down(cx, 2000.0);
    app.backend.set_mode(DemoState::Error);
    app.click(cx, "Check now");
    app.backend.set_mode(DemoState::Full);
    app.scroll_down(cx, 2000.0);
    app.click(cx, "Try again");
    app.advance(cx, 2.0);
    assert!(app.shows(cx, "Download and install"));
    assert!(!app.shows(cx, "Try again"));
}

#[gpui_kit::test]
async fn a_speed_limit_is_checked_before_it_is_saved(cx: &mut TestAppContext) {
    let app = settings(cx, "friends").await;
    let limit = |app: &App| app.backend.settings().expect("settings").upload_limit;
    app.scroll_down(cx, 2000.0);
    app.click(cx, "Upload limit");
    app.act(cx, |window, cx| window.input("abc", cx));
    app.press(cx, "enter");
    assert!(app.shows(cx, "Enter a number, or leave it empty for no limit."));
    assert_eq!(limit(&app), None);
    for _ in 0..3 {
        app.press(cx, "backspace");
    }
    app.act(cx, |window, cx| window.input("2", cx));
    app.press(cx, "enter");
    assert!(!app.shows(cx, "Enter a number, or leave it empty for no limit."));
    assert_eq!(limit(&app), Some(2 * 1024 * 1024));
    app.click(cx, "Upload unit: KB/s");
    assert_eq!(limit(&app), Some(2 * 1024 * 1024), "2 KB/s is too low, so the old value stays");
    assert!(app.shows(cx, "Use at least 10 KB/s, or leave it empty for no limit."));
}

#[gpui_kit::test]
async fn leaving_a_field_saves_it(cx: &mut TestAppContext) {
    let app = settings(cx, "friends").await;
    // Leaving a field is only noticed in the window that is in use.
    app.act(cx, |window, _| window.activate_window());
    app.scroll_down(cx, 2000.0);
    app.click(cx, "Download limit");
    app.act(cx, |window, cx| window.input("5", cx));
    app.press(cx, "tab");
    assert_eq!(app.backend.settings().expect("settings").download_limit, Some(5 * 1024 * 1024));
}

#[gpui_kit::test]
async fn how_versions_are_kept_is_chosen_and_checked(cx: &mut TestAppContext) {
    let app = settings(cx, "general").await;
    let policy = |app: &App| app.backend.settings().expect("settings").default_retention;
    let choose = |app: &App, cx: &mut TestAppContext, name: &str| {
        let (now, _) = crate::pages::retention::retention_words(policy(app));
        app.click(cx, &format!("Keep previous versions: {now}"));
        app.click(cx, name);
    };
    choose(&app, cx, "The last 3");
    assert_eq!(policy(&app), RetentionPolicy::KeepLast(3));
    app.click(cx, "Versions to keep: 5");
    assert_eq!(policy(&app), RetentionPolicy::KeepLast(5));

    choose(&app, cx, "Up to 20 GB");
    let problem = "Enter a whole number of GB, at least 1.";
    app.click(cx, "Space limit in GB");
    app.press(cx, "ctrl-a");
    app.act(cx, |window, cx| window.input("0", cx));
    app.press(cx, "enter");
    assert!(app.shows(cx, problem));
    assert_eq!(policy(&app), RetentionPolicy::Budget { max_bytes: 20 << 30 });
    app.press(cx, "ctrl-a");
    app.act(cx, |window, cx| window.input("35", cx));
    assert!(!app.shows(cx, problem), "typing again takes the message away");
    app.press(cx, "enter");
    assert_eq!(policy(&app), RetentionPolicy::Budget { max_bytes: 35 << 30 });
}

#[gpui_kit::test]
async fn kept_versions_are_never_stored_inside_a_library_folder(cx: &mut TestAppContext) {
    let app = settings(cx, "storage").await;
    let inside = app.backend.library().expect("library")[0].path.join("History");
    let page = app.act(cx, |window, cx| cx.new(|cx| StorageSettings::new(window, cx)));
    let place = |app: &App| app.backend.settings().expect("settings").history_folder;
    let before = place(&app);
    app.act(cx, |_, cx| page.update(cx, |page, cx| page.set_history(inside, cx)));
    assert_eq!(place(&app), before);
    app.act(cx, |_, cx| page.update(cx, |page, cx| page.set_history("E:/UDM history".into(), cx)));
    assert_eq!(place(&app), Some("E:/UDM history".into()));
}

#[gpui_kit::test]
async fn freeing_space_lists_what_goes_and_never_happens_on_enter(cx: &mut TestAppContext) {
    let app = settings(cx, "storage").await;
    let storage = Some(Dialog::Settings(SettingsSection::Storage));
    assert_eq!(app.open_dialog(cx), storage);
    let cleaning = |app: &App| app.backend.jobs().expect("jobs").iter().any(|job| job.kind == JobKind::CleanUp);
    app.click(cx, "Free up space…");
    assert!(app.shows(cx, "Versions that will be removed: 1"));
    // Cancel has the focus.
    app.press(cx, "enter");
    assert!(!cleaning(&app));
    assert_eq!(app.open_dialog(cx), storage);

    app.click(cx, "Free up space…");
    let freed = app.backend.preview_cleanup(None).expect("preview").freed_bytes;
    app.click(cx, &format!("Free up {}", udm_api::format::bytes(freed)));
    assert!(cleaning(&app));
    assert_eq!(app.open_dialog(cx), storage);
    app.advance(cx, 5.0);
    assert_eq!(app.backend.preview_cleanup(None).expect("preview").freed_bytes, 0);
}

#[gpui_kit::test]
async fn freeing_space_that_fails_keeps_the_dialog_and_says_why(cx: &mut TestAppContext) {
    let app = settings(cx, "storage").await;
    let freed = app.backend.preview_cleanup(None).expect("preview").freed_bytes;
    app.click(cx, "Free up space…");
    app.backend.set_mode(DemoState::Error);
    app.click(cx, &format!("Free up {}", udm_api::format::bytes(freed)));
    assert!(matches!(app.open_dialog(cx), Some(Dialog::Cleanup { .. })));
    let toasts = cx.update_window(app.window, |_, window, cx| window.notifications(cx).len()).expect("open");
    assert_eq!(toasts, 0, "the reason belongs into the dialog");
}

#[gpui_kit::test]
async fn the_accent_like_windows_is_named_and_follows_windows(cx: &mut TestAppContext) {
    let app = settings(cx, "general").await;
    let red = [[0xfb, 0x9d, 0x8b], [0xf4, 0x67, 0x62], [0; 3], [0; 3], [0xd2, 0x0e, 0x1e], [0; 3], [0; 3]];
    let accent = |cx: &mut TestAppContext| cx.read(|cx| crate::theme::tokens(cx).accent);
    let windows = |cx: &mut TestAppContext, ramp| {
        let system = System { accent: Some(ramp), reduce_motion: true };
        app.act(cx, |window, cx| {
            crate::theme::set_system(system, cx);
            app.shell.update(cx, |shell, cx| shell.apply_appearance(window, cx));
        });
    };
    app.click(cx, "Theme: Light");
    windows(cx, red);
    app.click(cx, "Accent colour: Like Windows");
    assert_eq!(app.backend.settings().expect("settings").accent, AccentChoice::Windows);
    let before = accent(cx);
    let mut blue = red;
    blue[4] = [0x00, 0x67, 0xc0];
    windows(cx, blue);
    assert_ne!(accent(cx), before, "the new colour of Windows is taken at once");
}

#[gpui_kit::test]
async fn closing_minimising_and_starting_with_windows_are_set(cx: &mut TestAppContext) {
    let app = settings(cx, "general").await;
    app.scroll_down(cx, 2000.0);
    app.click(cx, "When I close the window: Quit UDM");
    app.click(cx, "When I minimise the window: To the tray");
    let saved = app.backend.settings().expect("settings");
    assert_eq!((saved.when_closed, saved.when_minimized), (WhenClosed::Quit, WhenMinimized::Tray));
    let autostart = cx.read(|cx| crate::desktop::get(cx).autostart).expect("a stand-in");
    app.click(cx, "Start with Windows");
    assert_eq!(autostart.state().expect("read"), StartState::On);
    app.click(cx, "Start with Windows");
    assert_eq!(autostart.state().expect("read"), StartState::Off);
}

#[gpui_kit::test]
async fn without_a_tray_the_setting_says_that_closing_quits(cx: &mut TestAppContext) {
    let app = App::start(cx, DemoState::Full, Start::default(), 1120.0, 1080.0).await;
    app.tray.gone.set(true);
    app.press(cx, "ctrl-,");
    assert!(!app.shows(cx, "When I close the window: Quit UDM"), "nothing to choose");
    assert!(!app.shows(cx, "When I minimise the window: To the tray"));
}

#[gpui_kit::test]
async fn what_is_opened_from_the_settings_leads_back_to_them(cx: &mut TestAppContext) {
    let app = settings(cx, "friends").await;
    let friends = Some(Dialog::Settings(SettingsSection::Friends));
    app.click(cx, "Invite someone…");
    assert_eq!(app.open_dialog(cx), Some(Dialog::Invite { group: None }));
    app.press(cx, "escape");
    assert_eq!(app.open_dialog(cx), friends);
    // A question as well.
    app.click(cx, "More about Alex");
    app.click(cx, "Remove friend…");
    assert!(app.shows(cx, "Cancel"));
    app.press(cx, "escape");
    assert_eq!(app.open_dialog(cx), friends);
}

#[gpui_kit::test]
async fn friends_are_a_section_only_while_sharing_is_on(cx: &mut TestAppContext) {
    let app = settings(cx, "general").await;
    let below_storage = |app: &App, cx: &mut TestAppContext| {
        app.click(cx, "Storage");
        app.tab_to(cx, "Storage");
        app.press(cx, "down");
        let found = (app.shows(cx, "Invite someone…"), app.shows(cx, "Block size: 64 KB (recommended)"));
        app.click(cx, "General");
        found
    };
    assert!(below_storage(&app, cx).0);
    app.click(cx, "Sharing");
    assert!(!app.backend.settings().expect("settings").sharing_enabled);
    assert!(!below_storage(&app, cx).0);
}

#[gpui_kit::test]
async fn early_versions_are_one_switch(cx: &mut TestAppContext) {
    let app = settings(cx, "about").await;
    let channel = |app: &App| app.backend.settings().expect("settings").app_channel;
    assert_eq!(channel(&app), None, "as the running version has it, until somebody chooses");
    let early = app.backend.app_update().expect("status").early;
    let (first, then) =
        if early { (Channel::Stable, Channel::Development) } else { (Channel::Development, Channel::Stable) };
    app.click(cx, "Get early versions");
    assert_eq!(channel(&app), Some(first));
    app.click(cx, "Get early versions");
    assert_eq!(channel(&app), Some(then));
}

#[gpui_kit::test]
async fn patches_go_next_to_the_folder_again_on_request(cx: &mut TestAppContext) {
    let app = settings(cx, "general").await;
    let mut saved = app.backend.settings().expect("settings");
    saved.patch_folder = Some("E:/Patches".into());
    app.act(cx, |_, cx| {
        crate::app::store(cx).update(cx, |store, cx| store.change_settings(|s| *s = saved.clone(), cx));
    });
    app.click(cx, "Patches are saved in: E:/Patches");
    app.click(cx, "Next to the folder");
    assert_eq!(app.backend.settings().expect("settings").patch_folder, None);
}

#[gpui_kit::test]
async fn friends_that_cannot_be_read_are_not_called_nobody(cx: &mut TestAppContext) {
    let app = App::start(cx, DemoState::Error, Start::default(), 1120.0, 1080.0).await;
    app.dialog(cx, Dialog::Settings(SettingsSection::Friends));
    assert!(app.tells_failure(cx), "it says that they could not be read");
    assert!(!app.shows(cx, "Invite someone…"), "nothing is offered for a list that is not known");
    app.backend.set_mode(DemoState::Full);
    app.click(cx, "Try again");
    assert!(!app.tells_failure(cx));
    assert!(app.shows(cx, "Invite someone…"));
}
