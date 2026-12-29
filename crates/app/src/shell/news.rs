//! What friends send by themselves: a toast, or a notification of Windows while
//! the window is not in view. Home and the page of the folder say it in any case.

use gpui_kit::{Context, SharedString, Window};
use udm_api::{BuildId, CollectionId, IncomingOffer, IncomingState, VersionLabel};

use super::Shell;
use super::tray::one_line;
use crate::desktop;
use crate::nav::Place;
use crate::ui;

/// A version of a folder and who has it to give.
type Told = (CollectionId, BuildId, String);

impl Shell {
    pub(super) fn offer_arrived(&mut self, offer: &IncomingOffer, window: &mut Window, cx: &mut Context<Self>) {
        let told: Told = (offer.item, offer.version.build, offer.from.name.clone());
        // Somebody one follows was told of with the version itself, a moment ago.
        if self.told.take() == Some(told) {
            return;
        }
        let title = format!("{} offers {}", offer.from.name, name_of(&offer.version.label()));
        self.tell_news(offer.item, title, &offer.name, window, cx);
    }

    /// Somebody one follows has a new version.
    pub(super) fn version_shared(
        &mut self,
        (item, folder): (CollectionId, &str),
        version: &VersionLabel,
        from: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offered = crate::app::store(cx).read(cx).people().incoming.iter().any(|offer| {
            let is_open = offer.state == IncomingState::Open;
            is_open && offer.item == item && offer.version.build == version.build && offer.from.name == from
        });
        if offered {
            return;
        }
        self.told = Some((item, version.build, from.to_string()));
        self.tell_news(item, format!("{from} shared {}", name_of(version)), folder, window, cx);
    }

    fn tell_news(
        &mut self,
        item: CollectionId,
        title: String,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = crate::app::store(cx);
        if store.read(cx).settings().ready().is_some_and(|settings| !settings.notify_versions) {
            return;
        }
        // The names were chosen by others.
        let (title, folder) = (one_line(&title), one_line(folder));
        let place = Place::Folder { id: item, tab: Default::default() };
        let is_away = self.is_hidden() || desktop::is_minimized(window);
        if (is_away || !window.is_window_active())
            && desktop::get(cx).tray.notify(&title, &format!("{folder}\nClick to open it."))
        {
            self.notice = Some(place);
            return;
        }
        self.announce(format!("{title}, {folder}"), cx);
        // The page itself shows it.
        if is_away || self.pages.folder() == Some(item) {
            return;
        }
        ui::toast_news(window, cx, SharedString::from(title), folder.into(), place);
    }
}

fn name_of(version: &VersionLabel) -> &str {
    version.title.as_deref().unwrap_or("a version without a name")
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use udm_api::Backend as _;

    use crate::cli::DemoState;
    use crate::desktop::TrayEvent;
    use crate::nav::{Dialog, ItemTab, Place};
    use crate::shell::Start;
    use crate::testing::App;

    /// Robin shares and offers something after a while, before other work ends.
    const UNTIL_THEN: f32 = 41.0;

    async fn app(cx: &mut TestAppContext) -> App {
        App::start(cx, DemoState::Full, Start::default(), 1120.0, 900.0).await
    }

    fn kit(app: &App) -> Place {
        let library = app.backend.library().expect("library");
        let id = library.iter().find(|item| item.name == "Brand Design Kit").expect("in the sample").id;
        Place::Folder { id, tab: ItemTab::Versions }
    }

    fn hide(app: &App, cx: &mut TestAppContext) {
        app.act(cx, |window, cx| app.shell.update(cx, |shell, cx| shell.hide(window, cx)));
        app.tray.notices.borrow_mut().clear();
    }

    fn click_notice(app: &App, cx: &mut TestAppContext) {
        app.act(cx, |window, cx| app.shell.update(cx, |shell, cx| shell.tray_event(TrayEvent::Notice, window, cx)));
    }

    /// The toasts, and what was said last.
    fn told(app: &App, cx: &mut TestAppContext) -> (usize, String) {
        (app.toasts(cx), cx.read(|cx| app.shell.read(cx).announcement().to_string()))
    }

    #[gpui_kit::test]
    async fn what_a_friend_offers_is_told_once_and_leads_to_the_folder(cx: &mut TestAppContext) {
        let app = app(cx).await;
        app.act(cx, |window, _| window.activate_window());
        app.advance(cx, UNTIL_THEN);
        let said = "Robin shared Spring refresh, Brand Design Kit".to_string();
        assert_eq!(told(&app, cx), (1, said), "once, although it was shared and offered");
        app.click(cx, "Open");
        assert_eq!(app.place(cx), kit(&app));
        assert!(app.tray.notices.borrow().is_empty());
    }

    #[gpui_kit::test]
    async fn the_page_of_the_folder_says_it_itself(cx: &mut TestAppContext) {
        let app = app(cx).await;
        app.act(cx, |window, _| window.activate_window());
        app.go(cx, kit(&app));
        app.advance(cx, UNTIL_THEN);
        assert_eq!(told(&app, cx).0, 0);
        assert!(app.shows(cx, "Update to Spring refresh"));
    }

    #[gpui_kit::test]
    async fn while_the_window_is_away_windows_tells_it(cx: &mut TestAppContext) {
        let app = app(cx).await;
        hide(&app, cx);
        app.advance(cx, UNTIL_THEN);
        let notices = app.tray.notices.borrow().clone();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert_eq!(notices[0].0, "Robin shared Spring refresh");
        assert_eq!(notices[0].1, "Brand Design Kit\nClick to open it.");
        click_notice(&app, cx);
        assert_eq!(app.place(cx), kit(&app));
        assert!(!cx.read(|cx| app.shell.read(cx).is_hidden()));
        // The next one is about the tray again.
        hide(&app, cx);
        click_notice(&app, cx);
        assert!(matches!(app.open_dialog(cx), Some(Dialog::Settings(_))));
    }

    #[gpui_kit::test]
    async fn nothing_is_told_to_who_does_not_want_to_know(cx: &mut TestAppContext) {
        let app = app(cx).await;
        let settings = app.backend.settings().expect("settings");
        app.backend.save_settings(udm_api::Settings { notify_versions: false, ..settings }).expect("saved");
        cx.run_until_parked();
        app.advance(cx, UNTIL_THEN);
        assert_eq!((told(&app, cx), app.tray.notices.borrow().len()), ((0, String::new()), 0));
    }
}
