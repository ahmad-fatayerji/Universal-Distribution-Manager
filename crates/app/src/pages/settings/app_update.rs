//! Updates of the app itself: which version this is, whether there is another,
//! and getting it.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::{Disableable as _, Icon};
use gpui_kit::*;
use udm_api::{
    AppUpdatePolicy, AppUpdateState, AppUpdateStatus, CalendarDate, Channel, Failure, JobId, JobInfo, JobKind,
    JobState, Settings, format,
};

use super::controls::choices;
use super::{change, current};
use crate::store::{JobWatch, Loadable, Loaded, StoreEvent, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ErrorNotice, JobProgressBar, Section, SettingRow, SkeletonRows, Tone, rows};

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
        Some(JobState::Running(live) | JobState::Paused(live)) => live.progress.fraction().unwrap_or_default(),
        _ => 0.0,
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
            jobs.iter().find(|job| job.kind == JobKind::AppUpdate && job.state.is_active()).map(|job| job.id)
        });
        let mut update = Self { status, working: None, starting: None, job: None, failure: None, _subscriptions };
        if let Some(job) = running {
            update.follow(job, Work::Install, window, cx);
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
        let checked = match status.last_checked.and_then(CalendarDate::from_unix) {
            Some(date) => format!("last checked {date}"),
            None => "not checked yet".into(),
        };
        let installed = format!("You have version {current}, {checked}.");
        let (icon, tone, headline, text, notes) = match &status.state {
            AppUpdateState::NotConfigured => (
                Icons::Info,
                Tone::Neutral,
                format!("Version {current}"),
                "This build does not receive updates.".into(),
                None,
            ),
            AppUpdateState::UpToDate => (
                Icons::CircleCheck,
                Tone::Success,
                format!("Version {current} is the latest"),
                match status.last_checked.and_then(CalendarDate::from_unix) {
                    Some(date) => format!("Last checked {date}."),
                    None => "Not checked yet.".into(),
                },
                None,
            ),
            AppUpdateState::Available { version, notes, bytes } => (
                Icons::CircleArrowUp,
                Tone::Info,
                format!("Version {version} is available, {} to download", format::bytes(*bytes)),
                installed,
                Some(notes),
            ),
            AppUpdateState::ReadyToInstall { version, notes } => (
                Icons::CircleCheck,
                Tone::Success,
                format!("Version {version} is ready"),
                format!("It is installed when you close the app. Until then you have version {current}."),
                Some(notes),
            ),
        };
        let busy = self.working.is_some();
        let described = format!("{headline}. {text}");
        let line = match self.working {
            // A check takes a moment: this is said where the result will be.
            Some(Work::Check) => LiveRegion::new("app-update-checking", "Checking for updates…").into_any_element(),
            _ => text.into_any_element(),
        };
        let download = (self.working == Some(Work::Install)).then(|| {
            let job = self.job.as_ref().and_then(|watch| crate::app::store(cx).read(cx).job(watch.id()));
            let done = share(job);
            div()
                .ml(dp(32.0))
                .flex()
                .flex_col()
                .gap(dp(6.0))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_support()
                        .text_color(t.secondary)
                        .child(LiveRegion::new("app-update-loading", "Downloading the update"))
                        .child(div().tabular().child(format!("{}%", (done * 100.0) as u32))),
                )
                .child(JobProgressBar::new("app-progress", Some(done)))
        });
        let install = matches!(status.state, AppUpdateState::Available { .. }).then(|| {
            Button::new("install-app")
                .primary()
                .label("Download and install")
                .disabled(busy)
                .on_click(cx.listener(|update, _, window, cx| update.start(Work::Install, window, cx)))
        });
        let check = (!matches!(status.state, AppUpdateState::NotConfigured)).then(|| {
            Button::new("check-app")
                .label("Check now")
                .disabled(busy)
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
                    .child(Icon::new(icon).flex_none().size(dp(20.0)).text_color(tone.color(&t)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(dp(220.0))
                            .child(div().text_body().font_weight(FontWeight::MEDIUM).child(headline))
                            .child(div().text_support().text_color(t.secondary).child(line)),
                    )
                    .child(div().flex().flex_none().gap(dp(8.0)).children(check).children(install)),
            )
            .children(notes.filter(|notes| !notes.is_empty()).map(|notes| {
                div()
                    .ml(dp(32.0))
                    .child(div().text_badge().text_color(t.secondary).child("What is new"))
                    .child(div().text_body().child(notes.clone()))
            }))
            .children(download)
            .into_any_element()
    }

    fn choices(settings: &Settings, cx: &App) -> [AnyElement; 2] {
        let policies = [
            (AppUpdatePolicy::Notify, "Tell me"),
            (AppUpdatePolicy::Download, "Download it"),
            (AppUpdatePolicy::Never, "Don't look"),
        ];
        let policy = choices(
            "When there is an update",
            &policies,
            Some(settings.app_updates),
            |value, _, cx| change(cx, |settings| settings.app_updates = value),
            cx,
        );
        let help = match settings.app_updates {
            AppUpdatePolicy::Notify => "You decide when to download it.",
            AppUpdatePolicy::Download => "It is downloaded in the background and installed when you close the app.",
            AppUpdatePolicy::Never => "The app looks for updates only when you press Check now.",
        };
        let channels =
            [(Channel::Stable, "Stable"), (Channel::Development, "Development"), (Channel::Nightly, "Nightly")];
        let channel = choices(
            "Channel",
            &channels,
            Some(settings.app_channel),
            |value, _, cx| change(cx, |settings| settings.app_channel = value),
            cx,
        );
        [
            SettingRow::new("When there is an update", policy).help(help).into_any_element(),
            SettingRow::new("Channel", channel)
                .help("Development and Nightly get changes sooner and can be less reliable.")
                .into_any_element(),
        ]
    }
}

impl Render for AppUpdate {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let section = Section::new("App updates");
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
            content.extend(Self::choices(&settings, cx));
        }
        let failure = self.failure.clone().map(|(work, failure)| {
            let update = cx.entity().downgrade();
            ErrorNotice::new("app-update-error", failure).on_retry(move |window, cx| {
                let _ = update.update(cx, |update, cx| update.start(work, window, cx));
            })
        });
        section.child(rows(content, cx)).children(failure)
    }
}
