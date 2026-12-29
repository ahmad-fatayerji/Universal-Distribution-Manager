//! The window: the page shown and the way back, global shortcuts, the one
//! dialog, and what gets announced.

mod closing;
mod drop_hint;
mod news;
mod old_frame;
mod pages;
pub mod session;
mod start;
mod startup;
#[cfg(test)]
mod tests;
mod title_bar;
mod tray;
pub mod window_controls;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::*;
use udm_api::{BuildId, CollectionId, JobInfo, JobKind, JobOutcome, JobState, Settings, TextScale, ThemeChoice};

pub use start::{DIALOG_NAMES, Start};
pub use startup::{Ready, StartupScreen};

use self::closing::Closing;
use self::pages::Pages;
#[cfg(test)]
pub use self::pages::View;
#[cfg(not(test))]
use self::pages::View;
use self::session::Session;
use crate::backend::Lifecycle;
use crate::dialogs::Opened;
use crate::flows::change::Asked;
use crate::instance::Request;
use crate::nav::{self, Arrival, Dialog, Panel, PatchSides, Place, SettingsSection};
use crate::store::{AppStore, StoreEvent, UsedInvitation, run_in};
use crate::theme::{TextRole as _, tokens};
use crate::ui;

/// How long what ended last is kept for Home to say.
const RESULT_STAYS: Duration = Duration::from_secs(60);

pub struct Shell {
    focus: FocusHandle,
    /// The content of the page. It gets the focus when a page opens, so that Tab
    /// goes to its first control.
    page_focus: FocusHandle,
    pages: Pages,
    /// What finished last, for a minute.
    last_result: Option<SharedString>,
    forget_result: Option<Task<()>>,
    /// Command line choices, until the settings are changed.
    theme_override: Option<ThemeChoice>,
    scale_override: Option<TextScale>,
    applied: Option<Settings>,
    /// What the title bar says beside the name.
    is_sample: bool,
    /// Where the order of folders is kept for the next start; `None` keeps
    /// nothing.
    session: Option<PathBuf>,
    saved: String,
    saving: Option<Task<()>>,
    /// The dialog that was opened last, which may be closed by now.
    dialog: Option<Dialog>,
    /// The dialog on screen.
    opened: Option<Opened>,
    /// Those that have just closed, until the frame without them is drawn.
    leaving: Vec<AnyView>,
    /// The settings that the open dialog took the place of. They come back when it
    /// closes.
    settings_below: Option<SettingsSection>,
    /// The latest news for screen readers.
    announcement: SharedString,
    /// The order of the folders when Ctrl+Tab began to go through them: showing
    /// one puts it first, which must not turn the next step back.
    walk: Option<Vec<CollectionId>>,
    /// The page that the system's title names.
    window_title: SharedString,
    /// The real engine, which is closed before the window goes.
    lifecycle: Option<Arc<Lifecycle>>,
    closing: Option<Closing>,
    /// The window is in the tray.
    hidden: bool,
    /// It was started there, and has not been on screen yet.
    unshown: bool,
    /// What the tray says about running work, and the wait until it may change.
    work_line: Option<String>,
    telling: Option<Task<()>>,
    /// Where a click on the last notification of Windows leads.
    notice: Option<Place>,
    /// The version of a friend that was told last, so that the offer that comes with
    /// it is not told as well.
    told: Option<(CollectionId, BuildId, String)>,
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
            {
                let this = cx.weak_entity();
                window.observe_window_visibility(move |_, window, cx| {
                    let this = this.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = this.update(cx, |shell, cx| shell.seen(window, cx));
                    });
                })
            },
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
            pages: Pages::new(),
            walk: None,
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
            opened: None,
            leaving: Vec::new(),
            settings_below: None,
            announcement: SharedString::default(),
            window_title: SharedString::default(),
            lifecycle: start.lifecycle.clone(),
            closing: None,
            hidden: start.hidden,
            unshown: start.hidden,
            work_line: None,
            telling: None,
            notice: None,
            told: None,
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
        crate::app::store(cx).update(cx, |store, cx| store.restore(session.recent, session.seen, cx));
        self.pages.replace(Place::Home, window, cx);
        self.arrived(window, cx);
    }

    /// What the window is called, apart from the name of the app.
    #[cfg(test)]
    pub fn title(shell: &Entity<Self>, cx: &App) -> String {
        shell.read(cx).window_title.to_string()
    }

    #[cfg(test)]
    pub fn place(&self) -> Place {
        self.pages.current().clone()
    }

    /// The way back, oldest first, and then the page shown.
    #[cfg(test)]
    pub fn places(&self) -> Vec<Place> {
        let mut places = self.pages.history().to_vec();
        places.push(self.pages.current().clone());
        places
    }

    #[cfg(test)]
    pub fn view(&self) -> Option<View> {
        self.pages.view().cloned()
    }

    #[cfg(test)]
    pub fn panel(&self) -> Option<Panel> {
        match self.pages.current() {
            Place::Friends { .. } => Some(Panel::People),
            Place::Activity => Some(Panel::Activity),
            _ => None,
        }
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

    /// Shows a page, remembering the way there.
    pub fn go(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialogs(window, cx);
        let from = self.pages.folder();
        self.pages.go(place, window.focused(cx), window, cx);
        self.come_home(from, cx);
        self.arrived(window, cx);
    }

    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialogs(window, cx);
        let from = self.pages.folder();
        self.pages.back(window.focused(cx), window, cx);
        self.come_home(from, cx);
        self.arrived(window, cx);
    }

    /// From the page of a folder a patch begins with that folder, as with its button.
    fn new_patch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sides = match self.pages.view() {
            Some(View::Folder(page)) => page.read(cx).sides(cx),
            _ => PatchSides::default(),
        };
        self.go(Place::NewPatch(sides), window, cx);
    }

    /// Goes on from a page that has done what it was for.
    pub fn finish(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialogs(window, cx);
        self.pages.finish(place, window, cx);
        self.arrived(window, cx);
    }

    /// At Home, the folder of the page left goes back into its row.
    fn come_home(&mut self, from: Option<CollectionId>, cx: &mut Context<Self>) {
        if let Some(View::Home(home)) = self.pages.view() {
            home.update(cx, |home, cx| home.arrive(from, cx));
            if let Some(from) = from {
                crate::app::store(cx).update(cx, |store, cx| store.mark_seen(from, cx));
            }
        }
    }

    /// Shows a folder's page as it was left, or opens it.
    pub fn open_folder(&mut self, id: CollectionId, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.pages.part_of(id);
        self.go(Place::Folder { id, tab }, window, cx);
    }

    /// Opens the page of a folder, which goes on with what was asked for on Home.
    pub fn hand_over(&mut self, asked: Asked, id: CollectionId, window: &mut Window, cx: &mut Context<Self>) {
        self.open_folder(id, window, cx);
        if let Some(View::Folder(folder)) = self.pages.view() {
            folder.update(cx, |folder, cx| folder.take_over(asked, window, cx));
        }
    }

    /// The same kind of page for another folder, in the stead of this one.
    pub fn switch_folder(&mut self, id: CollectionId, window: &mut Window, cx: &mut Context<Self>) {
        let place = match self.pages.current() {
            Place::NewPatch(_) => {
                let sides = PatchSides { from: None, to: installed(id, cx) };
                Place::NewPatch(sides)
            }
            _ => Place::Folder { id, tab: self.pages.part_of(id) },
        };
        self.close_dialogs(window, cx);
        self.pages.replace(place, window, cx);
        self.arrived(window, cx);
    }

    /// A page went on to something else.
    pub fn page_shows(&mut self, page: EntityId, place: Place, cx: &mut Context<Self>) {
        self.pages.rename(page, place);
        cx.notify();
    }

    /// What follows from another page being in view.
    fn arrived(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.walk = None;
        let store = crate::app::store(cx);
        if let Some(id) = self.pages.folder() {
            store.update(cx, |store, cx| store.mark_opened(id, cx));
        }
        match self.pages.take_focus() {
            // Where the focus was when the page was left.
            Some(focus) => focus.focus(window, cx),
            None => self.focus_page(window, cx),
        }
        self.remember(cx);
        cx.notify();
    }

    /// The next folder in the order of the list in the tab.
    fn step(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.walk.take().unwrap_or_else(|| crate::ui::page::folder_order(cx));
        let Some(last) = order.len().checked_sub(1) else { return };
        let at = self.pages.folder().and_then(|id| order.iter().position(|&other| other == id));
        let next = match at {
            Some(at) => (at as isize + step).rem_euclid(order.len() as isize) as usize,
            None if step > 0 => 0,
            None => last,
        };
        match self.pages.current() {
            Place::Folder { .. } | Place::NewPatch(_) => self.switch_folder(order[next], window, cx),
            _ => self.open_folder(order[next], window, cx),
        }
        self.walk = Some(order);
    }

    fn focus_page(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.pages.view() {
            // Where the arrow keys work at once.
            Some(View::Home(home)) => home.update(cx, |home, cx| home.focus(window, cx)),
            Some(View::NewPatch(page)) => page.update(cx, |page, cx| page.focus(window, cx)),
            Some(View::ApplyPatch(page)) => page.update(cx, |page, cx| page.focus(window, cx)),
            Some(View::Offer(page)) => page.update(cx, |page, cx| page.focus(window, cx)),
            _ => self.page_focus.focus(window, cx),
        }
    }

    pub fn open_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        let place = match panel {
            Panel::People => Place::Friends { item: self.pages.folder() },
            Panel::Activity => Place::Activity,
        };
        self.go(place, window, cx);
    }

    /// Escape, once nothing nearer to the focus has taken it: a toast goes, and
    /// otherwise the page is left, unless something is being typed.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.notifications(cx).is_empty() {
            window.clear_notifications(cx);
        } else if window.focused_input(cx).is_none() {
            self.back(window, cx);
        }
    }

    fn close_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_below = None;
        window.close_all_dialogs(cx);
    }

    /// Dialogs never stack: the new one replaces any open one. Only the settings
    /// come back after what was opened from them.
    pub fn open_dialog(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        let below = if window.has_active_dialog(cx) { self.settings_below.take() } else { None };
        self.settings_below = match &self.dialog {
            Some(Dialog::Settings(section)) if window.has_active_dialog(cx) => {
                if matches!(dialog, Dialog::Settings(_)) { None } else { Some(*section) }
            }
            // Further from something that was opened from the settings.
            _ => below,
        };
        window.close_all_dialogs(cx);
        self.dialog = Some(dialog.clone());
        let opened = crate::dialogs::open(dialog, window, cx);
        self.leaving.extend(self.opened.replace(opened).map(|before| before.view));
        cx.notify();
    }

    pub fn settings_show(&mut self, section: SettingsSection) {
        if let Some(Dialog::Settings(shown)) = &mut self.dialog {
            *shown = section;
        }
    }

    pub fn keep_settings(&mut self) {
        if let (Some(_), Some(Dialog::Settings(section))) = (&self.opened, &self.dialog) {
            self.settings_below = Some(*section);
        }
    }

    /// What follows from a dialog being gone, however it was closed. Not while
    /// drawing: the dialog is above this view.
    fn dialog_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_active_dialog(cx) {
            self.leaving.extend(self.opened.take().map(|closed| closed.view));
            if let Some(section) = self.settings_below.take() {
                cx.defer_in(window, move |shell, window, cx| {
                    shell.open_dialog(Dialog::Settings(section), window, cx);
                });
            }
        }
        if !self.leaving.is_empty() {
            // After this frame, which tells its fields that they lost the focus, and
            // after what they do about it.
            cx.defer_in(window, |_, window, cx| {
                cx.defer_in(window, |shell, _, _| shell.leaving.clear());
            });
        }
    }

    /// Says at the lower edge that something ended.
    pub fn report(&mut self, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        ui::toast_info(window, cx, text.clone());
        self.keep_result(text, window, cx);
    }

    /// The same with a second, muted line.
    pub fn report_with(&mut self, text: SharedString, more: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        ui::toast_told(window, cx, text.clone(), more);
        self.keep_result(text, window, cx);
    }

    /// Somebody has used an invitation from here. The list of friends shows it by
    /// itself, and Home and the offer page show what they are offered.
    fn invitation_used(&mut self, used: &UsedInvitation, window: &mut Window, cx: &mut Context<Self>) {
        let listed =
            window.has_active_dialog(cx) && matches!(self.dialog, Some(Dialog::Settings(SettingsSection::Friends)));
        let shown = matches!(self.pages.current(), Place::Home | Place::Offer { .. });
        if listed || (used.offered.is_some() && shown) {
            return;
        }
        let who = &used.by;
        match (&used.group, &used.offered) {
            (Some(group), _) => self.report(format!("{who} is in {group} now").into(), window, cx),
            (None, None) => self.report(format!("{who} is your friend now").into(), window, cx),
            (None, Some(version)) => {
                let offered = format!("{version} is offered to {who}");
                self.report_with(format!("{who} is your friend now").into(), offered.into(), window, cx);
            }
        }
    }

    fn keep_result(&mut self, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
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

    /// Writes the order of the folders down, if it changed.
    fn remember(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.session.clone() else { return };
        let store = crate::app::store(cx);
        let text = Session::write(store.read(cx).recent(), store.read(cx).seen());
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
                tracing::warn!(%error, "the order of the folders could not be kept");
            }
        }));
    }

    fn on_store(&mut self, store: &Entity<AppStore>, event: &StoreEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            StoreEvent::Settings => self.apply_appearance(window, cx),
            StoreEvent::SettingsNotSaved(failure) => ui::toast_failure(window, cx, failure),
            StoreEvent::Library => {
                let store = store.read(cx);
                let lost = store.library().ready().is_some() && self.pages.prune(|id| store.item(id).is_some(), cx);
                if lost {
                    self.back(window, cx);
                } else {
                    self.remember(cx);
                    // Names of folders are in the tabs.
                    cx.notify();
                }
            }
            StoreEvent::Jobs | StoreEvent::Job(_) => {
                self.tell_tray(cx);
                cx.notify();
            }
            StoreEvent::JobFinished(job) => {
                self.tell_tray(cx);
                // Whoever shows the job already says how it ended.
                let on_screen = (store.read(cx).is_watched(job.id) && !self.pages.hide(job.id, cx))
                    || self.pages.shows(job, cx)
                    || (*self.pages.current() == Place::Activity && job.kind.is_transfer())
                    // What a friend does stands where the offer does, and in Activity.
                    || job.kind == JobKind::Upload;
                self.job_ended(job, on_screen, window, cx);
            }
            StoreEvent::Sharing => cx.notify(),
            StoreEvent::InvitationUsed(used) => self.invitation_used(used, window, cx),
            StoreEvent::VersionOffered { collection, name, version, from } => {
                self.version_shared((*collection, name), version, from, window, cx);
            }
            StoreEvent::OfferReceived(offer) => self.offer_arrived(offer, window, cx),
            _ => {}
        }
    }

    fn job_ended(&mut self, job: &JobInfo, on_screen: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let JobState::Failed(failure) = &job.state {
            // Previews are answered in their own dialog.
            if job.kind != JobKind::Preview {
                self.keep_result(format!("{} failed", ui::job_title(job)).into(), window, cx);
                if !on_screen {
                    ui::toast_failed(window, cx, failure, Place::Activity);
                }
            }
            self.announce(format!("{} failed. {}", ui::job_title(job), failure.title), cx);
        } else if let Some((news, good)) = ui::finished_news(job) {
            let changed = matches!(job.kind, JobKind::Download | JobKind::InstallPatch | JobKind::SwitchVersion);
            let job = job.clone();
            match job.collection.filter(|_| changed) {
                // The version it has now says more than the way it got there.
                Some(id) => run_in(
                    window,
                    cx,
                    move |backend| backend.versions(id),
                    move |shell, versions, window, cx| {
                        let now = versions.ok().and_then(|versions| versions.into_iter().find(|one| one.is_current));
                        let title = now.and_then(|version| version.title);
                        let news = title.map_or(news, |title| format!("{} is now {title}", job.subject));
                        shell.tell(news, good, &job, on_screen, window, cx);
                    },
                )
                .detach(),
                None => self.tell(news, good, &job, on_screen, window, cx),
            }
        }
    }

    fn tell(
        &mut self,
        news: String,
        good: bool,
        job: &JobInfo,
        on_screen: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // On the page of the folder there is nothing left to open.
        let is_open = matches!(self.pages.current(), Place::Folder { id, .. } if job.collection == Some(*id));
        let is_patch = matches!(job.state, JobState::Completed(JobOutcome::PatchCreated(_)));
        match (on_screen, good) {
            (true, _) => {}
            (false, true) if is_open && !is_patch => ui::toast_info(window, cx, news.clone()),
            (false, true) => ui::toast_done(window, cx, news.clone(), job),
            (false, false) => ui::toast_warning(window, cx, news.clone()),
        }
        self.keep_result(news.into(), window, cx);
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
        let Some(arrival) = nav::arrival(&paths, self.pages.folder()) else { return };
        // What somebody is filling in is theirs to give up.
        let typing = window.has_active_dialog(cx) && self.opened.as_ref().is_some_and(|open| open.holds_work(cx));
        let name = paths.first().and_then(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned());
        match name {
            Some(name) if typing => ui::toast_open(window, cx, format!("{name} is waiting."), arrival),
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
        self.show(window, cx);
        match request {
            _ if self.is_closing() => {}
            Request::Show => {}
            Request::Open(path) => self.open_path(&path, window, cx),
            Request::Unknown => {
                let text = "That could not be opened. UDM opens folders, patches, add-ons and version files.";
                ui::toast_info(window, cx, text);
            }
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let place = self.pages.current().clone();
        let name = self.label(&place, cx);
        if self.window_title != name {
            // For the taskbar and Alt+Tab.
            window.set_window_title(&format!("{name} — UDM"));
            self.window_title = name.clone();
        }
        self.dialog_closed(window, cx);
        ui::place_toasts(window, cx);
        let view = self.pages.view().cloned();
        let page = view.as_ref().map(|view| match view {
            // Cached, so that the frame around the content never redraws it.
            View::Home(home) => {
                AnyView::from(home.clone()).cached(StyleRefinement::default().size_full()).into_any_element()
            }
            View::Folder(folder) => {
                AnyView::from(folder.clone()).cached(StyleRefinement::default().size_full()).into_any_element()
            }
            View::NewPatch(page) => {
                AnyView::from(page.clone()).cached(StyleRefinement::default().size_full()).into_any_element()
            }
            View::Offer(page) => {
                AnyView::from(page.clone()).cached(StyleRefinement::default().size_full()).into_any_element()
            }
            View::ApplyPatch(page) => {
                AnyView::from(page.clone()).cached(StyleRefinement::default().size_full()).into_any_element()
            }
            // Not cached: the frame inside moves.
            View::Activity(page) => page.clone().into_any_element(),
            _ => old_frame::old_frame(&place, name.clone(), view, window, cx).into_any_element(),
        });
        let hint = (!view.as_ref().is_some_and(View::takes_drops)).then(|| drop_hint::drop_hint(cx));
        let title_bar = title_bar::title_bar(self.is_sample, window, cx);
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
            .on_action(cx.listener(|s, _: &nav::NewPatch, w, cx| s.new_patch(w, cx)))
            .on_action(
                cx.listener(|s, _: &nav::ApplyPatch, w, cx| {
                    s.go(Place::ApplyPatch { file: None, folder: None }, w, cx)
                }),
            )
            .on_action(
                cx.listener(|s, _: &nav::AddFolder, w, cx| s.open_dialog(Dialog::AddFolder { path: None }, w, cx)),
            )
            .on_action(cx.listener(|s, _: &nav::OpenSettings, w, cx| {
                s.open_dialog(Dialog::Settings(Default::default()), w, cx);
            }))
            .on_action(cx.listener(|s, _: &nav::ShowActivity, w, cx| s.go(Place::Activity, w, cx)))
            .on_action(cx.listener(|s, _: &nav::ShowShortcuts, w, cx| s.open_dialog(Dialog::Shortcuts, w, cx)))
            .on_action(cx.listener(|s, _: &nav::GoHome, w, cx| s.go(Place::Home, w, cx)))
            .on_action(cx.listener(|s, _: &nav::GoBack, w, cx| s.back(w, cx)))
            // Heard last, so that whatever is nearer to the focus answers first.
            // A binding would take the key before those that only listen to it.
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    s.dismiss(w, cx);
                }
            }))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), cx.listener(|s, _, w, cx| s.back(w, cx)))
            .on_action(cx.listener(|s, _: &nav::NextFolder, w, cx| s.step(1, w, cx)))
            .on_action(cx.listener(|s, _: &nav::PreviousFolder, w, cx| s.step(-1, w, cx)))
            .on_action(cx.listener(|s, _: &nav::Search, w, cx| {
                s.go(Place::Home, w, cx);
                if let Some(View::Home(home)) = s.pages.view().cloned() {
                    home.update(cx, |home, cx| home.search(w, cx));
                }
            }))
            .group(drop_hint::GROUP)
            .on_drag_move(drop_hint::take_the_pointer)
            .on_drop(cx.listener(|s, paths: &ExternalPaths, w, cx| s.drop_paths(paths, w, cx)))
            .child(title_bar)
            .child(
                div()
                    .id("page")
                    .role(Role::Main)
                    .aria_label(name)
                    .track_focus(&self.page_focus)
                    .flex_1()
                    .min_h_0()
                    .children(page),
            )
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

impl Shell {
    fn label(&self, place: &Place, cx: &App) -> SharedString {
        match place {
            Place::Home => "Home".into(),
            Place::Folder { id, .. } => {
                let store = crate::app::store(cx);
                store.read(cx).item(*id).map_or_else(|| "Folder".into(), |item| item.name.clone().into())
            }
            Place::NewPatch(_) => "Create a patch".into(),
            Place::Offer { .. } => "Offer to a friend".into(),
            Place::ApplyPatch { .. } => "Apply a patch".into(),
            Place::Friends { .. } => "Friends".into(),
            Place::Activity => "Activity".into(),
        }
    }
}

/// The installed version of a folder, as the new side of a patch.
fn installed(id: CollectionId, cx: &App) -> Option<udm_api::PatchTarget> {
    let store = crate::app::store(cx);
    let version = store.read(cx).item(id)?.version.as_ref()?;
    Some(udm_api::PatchTarget::KnownVersion { item: id, build: version.build })
}
