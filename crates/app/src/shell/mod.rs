//! The window: title bar, sidebar, the current page with its way back, global
//! shortcuts, the one dialog, and what gets announced.

mod drop_hint;
mod sidebar;
mod start;
mod startup;

use std::path::Path;

use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::{TitleBar, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{JobInfo, JobState, Settings, TextScale, ThemeChoice};

pub use start::{DIALOG_NAMES, Start};
pub use startup::{Ready, StartupScreen};

use crate::instance::Request;
use crate::nav::{self, Destination, Dialog, ItemTab, Page};
use crate::pages::library::LibraryPage;
use crate::store::{AppStore, StoreEvent};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui;

pub struct Shell {
    focus: FocusHandle,
    /// The page region. It gets the focus when a page opens, so that Tab goes to
    /// the page's first control rather than through the sidebar again.
    page_focus: FocusHandle,
    page: Page,
    view: AnyView,
    /// Pages to return to. Their views are kept, and with them their scroll
    /// positions.
    back: Vec<(Page, AnyView)>,
    library: Entity<LibraryPage>,
    /// What the sidebar counts next to Transfers.
    transfers: usize,
    /// Command line choices, until the settings are changed.
    theme_override: Option<ThemeChoice>,
    scale_override: Option<TextScale>,
    applied: Option<Settings>,
    /// What the title bar says beside the app's name.
    is_sample: bool,
    /// The dialog that was opened last, which may be closed by now.
    dialog: Option<Dialog>,
    /// The latest news for screen readers.
    announcement: SharedString,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(start: Start, window: &mut Window, cx: &mut Context<Self>) -> Self {
        nav::register(cx.weak_entity(), cx);
        let store = crate::app::store(cx);
        let library = cx.new(|cx| LibraryPage::new(window, cx));
        library.update(cx, |library, cx| library.focus(window, cx));
        let _subscriptions = vec![
            cx.subscribe_in(&store, window, Self::on_store),
            cx.observe_window_appearance(window, |shell, window, cx| shell.apply_appearance(window, cx)),
            cx.on_focus_lost(window, |shell, window, cx| {
                if !window.has_active_dialog(cx) {
                    shell.focus_page(window, cx);
                }
            }),
        ];
        let mut shell = Self {
            focus: cx.focus_handle(),
            page_focus: cx.focus_handle(),
            page: Page::Library,
            view: library.clone().into(),
            back: Vec::new(),
            library,
            transfers: 0,
            theme_override: start.theme,
            scale_override: start.text_scale,
            applied: None,
            is_sample: start.is_sample,
            dialog: None,
            announcement: SharedString::default(),
            _subscriptions,
        };
        shell.apply_appearance(window, cx);
        start.run(window, cx);
        shell
    }

    #[cfg(test)]
    pub fn page(&self) -> Page {
        self.page
    }

    #[cfg(test)]
    pub fn library(&self) -> &Entity<LibraryPage> {
        &self.library
    }

    #[cfg(test)]
    pub fn dialog(&self) -> Option<&Dialog> {
        self.dialog.as_ref()
    }

    #[cfg(test)]
    pub fn announcement(&self) -> &str {
        &self.announcement
    }

    /// The only way to change the page. Sidebar destinations start afresh; detail
    /// pages remember where they came from.
    pub fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        window.close_all_dialogs(cx);
        if page == self.page {
            return;
        }
        // Another tab of what is already open is not a new place to return from.
        if crate::pages::show_tab(&self.view, page, window, cx) {
            self.page = page;
            return;
        }
        let view = match page {
            Page::Library => self.library.clone().into(),
            _ => crate::pages::build(page, window, cx),
        };
        let previous = (self.page, std::mem::replace(&mut self.view, view));
        match page {
            Page::Item { .. } => self.back.push(previous),
            _ => self.back.clear(),
        }
        self.arrive(page, window, cx);
    }

    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((page, view)) = self.back.pop() {
            window.close_all_dialogs(cx);
            self.view = view;
            self.arrive(page, window, cx);
        }
    }

    fn arrive(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        self.focus_page(window, cx);
        cx.notify();
    }

    fn focus_page(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page {
            // Where the arrow keys work at once.
            Page::Library => self.library.update(cx, |library, cx| library.focus(window, cx)),
            _ => self.page_focus.focus(window, cx),
        }
    }

    /// Dialogs never stack: the new one replaces any open one.
    pub fn open_dialog(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        window.close_all_dialogs(cx);
        self.dialog = Some(dialog.clone());
        crate::dialogs::open(dialog, window, cx);
    }

    fn on_store(&mut self, store: &Entity<AppStore>, event: &StoreEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            StoreEvent::Settings => self.apply_appearance(window, cx),
            StoreEvent::SettingsNotSaved(failure) => ui::toast_failure(window, cx, failure),
            StoreEvent::Jobs => {
                let transfers = store.read(cx).active_transfers();
                if transfers != self.transfers {
                    self.transfers = transfers;
                    cx.notify();
                }
            }
            StoreEvent::JobFinished(job) => {
                // Whoever shows the job already says how it ended.
                let on_screen =
                    store.read(cx).is_watched(job.id) || (self.page == Page::Transfers && job.kind.is_transfer());
                self.report(job, !on_screen, window, cx);
            }
            StoreEvent::VersionOffered { collection, name, version, from } => {
                let wanted = store.read(cx).settings().ready().is_none_or(|settings| settings.notify_versions);
                if wanted {
                    let what = version.title.as_deref().unwrap_or("a version without a name");
                    let text = format!("{from} shared {what} of {name}");
                    self.announce(text.clone(), cx);
                    ui::toast_news(window, cx, text, Page::Item { id: *collection, tab: ItemTab::Overview });
                }
            }
            _ => {}
        }
    }

    fn report(&mut self, job: &JobInfo, toast: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let JobState::Failed(failure) = &job.state {
            self.announce(format!("{} failed. {}", ui::job_title(job), failure.title), cx);
            // Previews are answered in their own dialog.
            if toast && job.kind != udm_api::JobKind::Preview {
                ui::toast_failure(window, cx, failure);
            }
        } else if let Some((news, good)) = ui::finished_news(job) {
            self.announce(news.clone(), cx);
            match (toast, good) {
                (true, true) => ui::toast(window, cx, news),
                (true, false) => ui::toast_warning(window, cx, news),
                _ => {}
            }
        }
    }

    fn announce(&mut self, text: String, cx: &mut Context<Self>) {
        self.announcement = text.into();
        cx.notify();
    }

    fn apply_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let loaded = store.read(cx).settings().ready().cloned();
        // Once the user changes the settings, the command line no longer wins.
        if let (Some(previous), Some(now)) = (&self.applied, &loaded) {
            if previous.theme != now.theme {
                self.theme_override = None;
            }
            if previous.text_scale != now.text_scale {
                self.scale_override = None;
            }
        }
        let mut settings = loaded.clone().unwrap_or_default();
        self.applied = loaded;
        settings.theme = self.theme_override.unwrap_or(settings.theme);
        settings.text_scale = self.scale_override.unwrap_or(settings.text_scale);
        crate::theme::apply(&settings, Some(window), cx);
    }

    fn drop_paths(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = paths.paths().first() else { return };
        if paths.paths().len() > 1 {
            ui::toast_info(window, cx, "One at a time: only the first one was opened.");
        }
        self.open_path(path, window, cx);
    }

    /// A file or folder from the command line, a drop or another start. It only
    /// ever opens the dialog that shows it first; nothing is installed here.
    pub fn open_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        // A relative path means relative to where this process was started.
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        // What somebody is filling in is theirs to give up.
        let typing = window.has_active_dialog(cx) && self.dialog.as_ref().is_some_and(Dialog::is_form);
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned());
        let dialog = nav::dialog_for_path(path);
        match name {
            Some(name) if typing => ui::toast_open(window, cx, format!("{name} is waiting. Open it now?"), dialog),
            _ => self.open_dialog(dialog, window, cx),
        }
    }

    /// Another start of the app: comes to the front and opens what it was given.
    pub fn receive(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        window.activate_window();
        match request {
            Request::Show => {}
            Request::Open(path) => self.open_path(&path, window, cx),
            Request::Unknown => {
                let text = "That could not be opened. UDM opens folders, patches, add-ons and file lists.";
                ui::toast_info(window, cx, text);
            }
        }
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        // Cached, so that the frame around the page never redraws the page.
        let page = self.view.clone().cached(StyleRefinement::default().size_full());
        div()
            .id("shell")
            .key_context("Shell")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.background)
            .text_color(t.foreground)
            .text_body()
            .on_action(cx.listener(|s, _: &nav::GoLibrary, w, cx| s.go(Page::Library, w, cx)))
            .on_action(cx.listener(|s, _: &nav::GoFriends, w, cx| s.go(Destination::Friends.page(), w, cx)))
            .on_action(cx.listener(|s, _: &nav::GoTransfers, w, cx| s.go(Destination::Transfers.page(), w, cx)))
            .on_action(cx.listener(|s, _: &nav::GoSettings, w, cx| s.go(Destination::Settings.page(), w, cx)))
            .on_action(cx.listener(|s, _: &nav::GoBack, w, cx| s.back(w, cx)))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), cx.listener(|s, _, w, cx| s.back(w, cx)))
            .on_action(
                cx.listener(|s, _: &nav::AddFolder, w, cx| s.open_dialog(Dialog::AddFolder { path: None }, w, cx)),
            )
            .on_action(cx.listener(|s, _: &nav::ShowShortcuts, w, cx| s.open_dialog(Dialog::Shortcuts, w, cx)))
            .on_action(cx.listener(|_, _: &nav::OpenPatch, w, cx| crate::pages::library::pick_patch(w, cx)))
            .on_action(cx.listener(|s, _: &nav::FindInLibrary, w, cx| {
                s.go(Page::Library, w, cx);
                s.library.update(cx, |library, cx| library.focus_search(w, cx));
            }))
            .group(drop_hint::GROUP)
            .on_drop(cx.listener(|s, paths: &ExternalPaths, w, cx| s.drop_paths(paths, w, cx)))
            .child(
                TitleBar::new().child(
                    div()
                        .flex()
                        .gap(dp(8.0))
                        .text_badge()
                        .child("UDM")
                        .when(self.is_sample, |bar| bar.child(div().text_color(t.secondary).child("Sample data"))),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(sidebar::sidebar(self.page.destination(), self.transfers, cx))
                    .child(
                        div()
                            .id("page")
                            .role(Role::Main)
                            .aria_label(self.page.name())
                            .track_focus(&self.page_focus)
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(page),
                    ),
            )
            .child(drop_hint::drop_hint(cx))
            .child(
                div()
                    .absolute()
                    .size_0()
                    .overflow_hidden()
                    .child(LiveRegion::new("announcer", self.announcement.clone())),
            )
    }
}
