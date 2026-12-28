//! The window: tabs, the side panel, the status bar, global shortcuts, the one
//! dialog, and what gets announced.

mod closing;
mod drop_hint;
mod panel;
pub mod session;
mod start;
mod startup;
mod status_bar;
mod tab_bar;
mod tabs;
#[cfg(test)]
mod tests;
mod window_controls;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::*;
use udm_api::{CollectionId, JobInfo, JobState, Settings, TextScale, ThemeChoice};

pub use start::{DIALOG_NAMES, Start};
pub use startup::{Ready, StartupScreen};

use self::closing::Closing;
use self::session::Session;
use self::tabs::Tabs;
#[cfg(test)]
pub use self::tabs::View;
#[cfg(not(test))]
use self::tabs::View;
use crate::backend::Lifecycle;
use crate::instance::Request;
use crate::nav::{self, Arrival, Dialog, Panel, PatchSides, Place, SettingsSection};
use crate::pages::new_patch::LastPatchFolder;
use crate::panels::{ActivityPanel, PeoplePanel};
use crate::store::{AppStore, StoreEvent};
use crate::theme::{TextRole as _, tokens};
use crate::ui;

/// How long the status bar says how something ended.
const RESULT_STAYS: Duration = Duration::from_secs(60);

pub struct Shell {
    focus: FocusHandle,
    /// The content of the tab. It gets the focus when a tab opens, so that Tab
    /// goes to its first control rather than through the title bar again.
    page_focus: FocusHandle,
    tabs: Tabs,
    tab_scroll: ScrollHandle,
    panel: Option<Panel>,
    people: Option<Entity<PeoplePanel>>,
    activity: Option<Entity<ActivityPanel>>,
    /// Something arrived that the People panel shows.
    people_news: bool,
    /// What finished last, for a minute.
    last_result: Option<SharedString>,
    forget_result: Option<Task<()>>,
    /// Command line choices, until the settings are changed.
    theme_override: Option<ThemeChoice>,
    scale_override: Option<TextScale>,
    applied: Option<Settings>,
    /// What the title bar says beside the tabs.
    is_sample: bool,
    /// Where the tabs are kept for the next start; `None` keeps nothing.
    session: Option<PathBuf>,
    saved: String,
    saving: Option<Task<()>>,
    /// The dialog that was opened last, which may be closed by now.
    dialog: Option<Dialog>,
    /// The settings that the open dialog took the place of. They come back when it
    /// closes.
    settings_below: Option<SettingsSection>,
    /// The latest news for screen readers.
    announcement: SharedString,
    /// The tab that the system's title names.
    window_title: SharedString,
    /// The real engine, which is closed before the window goes.
    lifecycle: Option<Arc<Lifecycle>>,
    closing: Option<Closing>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(start: Start, window: &mut Window, cx: &mut Context<Self>) -> Self {
        nav::register(cx.weak_entity(), cx);
        let store = crate::app::store(cx);
        let _subscriptions = vec![
            cx.subscribe_in(&store, window, Self::on_store),
            cx.observe_window_appearance(window, |shell, window, cx| shell.apply_appearance(window, cx)),
            cx.on_focus_lost(window, |shell, window, cx| {
                if !window.has_active_dialog(cx) {
                    shell.focus_page(window, cx);
                }
            }),
            cx.on_app_quit(|shell, _| {
                let saving = shell.saving.take();
                async move {
                    if let Some(saving) = saving {
                        saving.await;
                    }
                }
            }),
        ];
        let mut shell = Self {
            focus: cx.focus_handle(),
            page_focus: cx.focus_handle(),
            tabs: Tabs::new(),
            tab_scroll: ScrollHandle::new(),
            panel: None,
            people: None,
            activity: None,
            people_news: false,
            last_result: None,
            forget_result: None,
            theme_override: start.theme,
            scale_override: start.text_scale,
            applied: None,
            is_sample: start.is_sample,
            session: start.session.clone(),
            saved: String::new(),
            saving: None,
            dialog: None,
            settings_below: None,
            announcement: SharedString::default(),
            window_title: SharedString::default(),
            lifecycle: start.lifecycle.clone(),
            closing: None,
            _subscriptions,
        };
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |shell, cx| shell.may_close(window, cx)).unwrap_or(true)
        });
        shell.apply_appearance(window, cx);
        shell.restore(start.restored.clone(), window, cx);
        start.run(window, cx);
        shell
    }

    fn restore(&mut self, session: Session, window: &mut Window, cx: &mut Context<Self>) {
        crate::app::store(cx).update(cx, |store, cx| store.restore_recent(session.recent, cx));
        cx.set_global(LastPatchFolder(session.patch_folder));
        let count = session.tabs.len();
        for place in session.tabs {
            self.tabs.add(place);
        }
        let active = if session.active <= count { session.active } else { 0 };
        self.activate(active, window, cx);
    }

    #[cfg(test)]
    pub fn place(&self) -> Place {
        self.tabs.front().place.clone()
    }

    #[cfg(test)]
    pub fn places(&self) -> Vec<Place> {
        self.tabs.all().iter().map(|tab| tab.place.clone()).collect()
    }

    #[cfg(test)]
    pub fn view(&self) -> Option<View> {
        self.tabs.view().cloned()
    }

    #[cfg(test)]
    pub fn panel(&self) -> Option<Panel> {
        self.panel
    }

    #[cfg(test)]
    pub fn dialog(&self) -> Option<&Dialog> {
        self.dialog.as_ref()
    }

    #[cfg(test)]
    pub fn announcement(&self) -> &str {
        &self.announcement
    }

    #[cfg(test)]
    pub fn last_result(&self) -> Option<&str> {
        self.last_result.as_deref()
    }

    /// Opens the tab for `place`, or shows the one that is open.
    pub fn go(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialogs(window, cx);
        let at = self.tabs.open(place, window, cx);
        self.activate(at, window, cx);
    }

    /// Shows a folder's tab as it was left, or opens it.
    pub fn open_folder(&mut self, id: CollectionId, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.of_folder(id) {
            Some(at) => {
                self.close_dialogs(window, cx);
                self.activate(at, window, cx);
            }
            None => self.go(Place::Folder { id, tab: Default::default() }, window, cx),
        }
    }

    /// A page went on to something else.
    pub fn tab_shows(&mut self, page: EntityId, place: Place, cx: &mut Context<Self>) {
        self.tabs.rename(page, place);
        self.remember(cx);
        cx.notify();
    }

    fn activate(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate(at, window, cx);
        if let Some(id) = self.tabs.folder() {
            crate::app::store(cx).update(cx, |store, cx| store.mark_opened(id, cx));
        }
        if let Some(at) = self.tabs.active().checked_sub(1) {
            self.tab_scroll.scroll_to_item(at);
        }
        self.focus_page(window, cx);
        self.tell_people(cx);
        self.remember(cx);
        cx.notify();
    }

    /// The People panel starts with what concerns the folder in front.
    fn tell_people(&self, cx: &mut Context<Self>) {
        if let Some(people) = &self.people {
            let folder = self.tabs.folder();
            people.update(cx, |people, cx| people.show_folder(folder, cx));
        }
    }

    fn activate_key(&mut self, key: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.tabs.position(key) {
            self.activate(at, window, cx);
        }
    }

    fn close_key(&mut self, key: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.tabs.position(key)
            && self.tabs.close(at)
        {
            self.activate(self.tabs.active(), window, cx);
        }
    }

    pub fn close_current_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.tabs.front().key;
        self.close_key(key, window, cx);
    }

    fn step(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        self.activate(self.tabs.neighbour(step), window, cx);
    }

    fn focus_page(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.view() {
            // Where the arrow keys work at once.
            Some(View::Home(home)) => home.update(cx, |home, cx| home.focus(window, cx)),
            Some(View::NewPatch(page)) => page.update(cx, |page, cx| page.focus(window, cx)),
            Some(View::ApplyPatch(page)) => page.update(cx, |page, cx| page.focus(window, cx)),
            _ => self.page_focus.focus(window, cx),
        }
    }

    pub fn toggle_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        match self.panel == Some(panel) {
            true => self.close_panel(window, cx),
            false => self.open_panel(panel, window, cx),
        }
    }

    pub fn open_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        match panel {
            Panel::People => {
                self.people.get_or_insert_with(|| cx.new(|cx| PeoplePanel::new(window, cx)));
                self.people_news = false;
                self.tell_people(cx);
            }
            Panel::Activity => {
                self.activity.get_or_insert_with(|| cx.new(|cx| ActivityPanel::new(window, cx)));
            }
        }
        self.panel = Some(panel);
        cx.notify();
    }

    fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panel = None;
        self.focus_page(window, cx);
        cx.notify();
    }

    fn close_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_below = None;
        window.close_all_dialogs(cx);
    }

    /// Dialogs never stack: the new one replaces any open one.
    pub fn open_dialog(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        let from_settings = window.has_active_dialog(cx) && matches!(self.dialog, Some(Dialog::Settings(_)));
        self.settings_below = match dialog {
            Dialog::Cleanup { .. } if from_settings => Some(SettingsSection::Storage),
            Dialog::Shortcuts if from_settings => Some(SettingsSection::About),
            _ => None,
        };
        window.close_all_dialogs(cx);
        self.dialog = Some(dialog.clone());
        crate::dialogs::open(dialog, window, cx);
    }

    /// Says in the status bar that something ended.
    pub fn report(&mut self, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.announce(text.to_string(), cx);
        self.last_result = Some(text);
        self.forget_result = Some(cx.spawn_in(window, async move |shell, cx| {
            cx.background_executor().timer(RESULT_STAYS).await;
            let _ = shell.update(cx, |shell, cx| {
                shell.last_result = None;
                cx.notify();
            });
        }));
    }

    /// Writes the tabs down, if they changed.
    fn remember(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.session.clone() else { return };
        let store = crate::app::store(cx);
        let places = self.tabs.all().iter().map(|tab| &tab.place);
        let patches = cx.try_global::<LastPatchFolder>().and_then(|last| last.0.as_deref());
        let text = Session::write(places, self.tabs.active(), store.read(cx).recent(), patches);
        if text == self.saved {
            return;
        }
        self.saved.clone_from(&text);
        // One write after the other, so that the latest is what stays.
        let previous = self.saving.take();
        self.saving = Some(cx.background_spawn(async move {
            if let Some(previous) = previous {
                previous.await;
            }
            if let Err(error) = Session::save(&path, &text) {
                tracing::warn!(%error, "the open tabs could not be kept");
            }
        }));
    }

    fn on_store(&mut self, store: &Entity<AppStore>, event: &StoreEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            StoreEvent::Settings => self.apply_appearance(window, cx),
            StoreEvent::SettingsNotSaved(failure) => ui::toast_failure(window, cx, failure),
            StoreEvent::Library => {
                let store = store.read(cx);
                let pruned = store.library().ready().is_some() && self.tabs.prune(|id| store.item(id).is_some());
                if pruned {
                    self.activate(self.tabs.active(), window, cx);
                } else {
                    self.remember(cx);
                    // Names of folders are on the tabs.
                    cx.notify();
                }
            }
            StoreEvent::Jobs => {
                // A new patch changes where the next one is offered to go.
                self.remember(cx);
                cx.notify();
            }
            StoreEvent::Job(_) => cx.notify(),
            StoreEvent::JobFinished(job) => {
                // Whoever shows the job already says how it ended.
                let on_screen = (store.read(cx).is_watched(job.id) && !self.tabs.hide(job.id, cx))
                    || (self.panel == Some(Panel::Activity) && job.kind.is_transfer());
                self.job_ended(job, on_screen, window, cx);
            }
            StoreEvent::Sharing if self.panel != Some(Panel::People) => cx.notify(),
            StoreEvent::VersionOffered { collection, name, version, from } => {
                self.people_news = self.panel != Some(Panel::People);
                let wanted = store.read(cx).settings().ready().is_none_or(|settings| settings.notify_versions);
                if wanted {
                    let what = version.title.as_deref().unwrap_or("a version without a name");
                    let text = format!("{from} shared {what} of {name}");
                    self.announce(text.clone(), cx);
                    let place = Place::Folder { id: *collection, tab: Default::default() };
                    ui::toast_news(window, cx, text, place);
                }
                cx.notify();
            }
            _ => {}
        }
    }

    fn job_ended(&mut self, job: &JobInfo, on_screen: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let JobState::Failed(failure) = &job.state {
            // Previews are answered in their own dialog.
            if job.kind != udm_api::JobKind::Preview {
                // The line leads to the panel, where it can be tried again.
                self.report(format!("{} failed", ui::job_title(job)).into(), window, cx);
                if !on_screen {
                    ui::toast_failure(window, cx, failure);
                }
            }
            self.announce(format!("{} failed. {}", ui::job_title(job), failure.title), cx);
        } else if let Some((news, good)) = ui::finished_news(job) {
            if !on_screen && !good {
                ui::toast_warning(window, cx, news.clone());
            }
            self.report(news.into(), window, cx);
        }
    }

    fn announce(&mut self, text: String, cx: &mut Context<Self>) {
        self.announcement = text.into();
        cx.notify();
    }

    pub(crate) fn apply_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let paths = paths.paths();
        let taken = match nav::arrival(paths, None) {
            Some(Arrival::Place(Place::NewPatch(PatchSides { from: Some(_), to: Some(_) }))) => 2,
            _ => 1,
        };
        if paths.len() > taken {
            ui::toast_info(window, cx, "One at a time: only the first one was opened.");
        }
        self.open_paths(paths, window, cx);
    }

    /// Files and folders from the command line, a drop or another start. It only
    /// ever shows them; nothing is installed here.
    pub fn open_paths(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        // A relative path means relative to where this process was started.
        let paths: Vec<PathBuf> =
            paths.iter().map(|path| std::path::absolute(path).unwrap_or_else(|_| path.clone())).collect();
        let Some(arrival) = nav::arrival(&paths, self.tabs.folder()) else { return };
        // What somebody is filling in is theirs to give up.
        let typing = window.has_active_dialog(cx) && self.dialog.as_ref().is_some_and(Dialog::is_form);
        let name = paths.first().and_then(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned());
        match name {
            Some(name) if typing => ui::toast_open(window, cx, format!("{name} is waiting. Open it now?"), arrival),
            _ => match arrival {
                Arrival::Place(place) => self.go(place, window, cx),
                Arrival::Dialog(dialog) => self.open_dialog(dialog, window, cx),
            },
        }
    }

    pub fn open_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.open_paths(&[path.to_path_buf()], window, cx);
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        // Cached, so that the frame around the content never redraws it.
        let page = self.tabs.view().map(|view| view.any().cached(StyleRefinement::default().size_full()));
        let name = self.label(&self.tabs.front().place, cx);
        if self.window_title != name {
            // For the taskbar and Alt+Tab.
            window.set_window_title(&format!("{name} — UDM"));
            self.window_title = name.clone();
        }
        // However it was closed. Not while drawing: the dialog above is part of it.
        if !window.has_active_dialog(cx)
            && let Some(section) = self.settings_below.take()
        {
            cx.defer_in(window, move |shell, window, cx| shell.open_dialog(Dialog::Settings(section), window, cx));
        }
        let panel = self.side_panel(window, cx);
        let hint = (!self.tabs.view().is_some_and(View::takes_drops)).then(|| drop_hint::drop_hint(cx));
        div()
            .id("shell")
            .key_context("Shell")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.fg)
            .text_body()
            .on_action(cx.listener(|s, _: &nav::NewPatch, w, cx| s.go(Place::NewPatch(Default::default()), w, cx)))
            .on_action(cx.listener(|s, _: &nav::ApplyPatch, w, cx| s.go(Place::ApplyPatch { file: None }, w, cx)))
            .on_action(
                cx.listener(|s, _: &nav::AddFolder, w, cx| s.open_dialog(Dialog::AddFolder { path: None }, w, cx)),
            )
            .on_action(
                cx.listener(|s, _: &nav::OpenSettings, w, cx| {
                    s.open_dialog(Dialog::Settings(Default::default()), w, cx)
                }),
            )
            .on_action(cx.listener(|s, _: &nav::ShowShortcuts, w, cx| s.open_dialog(Dialog::Shortcuts, w, cx)))
            .on_action(cx.listener(|s, _: &nav::CloseTab, w, cx| s.close_current_tab(w, cx)))
            .on_action(cx.listener(|s, _: &nav::NextTab, w, cx| s.step(1, w, cx)))
            .on_action(cx.listener(|s, _: &nav::PreviousTab, w, cx| s.step(-1, w, cx)))
            .on_action(cx.listener(|s, _: &nav::Search, w, cx| {
                s.go(Place::Home, w, cx);
                if let Some(View::Home(home)) = s.tabs.view().cloned() {
                    home.update(cx, |home, cx| home.search(w, cx));
                }
            }))
            .group(drop_hint::GROUP)
            .on_drag_move(drop_hint::take_the_pointer)
            .on_drop(cx.listener(|s, paths: &ExternalPaths, w, cx| s.drop_paths(paths, w, cx)))
            .child(self.title_bar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .id("page")
                            .role(Role::Main)
                            .aria_label(name)
                            .track_focus(&self.page_focus)
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .children(page),
                    )
                    .children(panel),
            )
            .child(self.status_bar(cx))
            .children(hint)
            .children(self.closing_cover(cx))
            .child(
                div()
                    .absolute()
                    .size_0()
                    .overflow_hidden()
                    .child(LiveRegion::new("announcer", self.announcement.clone())),
            )
    }
}
