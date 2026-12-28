//! The setup window: one thing to decide, the logo above it, the buttons below.
//! Installing sews the logo together, as long as the work really takes.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use semver::Version;
use udm_api::Settings;
use udm_core::{CancelToken, Error, ErrorKind, OpContext, Phase, Progress, Result};
use udm_setup::package::Package;
use udm_setup::{Choices, Found, Places, State};

use super::mark::{Look, Mark};
use crate::flows::pick::{Pick, pick};
use crate::motion;
use crate::shell::window_controls::minimize_and_close;
use crate::theme::{TITLE_BAR, TextRole as _, dp, tokens};
use crate::ui::seam::{SeamMotion, SeamState};
use crate::ui::{Toggle, logo, main_button, neutral_button, quiet_button};

/// The pieces come together before the first stitch.
const LEAD: Duration = Duration::from_millis(500);
/// The shortest that sewing the whole seam takes, so that it can be seen.
const SWEEP: Duration = Duration::from_millis(1200);
/// The finished seam stays a moment.
const HOLD: Duration = Duration::from_millis(350);
/// How often it is looked whether UDM has been closed.
const LOOK_AGAIN: Duration = Duration::from_millis(400);
/// About the length of the seam on screen, in pixels.
const SEAM: f32 = 200.0;
/// Where the thread stands while setup waits.
const WAITING: f32 = 0.32;

/// Whether the thread of finished work has reached the end of the seam. It
/// does not move for less than half a pixel, so it may stop just short of it.
fn arrived(finished: bool, thread: f32) -> bool {
    finished && thread >= 0.995
}

/// What the window was started for.
pub struct Start {
    places: Result<Places>,
    what: What,
    version: Version,
}

enum What {
    Setup(Result<Package>),
    Uninstall(PathBuf),
}

impl Start {
    pub fn setup(places: Result<Places>, package: Result<Package>, version: Version) -> Self {
        Self { places, what: What::Setup(package), version }
    }

    pub fn uninstall(places: Result<Places>, folder: PathBuf, version: Version) -> Self {
        Self { places, what: What::Uninstall(folder), version }
    }

    pub fn uninstalls(&self) -> bool {
        matches!(self.what, What::Uninstall(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// Nothing is installed.
    Ready,
    Options,
    Work,
    Done,
    /// An older UDM is installed, or one of unknown version.
    Update,
    /// The same version, or a newer one.
    Same,
    /// UDM is open.
    Running,
    Error,
    Remove,
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    Install,
    Update,
    Repair,
    Uninstall,
}

/// What the error view says.
struct Failure {
    title: &'static str,
    sentence: SharedString,
    details: String,
    /// The same can be tried again, with these choices.
    retry: bool,
}

pub struct Setup {
    places: Places,
    package: Option<Arc<Package>>,
    version: Version,
    found: Found,
    choices: Choices,
    view: View,
    /// Where Cancel and Back lead.
    before: View,
    /// Started to uninstall: there is nothing to go back to.
    uninstaller: bool,
    job: Job,
    delete_data: bool,
    cancel: CancelToken,
    /// How far the work is, written by the thread that does it.
    reached: Arc<Mutex<f32>>,
    finished: bool,
    started: Instant,
    seam: SeamMotion,
    mark: Mark,
    /// Why the folder that was picked cannot be taken.
    refused: Option<SharedString>,
    failure: Option<Failure>,
    /// Close the window once the work has been taken back.
    leaving: bool,
    task: Option<Task<()>>,
    holding: Option<Task<()>>,
    picking: Option<Task<()>>,
    /// The button that Enter presses when the view opens.
    first: FocusHandle,
}

/// The drive a folder is on, as people call it.
fn drive(folder: &Path) -> String {
    match folder.components().next() {
        Some(std::path::Component::Prefix(prefix)) => prefix.as_os_str().to_string_lossy().into_owned(),
        _ => "the drive".into(),
    }
}

impl Setup {
    pub fn new(start: Start, settings: Settings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Start { places, what, version } = start;
        let uninstaller = matches!(what, What::Uninstall(_));
        let mut failure = None;
        let places = places.unwrap_or_else(|error| {
            failure = Some(Failure::at_start(&error, uninstaller));
            // Nothing can be done from here, so these are never used.
            Places {
                program: PathBuf::new(),
                start_menu: PathBuf::new(),
                desktop: PathBuf::new(),
                data: Default::default(),
                temp: PathBuf::new(),
                registry: String::new(),
            }
        });
        let mut package = None;
        let mut found = Found { state: State::Missing, folder: places.program.clone(), version: None };
        match what {
            What::Setup(Ok(whole)) if failure.is_none() => {
                package = Some(Arc::new(whole));
                found = udm_setup::detect(&places, &version);
            }
            What::Setup(Ok(_)) => {}
            What::Setup(Err(error)) => failure = Some(Failure::at_start(&error, false)),
            What::Uninstall(folder) => found.folder = folder,
        }
        let choices = match &package {
            Some(_) => udm_setup::current_choices(&places, &found.folder),
            None => Choices { folder: found.folder.clone(), desktop: false, startup: false, file_types: false },
        };
        let view = match found.state {
            _ if failure.is_some() => View::Error,
            _ if uninstaller => View::Remove,
            State::Missing => View::Ready,
            State::Older | State::Unknown => View::Update,
            State::Equal | State::Newer => View::Same,
        };
        let this = cx.weak_entity();
        window
            .on_window_should_close(cx, move |_, cx| this.update(cx, |setup, cx| setup.may_close(cx)).unwrap_or(true));
        cx.observe_window_appearance(window, move |_, window, cx| {
            crate::theme::apply(&settings, Some(window), cx);
        })
        .detach();
        let mut setup = Self {
            places,
            package,
            version,
            found,
            choices,
            view,
            before: view,
            uninstaller,
            job: Job::Install,
            delete_data: false,
            cancel: CancelToken::new(),
            reached: Arc::default(),
            finished: false,
            started: Instant::now(),
            seam: SeamMotion::new(Instant::now()),
            mark: Mark::new(Look { apart: true, working: false, small: false, thread: 0.0 }),
            refused: None,
            failure,
            leaving: false,
            task: None,
            holding: None,
            picking: None,
            first: cx.focus_handle().tab_stop(true),
        };
        setup.mark = Mark::new(setup.look(setup.thread_at_rest()));
        setup.first.focus(window, cx);
        setup
    }

    #[cfg(test)]
    pub fn view(&self) -> View {
        self.view
    }

    #[cfg(test)]
    pub fn choices(&self) -> &Choices {
        &self.choices
    }

    fn show(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        self.view = view;
        self.refused = None;
        self.first.focus(window, cx);
        cx.notify();
    }

    /// While work runs the window stays until the work has been taken back, and
    /// an uninstall cannot be stopped at all.
    fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.view != View::Work {
            return true;
        }
        if self.job != Job::Uninstall {
            self.leaving = true;
            self.cancel.cancel();
            cx.notify();
        }
        false
    }

    /// Waits for UDM to be closed, then does the work.
    fn begin(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.view, View::Error | View::Running) {
            self.before = self.view;
        }
        self.job = job;
        self.cancel = CancelToken::new();
        let folder = self.choices.folder.clone();
        self.task = Some(cx.spawn_in(window, async move |setup, cx| {
            loop {
                let asked = folder.clone();
                let open = cx.background_spawn(async move { udm_setup::in_use(&asked) }).await;
                let open = if open {
                    true
                } else {
                    let Ok(work) = setup.update_in(cx, |setup, window, cx| setup.work(window, cx)) else { return };
                    let done = work.await;
                    // Opened again in the meantime: wait for it once more.
                    if !matches!(&done, Err(error) if error.kind() == ErrorKind::FileInUse) {
                        let _ = setup.update_in(cx, |setup, window, cx| setup.ended(done, window, cx));
                        return;
                    }
                    true
                };
                let waiting = setup.update_in(cx, |setup, window, cx| {
                    if open && setup.view != View::Running {
                        setup.show(View::Running, window, cx);
                    }
                });
                if waiting.is_err() {
                    return;
                }
                cx.background_executor().timer(LOOK_AGAIN).await;
            }
        }));
    }

    /// Shows the work and starts it.
    fn work(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.finished = false;
        self.holding = None;
        self.started = Instant::now();
        self.seam = SeamMotion::new(self.started);
        let reached = Arc::new(Mutex::new(0.0));
        self.reached = reached.clone();
        self.show(View::Work, window, cx);
        let removing = self.job == Job::Uninstall;
        let sink = move |progress: Progress| {
            let part = progress.fraction().unwrap_or(0.0);
            // Copying is most of an installation, telling Windows the rest.
            let part = match progress.phase {
                _ if removing => part,
                Phase::Installing => 0.8 + 0.2 * part,
                _ => 0.8 * part,
            };
            *reached.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = part;
        };
        let ctx = OpContext::new(Arc::new(sink), self.cancel.clone());
        let (places, choices, version) = (self.places.clone(), self.choices.clone(), self.version.clone());
        let (package, data) = (self.package.clone(), self.delete_data);
        cx.background_spawn(async move {
            match package {
                _ if removing => udm_setup::uninstall(&places, &choices.folder, data, &ctx),
                Some(package) => udm_setup::install(&places, &package, &version, &choices, &ctx),
                None => Err(Error::internal("there is nothing to install")),
            }
        })
    }

    fn ended(&mut self, done: Result<()>, window: &mut Window, cx: &mut Context<Self>) {
        if self.leaving {
            window.remove_window();
            return;
        }
        match done {
            // The view changes once the seam has arrived, see `render`.
            Ok(()) => self.finished = true,
            Err(error) if error.is_cancelled() => {
                let before = self.before;
                self.show(before, window, cx);
            }
            Err(error) => {
                tracing::error!(%error, "setup did not finish");
                self.failure = Some(Failure::of_work(&error, self.job, &self.choices.folder, &self.version));
                self.show(View::Error, window, cx);
            }
        }
        cx.notify();
    }

    fn cancel_work(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view == View::Running {
            self.task = None;
            let before = self.before;
            self.show(before, window, cx);
        } else {
            self.cancel.cancel();
        }
    }

    fn open_udm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match udm_setup::launch(&self.choices.folder) {
            Ok(()) => window.remove_window(),
            Err(error) => {
                self.failure = Some(Failure {
                    title: "UDM did not open",
                    sentence: "Open it from the Start menu.".into(),
                    details: error.to_string(),
                    retry: false,
                });
                self.show(View::Error, window, cx);
            }
        }
    }

    fn change_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.choices.folder.parent().map(Path::to_owned);
        self.picking = Some(pick(Pick::Folder, start.as_deref(), window, cx, |setup, picked, _, cx| {
            setup.picked(&picked, cx);
        }));
    }

    pub fn picked(&mut self, picked: &Path, cx: &mut Context<Self>) {
        match udm_setup::choose_folder(picked) {
            Ok(folder) => (self.choices.folder, self.refused) = (folder, None),
            Err(error) => self.refused = Some(error.to_string().into()),
        }
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.view {
            View::Options => self.show(View::Ready, window, cx),
            View::Remove if self.uninstaller => window.remove_window(),
            View::Remove => {
                let before = self.before;
                self.show(before, window, cx);
            }
            _ => {}
        }
    }

    fn ask_to_uninstall(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.before = self.view;
        self.delete_data = false;
        self.show(View::Remove, window, cx);
    }

    fn thread_at_rest(&self) -> f32 {
        match self.view {
            View::Done | View::Update | View::Same | View::Remove => 1.0,
            View::Running => WAITING,
            _ => 0.0,
        }
    }

    fn look(&self, thread: f32) -> Look {
        let view = self.view;
        Look {
            apart: matches!(view, View::Ready | View::Options | View::Gone | View::Error),
            working: matches!(view, View::Work | View::Running | View::Error),
            small: view == View::Options,
            thread,
        }
    }

    /// How far the seam is now, how much of the work is shown as done, and
    /// whether another frame is needed.
    fn sewing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> (f32, f32, bool) {
        let reached = *self.reached.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        let reduced = cx.reduce_motion();
        let mut shown = if self.finished { 1.0 } else { reached };
        if !reduced {
            // Never ahead of the work, and never faster than the eye.
            let swept = now.saturating_duration_since(self.started).saturating_sub(LEAD);
            shown = shown.min(swept.as_secs_f32() / SWEEP.as_secs_f32());
        }
        let drawn = self.seam.draw(SeamState::Sewing(shown), SEAM, reduced, now);
        let arrived = arrived(self.finished, drawn.thread);
        if arrived && self.holding.is_none() {
            let next = if self.job == Job::Uninstall { View::Gone } else { View::Done };
            let hold = if reduced { Duration::ZERO } else { HOLD };
            self.holding = Some(cx.spawn_in(window, async move |setup, cx| {
                cx.background_executor().timer(hold).await;
                let _ = setup.update_in(cx, |setup, window, cx| setup.show(next, window, cx));
            }));
        }
        let thread = if arrived { 1.0 } else { drawn.thread };
        let thread = if self.job == Job::Uninstall { 1.0 - thread } else { thread };
        (thread, shown, !arrived)
    }

    fn heading(&self) -> &'static str {
        match self.view {
            View::Ready => "Install UDM",
            View::Options => "Options",
            View::Work => match self.job {
                Job::Install => "Installing UDM",
                Job::Update => "Updating UDM",
                Job::Repair => "Repairing UDM",
                Job::Uninstall => "Uninstalling",
            },
            View::Done => match self.job {
                Job::Update => "UDM is up to date",
                Job::Repair => "UDM is repaired",
                _ => "UDM is ready",
            },
            View::Update => "Update UDM",
            View::Same => "UDM is installed",
            View::Running => "Close UDM to go on",
            View::Error => self.failure.as_ref().map_or("Something went wrong", |failure| failure.title),
            View::Remove => "Uninstall UDM?",
            View::Gone => "UDM is uninstalled",
        }
    }

    /// The sentence below the heading, apart from that of the running work.
    fn sentence(&self) -> SharedString {
        let version = &self.version;
        let installed = self.found.version.as_ref();
        match self.view {
            View::Ready => "Updates large folders with small patches. Nothing to sign up for.".into(),
            View::Done if matches!(self.job, Job::Update | Job::Repair) => {
                format!("Version {version}. Your folders and settings are as they were.").into()
            }
            View::Done => "You\u{2019}ll find it in the Start menu.".into(),
            View::Update => {
                let is = match installed {
                    Some(installed) => format!("Version {installed} is installed, this is {version}."),
                    None => format!("An unknown version is installed, this is {version}."),
                };
                format!("{is} Your folders and settings stay as they are.").into()
            }
            View::Same => match installed {
                Some(installed) if self.found.state == State::Newer => {
                    format!("Version {installed} is installed, newer than this setup ({version}).").into()
                }
                _ => format!(
                    "Version {version}, the same as this setup. Installing again repairs damaged program files."
                )
                .into(),
            },
            View::Running => "It is still open. Setup continues by itself as soon as it is closed.".into(),
            View::Error => self.failure.as_ref().map(|failure| failure.sentence.clone()).unwrap_or_default(),
            View::Remove => "Your own folders and everything in them stay.".into(),
            View::Gone if self.delete_data => "Its own data is deleted too.".into(),
            View::Gone => "Its settings and kept versions are still there, in case you come back.".into(),
            View::Options | View::Work => SharedString::default(),
        }
    }

    fn options(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let row = |first: bool| {
            div()
                .flex()
                .items_center()
                .gap(dp(16.0))
                .min_h(dp(60.0))
                .px(dp(20.0))
                .when(!first, |row| row.border_t_1().border_color(t.border))
        };
        let words = |name: &'static str, below: Option<AnyElement>| {
            let below = below.map(|below| div().text_support().text_color(t.fg_muted).child(below));
            div().flex_1().min_w_0().child(name).children(below)
        };
        let path: SharedString = self.choices.folder.display().to_string().into();
        let path = div()
            .id("folder")
            .role(Role::Label)
            .aria_label(path.clone())
            .w_full()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis_start()
            .child(path)
            .test_support();
        let change = neutral_button("change", "Change\u{2026}")
            .on_click(cx.listener(|setup, _, window, cx| setup.change_folder(window, cx)));
        let mut list = div()
            .w_full()
            .mt(dp(20.0))
            .flex_none()
            .rounded(px(14.0))
            .border_1()
            .border_color(t.border)
            .bg(t.surface)
            .text_left()
            .child(row(true).child(words("Folder", Some(path.into_any_element()))).child(change));
        type Set = fn(&mut Choices, bool);
        let switches: [(&str, Option<&str>, bool, Set); 3] = [
            (
                "Open patches with UDM",
                Some("A double-click only shows them, nothing is applied"),
                self.choices.file_types,
                |choices, on| choices.file_types = on,
            ),
            ("Icon on the desktop", None, self.choices.desktop, |choices, on| choices.desktop = on),
            ("Start with Windows", None, self.choices.startup, |choices, on| choices.startup = on),
        ];
        for (name, below, on, set) in switches {
            let this = cx.entity();
            let toggle = Toggle::new(name, on, move |on, _, cx| {
                this.update(cx, |setup, cx| {
                    set(&mut setup.choices, on);
                    cx.notify();
                });
            });
            let below = below.map(|below| below.into_any_element());
            list = list.child(row(false).child(words(name, below)).child(toggle));
        }
        let refused = self.refused.clone().map(|why| {
            div()
                .id("refused")
                .role(Role::Status)
                .aria_label(why.clone())
                .mt(dp(8.0))
                .text_support()
                .text_color(t.danger)
                .child(why)
                .test_support()
        });
        div().w_full().flex().flex_col().items_center().child(list).children(refused)
    }

    /// The buttons at the bottom, the main one first.
    fn foot(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let big = |button: gpui_kit::component::button::Button| button.h(dp(48.0)).w_full().flex_none();
        let quiet = |id: &'static str, label: &'static str, cx: &mut Context<Self>| {
            quiet_button(id, None, label, cx).h(dp(32.0))
        };
        let spacer = || div().flex_none().h(dp(32.0)).into_any_element();
        let pair = |a: AnyElement, b: Option<AnyElement>| {
            div().flex().justify_center().gap(dp(8.0)).child(a).children(b).into_any_element()
        };
        let main = |id: &'static str, label: &'static str| big(main_button(id, label)).track_focus(&self.first);
        let plain = |id: &'static str, label: &'static str| big(neutral_button(id, label)).track_focus(&self.first);
        match self.view {
            View::Ready => vec![
                main("install", "Install")
                    .on_click(cx.listener(|setup, _, window, cx| setup.begin(Job::Install, window, cx)))
                    .into_any_element(),
                quiet("options", "Options", cx)
                    .on_click(cx.listener(|setup, _, window, cx| setup.show(View::Options, window, cx)))
                    .into_any_element(),
            ],
            View::Options => vec![
                main("install", "Install")
                    .on_click(cx.listener(|setup, _, window, cx| setup.begin(Job::Install, window, cx)))
                    .into_any_element(),
                quiet("back", "Back", cx)
                    .on_click(cx.listener(|setup, _, window, cx| setup.back(window, cx)))
                    .into_any_element(),
            ],
            View::Work if self.job == Job::Uninstall => vec![spacer()],
            View::Work | View::Running => vec![
                plain("cancel", "Cancel")
                    .on_click(cx.listener(|setup, _, window, cx| setup.cancel_work(window, cx)))
                    .into_any_element(),
                spacer(),
            ],
            View::Done => vec![
                main("open", "Open UDM")
                    .on_click(cx.listener(|setup, _, window, cx| setup.open_udm(window, cx)))
                    .into_any_element(),
                quiet("close", "Close", cx).on_click(|_, window, _| window.remove_window()).into_any_element(),
            ],
            View::Update => vec![
                main("update", "Update")
                    .on_click(cx.listener(|setup, _, window, cx| setup.begin(Job::Update, window, cx)))
                    .into_any_element(),
                quiet("uninstall", "Uninstall\u{2026}", cx)
                    .on_click(cx.listener(|setup, _, window, cx| setup.ask_to_uninstall(window, cx)))
                    .into_any_element(),
            ],
            View::Same => {
                let repair = (self.found.state != State::Newer).then(|| {
                    quiet("repair", "Repair", cx)
                        .on_click(cx.listener(|setup, _, window, cx| setup.begin(Job::Repair, window, cx)))
                        .into_any_element()
                });
                let uninstall = quiet("uninstall", "Uninstall\u{2026}", cx)
                    .on_click(cx.listener(|setup, _, window, cx| setup.ask_to_uninstall(window, cx)))
                    .into_any_element();
                let open =
                    main("open", "Open UDM").on_click(cx.listener(|setup, _, window, cx| setup.open_udm(window, cx)));
                let below = match repair {
                    Some(repair) => pair(repair, Some(uninstall)),
                    None => pair(uninstall, None),
                };
                vec![open.into_any_element(), below]
            }
            View::Error => self.error_buttons(cx),
            View::Remove => {
                let data = self.data_choice(cx);
                vec![
                    data,
                    big(main_button("uninstall", "Uninstall"))
                        .on_click(cx.listener(|setup, _, window, cx| setup.begin(Job::Uninstall, window, cx)))
                        .into_any_element(),
                    // Enter does not remove anything by itself.
                    quiet("cancel", "Cancel", cx)
                        .track_focus(&self.first)
                        .on_click(cx.listener(|setup, _, window, cx| setup.back(window, cx)))
                        .into_any_element(),
                ]
            }
            View::Gone => vec![
                plain("close", "Close").on_click(|_, window, _| window.remove_window()).into_any_element(),
                spacer(),
            ],
        }
    }

    fn error_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(failure) = &self.failure else { return Vec::new() };
        let details = failure.details.clone();
        let copy = quiet_button("copy", None, "Copy details", cx)
            .h(dp(32.0))
            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(details.clone())));
        let big = |button: gpui_kit::component::button::Button| {
            button.h(dp(48.0)).w_full().flex_none().track_focus(&self.first)
        };
        let row = || div().flex().justify_center().gap(dp(8.0));
        if !failure.retry {
            let close = big(neutral_button("close", "Close")).on_click(|_, window, _| window.remove_window());
            return vec![close.into_any_element(), row().child(copy).into_any_element()];
        }
        let job = self.job;
        let again = big(main_button("again", "Try again"))
            .on_click(cx.listener(move |setup, _, window, cx| setup.begin(job, window, cx)));
        // An update stays where it is; only a new installation can go elsewhere.
        let elsewhere = (job == Job::Install).then(|| {
            quiet_button("elsewhere", None, "Choose another folder", cx)
                .h(dp(32.0))
                .on_click(cx.listener(|setup, _, window, cx| setup.show(View::Options, window, cx)))
        });
        vec![again.into_any_element(), row().children(elsewhere).child(copy).into_any_element()]
    }

    fn data_choice(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = tokens(cx);
        let words = div().flex_1().min_w_0().text_left().text_body().child("Also delete UDM\u{2019}s own data").child(
            div().text_support().text_color(t.fg_muted).child(
                "Settings, your list of folders, add-ons, and the previous versions UDM keeps for you, \
                 unless you chose a folder for those",
            ),
        );
        let this = cx.entity();
        Checkbox::new("data")
            .checked(self.delete_data)
            .accessibility_label("Also delete UDM\u{2019}s own data")
            .items_start()
            .w_full()
            .mb(dp(14.0))
            .gap(dp(14.0))
            .child(words)
            .on_change(move |on, _, cx| {
                let on = *on;
                this.update(cx, |setup, cx| {
                    setup.delete_data = on;
                    cx.notify();
                });
            })
            .into_any_element()
    }
}

impl Failure {
    /// Before anything could be chosen.
    fn at_start(error: &Error, uninstaller: bool) -> Self {
        let damaged = matches!(error.kind(), ErrorKind::Corrupted | ErrorKind::Unsupported | ErrorKind::LimitExceeded);
        let sentence = match error.kind() {
            _ if damaged => "The download is damaged. Get it again.".into(),
            ErrorKind::NotFound if uninstaller => "There is no installation of UDM to remove here.".into(),
            _ => "Nothing was changed.".into(),
        };
        let title = if uninstaller { "UDM was not uninstalled" } else { "UDM was not installed" };
        Self { title, sentence, details: error.to_string(), retry: false }
    }

    fn of_work(error: &Error, job: Job, folder: &Path, version: &Version) -> Self {
        let title = match job {
            Job::Install => "UDM was not installed",
            Job::Update => "UDM was not updated",
            Job::Repair => "UDM was not repaired",
            Job::Uninstall => "UDM was not uninstalled",
        };
        let why = match error.kind() {
            ErrorKind::InsufficientSpace => format!("There is not enough space on {}.", drive(folder)),
            ErrorKind::PermissionDenied => "Windows did not allow writing there.".into(),
            ErrorKind::NotPossible => error.to_string(),
            ErrorKind::Corrupted | ErrorKind::Unsupported | ErrorKind::LimitExceeded => {
                "The download is damaged. Get it again.".into()
            }
            _ => "Windows did not let setup finish.".into(),
        };
        let outcome = match (job, error.kind()) {
            (_, ErrorKind::RecoveryRequired) => "Not everything could be put back. Install again to repair it.".into(),
            // Uninstalling cannot be taken back.
            (Job::Uninstall, _) => "Some of it is still there. Close other programs and try again.".into(),
            _ => format!("{why} Nothing was changed."),
        };
        let details = format!("UDM setup {version}\n{title}\n{error}\nFolder: {}", folder.display());
        Self { title, sentence: outcome.into(), details, retry: true }
    }
}

impl Render for Setup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let (thread, shown, working) = match self.view {
            View::Work => self.sewing(window, cx),
            _ => (self.thread_at_rest(), 0.0, false),
        };
        let look = self.look(thread);
        let (mark, moving) = self.mark.draw(look, cx);
        if working || moving {
            window.request_animation_frame();
        }
        let view = self.view;
        let removing = self.uninstaller
            || matches!(view, View::Remove | View::Gone)
            || (view == View::Work && self.job == Job::Uninstall);
        let caption = if removing { "Uninstall UDM" } else { "UDM Setup" };
        let title = div()
            .flex_none()
            .flex()
            .items_center()
            .h(dp(TITLE_BAR))
            .pl(dp(18.0))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(dp(12.0))
                    .text_support()
                    .window_control_area(WindowControlArea::Drag)
                    .child(logo(16.0, t.fg))
                    .child(caption),
            )
            .child(minimize_and_close(!(view == View::Work && self.job == Job::Uninstall), cx));

        let options = view == View::Options;
        let heading: SharedString = self.heading().into();
        let heading = div()
            .id("heading")
            .role(Role::Heading)
            .aria_label(heading.clone())
            .flex_none()
            .mt(dp(if options { 12.0 } else { 28.0 }))
            .map(|h| if options { h.text_display(22.0, 30.0) } else { h.text_display(30.0, 40.0) })
            .child(heading)
            .test_support();
        let sentence = match view {
            View::Work if self.job == Job::Uninstall => "Removing the program".into(),
            View::Work if shown < 0.8 => "Copying the program".into(),
            View::Work => "Adding it to Windows".into(),
            _ => self.sentence(),
        };
        let sentence = (!sentence.is_empty()).then(|| {
            div()
                .id("sentence")
                .role(Role::Status)
                .aria_label(sentence.clone())
                .flex_none()
                .max_w(dp(380.0))
                .mt(dp(6.0))
                .text_color(t.fg_muted)
                .child(sentence)
                .test_support()
        });
        let list = options.then(|| self.options(cx));
        let text = div().w_full().flex().flex_col().items_center().child(heading).children(sentence).children(list);
        // A view that opens rises into place once.
        let text = motion::rise_in(("text", view as usize), text, 6.0, Duration::ZERO);
        let middle = div().id("middle").flex_1().min_h_0().w_full().overflow_y_scroll().child(text);
        let foot = div().flex_none().w_full().flex().flex_col().items_center().gap(dp(14.0)).children(self.foot(cx));
        let foot = motion::rise_in(("foot", view as usize), foot, 6.0, Duration::ZERO);

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.fg)
            .font_family(crate::theme::FONT_UI)
            .text_body()
            .on_key_down(cx.listener(|setup, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    setup.back(window, cx);
                }
            }))
            .child(title)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(dp(40.0))
                    .pb(dp(36.0))
                    .text_center()
                    .child(mark)
                    .child(middle)
                    .child(foot),
            )
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use std::time::{Duration, Instant};

    use super::{SEAM, arrived};
    use crate::ui::seam::{SeamMotion, SeamState};

    #[test]
    fn a_last_step_too_small_to_see_still_ends_the_work() {
        let start = Instant::now();
        let mut seam = SeamMotion::new(start);
        let mut thread = 0.0;
        for (at, shown) in [0.5, 0.999, 1.0, 1.0].into_iter().enumerate() {
            let now = start + Duration::from_secs(at as u64);
            thread = seam.draw(SeamState::Sewing(shown), SEAM, false, now).thread;
        }
        assert!(arrived(true, thread), "{thread}");
        assert!(!arrived(false, 1.0) && !arrived(true, 0.9));
    }
}
