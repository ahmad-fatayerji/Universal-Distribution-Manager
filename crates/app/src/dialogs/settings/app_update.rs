//! Updates of the app itself: which version this is, whether there is another,
//! and getting it.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::*;
use udm_api::{
    AppUpdatePolicy, AppUpdateState, AppUpdateStatus, Channel, Failure, JobId, JobInfo, JobKind, JobState, Phase,
    Settings, format,
};

use super::choices::choices;
use super::rows::{group, row, toggle};
use super::{change, current};
use crate::store::{JobWatch, Loadable, Loaded, StoreEvent, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::seam::SmallSeam;
use crate::ui::{ButtonExt as _, ErrorNotice, SkeletonRows, local_day};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    Check,
    Install,
}

pub struct AppUpdate {
    status: Entity<Loaded<AppUpdateStatus>>,
    /// What is being done, from the click to the end.
    working: Option<Work>,
    /// Until the backend has said which job does it.
    starting: Option<Task<()>>,
    job: Option<JobWatch>,
    /// What went wrong last, and with what.
    failure: Option<(Work, Failure)>,
    _subscriptions: [Subscription; 2],
}

/// How far the download is.
fn share(job: Option<&JobInfo>) -> f32 {
    match job.map(|job| &job.state) {
        Some(JobState::Running(live) | JobState::Paused(live)) => live.overall.unwrap_or_default(),
        _ => 0.0,
    }
}

/// Which of the two a job is at: one that was asked to look may go on to
/// download, if the settings say so.
fn work_of(job: &JobInfo, asked: Work) -> Work {
    match &job.state {
        JobState::Running(live) | JobState::Paused(live) if live.progress.phase == Phase::Downloading => Work::Install,
        _ => asked,
    }
}

impl AppUpdate {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let status = Loaded::new(cx, |b| b.app_update(), |event| matches!(event, StoreEvent::AppUpdate));
        let store = crate::app::store(cx);
        let _subscriptions = [
            cx.observe(&status, |_, _, cx| cx.notify()),
            cx.subscribe(&store, |_, _, event: &StoreEvent, cx| {
                if matches!(event, StoreEvent::Settings) {
                    cx.notify();
                }
            }),
        ];
        let running = store.read(cx).jobs().ready().and_then(|jobs| {
            let job = jobs.iter().find(|job| job.kind == JobKind::AppUpdate && job.state.is_active())?;
            Some((job.id, work_of(job, Work::Check)))
        });
        let mut update = Self { status, working: None, starting: None, job: None, failure: None, _subscriptions };
        if let Some((job, work)) = running {
            update.follow(job, work, window, cx);
        }
        update
    }

    fn follow(&mut self, job: JobId, work: Work, window: &mut Window, cx: &mut Context<Self>) {
        self.working = Some(work);
        self.job = Some(JobWatch::new(job, window, cx, move |update, job, _, cx| {
            if !job.state.is_active() {
                (update.working, update.job) = (None, None);
                if let JobState::Failed(failure) = &job.state {
                    update.failure = Some((work, failure.clone()));
                }
                update.status.update(cx, |status, cx| status.reload(cx));
            }
            cx.notify();
        }));
    }

    fn start(&mut self, work: Work, window: &mut Window, cx: &mut Context<Self>) {
        (self.working, self.failure) = (Some(work), None);
        let call = move |backend: &dyn udm_api::Backend| match work {
            Work::Check => backend.check_for_app_update(),
            Work::Install => backend.install_app_update(),
        };
        self.starting = Some(run_in(window, cx, call, move |update, started, window, cx| {
            update.starting = None;
            match started {
                Ok(job) => update.follow(job, work, window, cx),
                Err(failure) => (update.working, update.failure) = (None, Some((work, failure))),
            }
            cx.notify();
        }));
        cx.notify();
    }

    fn state_row(&self, status: &AppUpdateStatus, cx: &mut Context<Self>) -> AnyElement {
        let t = tokens(cx);
        let current = &status.current;
        let checked = match status.last_checked.map(local_day) {
            Some(date) => format!("last checked {date}"),
            None => "not checked yet".into(),
        };
        let installed = format!("You have version {current}, {checked}.");
        let (headline, text, notes) = match &status.state {
            AppUpdateState::NotConfigured => (format!("Version {current}"), "This build is not updated.".into(), None),
            AppUpdateState::UpToDate => (
                "UDM is up to date".into(),
                match status.last_checked.map(local_day) {
                    Some(date) => format!("Last checked {date}."),
                    None => "Not checked yet.".into(),
                },
                None,
            ),
            AppUpdateState::Available { version, notes, bytes } => (
                format!("Version {version} is available, {} to download", format::bytes(*bytes)),
                installed,
                Some(notes),
            ),
            AppUpdateState::ReadyToInstall { version, notes } => (
                format!("Version {version} is ready"),
                format!("It is installed when you quit UDM. Until then you have version {current}."),
                Some(notes),
            ),
        };
        let store = crate::app::store(cx);
        let job = self.job.as_ref().and_then(|watch| store.read(cx).job(watch.id()));
        let working = self.working.map(|asked| job.map_or(asked, |job| work_of(job, asked)));
        let busy = working.is_some();
        let described = format!("{headline}. {text}");
        let line = match working {
            // A check takes a moment: this is said where the result will be.
            Some(Work::Check) => LiveRegion::new("app-update-checking", "Checking for updates…").into_any_element(),
            _ => text.into_any_element(),
        };
        let download = (working == Some(Work::Install)).then(|| {
            let done = share(job);
            let words = |text: AnyElement| div().text_support().text_color(t.fg_muted).child(text);
            div()
                .flex()
                .items_center()
                .gap(dp(12.0))
                .child(words(LiveRegion::new("app-update-loading", "Downloading the update").into_any_element()))
                .child(div().flex_1())
                .child(SmallSeam::new("app-progress", Some(done), "The update of UDM"))
                .child(words(format!("{}%", (done * 100.0) as u32).into_any_element()).tabular().min_w(dp(36.0)))
        });
        let install = matches!(status.state, AppUpdateState::Available { .. }).then(|| {
            Button::new("install-app")
                .primary()
                .caption("Download and install")
                .main_off(busy, &tokens(cx))
                .on_click(cx.listener(|update, _, window, cx| update.start(Work::Install, window, cx)))
        });
        // Closing leaves UDM in the tray, perhaps for weeks.
        let quit = matches!(status.state, AppUpdateState::ReadyToInstall { .. }).then(|| {
            Button::new("quit-and-install")
                .primary()
                .caption("Quit and install")
                .main_off(busy, &tokens(cx))
                .on_click(|_, window, cx| crate::nav::quit(window, cx))
        });
        let check = (!matches!(status.state, AppUpdateState::NotConfigured)).then(|| {
            Button::new("check-app")
                .caption("Check now")
                .off(busy, &tokens(cx))
                .on_click(cx.listener(|update, _, window, cx| update.start(Work::Check, window, cx)))
        });
        div()
            .id("app-update")
            .role(Role::Group)
            .aria_label(described)
            .flex()
            .flex_col()
            .gap(dp(12.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(dp(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(dp(220.0))
                            .child(div().text_body().font_weight(FontWeight::MEDIUM).child(headline))
                            .child(div().text_support().text_color(t.fg_muted).child(line)),
                    )
                    .child(div().flex().flex_none().gap(dp(8.0)).children(check).children(install).children(quit)),
            )
            .children(notes.filter(|notes| !notes.is_empty()).map(|notes| {
                div()
                    .child(div().text_small().text_color(t.fg_muted).child("What is new"))
                    .child(div().text_body().child(notes.clone()))
            }))
            .children(download)
            .into_any_element()
    }

    fn choices(settings: &Settings, early: bool, cx: &App) -> [AnyElement; 2] {
        let policies = [
            (AppUpdatePolicy::Notify, "Tell me"),
            (AppUpdatePolicy::Download, "Download it"),
            (AppUpdatePolicy::Never, "Don't look"),
        ];
        let policy = choices("When there is an update", &policies, settings.app_updates, |value, _, cx| {
            change(cx, |settings| settings.app_updates = value)
        });
        let help = (settings.app_updates == AppUpdatePolicy::Download).then(|| "Installed when you quit UDM.".into());
        // There are three channels, but only one question: finished versions, or what
        // comes next as well. Until somebody answers it, it is as the running version
        // has it.
        let follows = settings.app_channel.map_or(early, |channel| channel != Channel::Stable);
        let early = toggle("Get early versions", follows, |on, _, cx| {
            let channel = if on { Channel::Development } else { Channel::Stable };
            change(cx, |settings| settings.app_channel = Some(channel))
        });
        let risk = "For trying out what comes next. Can be less reliable.";
        [
            row("Get early versions", Some(risk.into()), early, cx).into_any_element(),
            row("When there is an update", help, policy, cx).into_any_element(),
        ]
    }
}

impl Render for AppUpdate {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let section = div().flex().flex_col().gap(dp(8.0));
        let status = match self.status.read(cx).value() {
            Loadable::Loading => return section.child(SkeletonRows::new(1)),
            Loadable::Failed(failure) => {
                let status = self.status.clone();
                return section.child(
                    ErrorNotice::new("app-status-error", failure.clone())
                        .on_retry(move |_, cx| status.update(cx, |status, cx| status.reload(cx))),
                );
            }
            Loadable::Ready(status) => status.clone(),
        };
        let mut content = vec![self.state_row(&status, cx)];
        // Without updates there is nothing to choose.
        if let Some(settings) = current(cx).filter(|_| status.state != AppUpdateState::NotConfigured) {
            content.extend(Self::choices(&settings, status.early, cx));
        }
        let failure = self.failure.clone().map(|(work, failure)| {
            let update = cx.entity().downgrade();
            ErrorNotice::new("app-update-error", failure).on_retry(move |window, cx| {
                let _ = update.update(cx, |update, cx| update.start(work, window, cx));
            })
        });
        section.child(group(None, content, cx)).children(failure)
    }
}
