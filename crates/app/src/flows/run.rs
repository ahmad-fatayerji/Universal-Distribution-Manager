//! One running job inside a dialog: its steps, progress and result. The dialog
//! keeps the entity, so a tick of progress is drawn from what is here already.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    InstallSummary, JobId, JobInfo, JobKind, JobOutcome, JobState, LiveProgress, Phase, Progress, UpdateSource, format,
};

use super::parts::{headline, say};
use crate::store::{JobWatch, perform};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{
    DataBar, ErrorNotice, JobProgressBar, Segment, Steps, Tone, VersionTitle, cancelled_words, finished_news, hint,
    percent, phase_amounts, step_label,
};

/// What an install is made of, known from its preview, so that the data bar can
/// move while it runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Plan {
    pub here: u64,
    pub download: u64,
    /// Brought along by a patch file.
    pub from_file: u64,
}

impl Plan {
    /// The split of an install. What need not be downloaded is here, except for
    /// what a patch file brings.
    pub fn of(source: &UpdateSource, full_size: u64, download_bytes: u64, reused_bytes: u64) -> Self {
        match source {
            UpdateSource::Patch { .. } => {
                let here = reused_bytes.min(full_size);
                Self { here, download: 0, from_file: full_size - here }
            }
            _ => {
                let download = download_bytes.min(full_size);
                Self { here: full_size - download, download, from_file: 0 }
            }
        }
    }

    pub fn bar(self, id: &'static str) -> DataBar {
        let bar = DataBar::new(id).here(self.here);
        // A legend entry of "0 B" would only be noise.
        let bar = if self.from_file > 0 { bar.other("From the patch file", self.from_file) } else { bar };
        if self.download > 0 { bar.download(self.download) } else { bar }
    }
}

/// What the dialog knows about a job that the job itself does not say.
#[derive(Default)]
pub struct Expected {
    pub plan: Option<Plan>,
    /// The headline once it has worked, for example "Meridian is now V1.4.2".
    pub done: Option<SharedString>,
    /// Offers *Try again* on a failure and tells it as an event.
    pub retry: bool,
}

pub enum RunEvent {
    /// The job started, paused, finished or failed: the footer changes.
    State,
    /// "Try again" on a failure.
    Retry,
}

pub struct JobRun {
    job: Option<JobInfo>,
    expected: Expected,
    /// How much of the download part is here. It only ever grows.
    downloaded: f32,
    _watch: JobWatch,
}

impl EventEmitter<RunEvent> for JobRun {}

impl JobRun {
    pub fn new(id: JobId, expected: Expected, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let watch = JobWatch::new(id, window, cx, |run: &mut Self, job, _, cx| {
            let changed = run.job.as_ref().map(|old| std::mem::discriminant(&old.state))
                != Some(std::mem::discriminant(&job.state));
            if let JobState::Running(live) | JobState::Paused(live) = &job.state {
                run.downloaded = run.downloaded.max(downloaded(&live.progress));
            }
            run.job = Some(job.clone());
            if changed {
                cx.emit(RunEvent::State);
            }
            cx.notify();
        });
        let job = crate::app::store(cx).read(cx).job(id).cloned();
        Self { job, expected, downloaded: 0.0, _watch: watch }
    }

    pub fn job(&self) -> Option<&JobInfo> {
        self.job.as_ref()
    }

    pub fn is_active(&self) -> bool {
        self.job.as_ref().is_none_or(|job| job.state.is_active())
    }

    pub fn outcome(&self) -> Option<&JobOutcome> {
        match &self.job.as_ref()?.state {
            JobState::Completed(outcome) => Some(outcome),
            _ => None,
        }
    }

    /// What is being installed, from the preview or from the job itself, so that
    /// a task opened from anywhere shows the same.
    fn plan(&self) -> Option<Plan> {
        self.expected.plan.or_else(|| {
            let update = self.job.as_ref()?.update.as_ref()?;
            Some(Plan::of(&update.source, update.full_size, update.download_bytes, update.reused_bytes))
        })
    }

    pub fn has_succeeded(&self) -> bool {
        self.outcome().is_some()
    }

    /// What the button says that closes the dialog.
    pub fn leave_label(&self) -> &'static str {
        match (self.is_active(), self.has_succeeded()) {
            (true, _) => "Continue in the background",
            (_, true) => "Done",
            _ => "Close",
        }
    }

    /// Pause or resume, for a job that can do that.
    pub fn pause_button(&self) -> Option<Button> {
        let job = self.job.as_ref().filter(|job| job.state.is_active() && job.can_pause)?;
        let (id, paused) = (job.id, matches!(job.state, JobState::Paused(_)));
        Some(
            Button::new("run-pause")
                .label(if paused { "Resume" } else { "Pause" })
                .icon(if paused { Icons::Play } else { Icons::Pause })
                .on_click(move |_, window, cx| {
                    perform(window, cx, None, move |b| if paused { b.resume_job(id) } else { b.pause_job(id) });
                }),
        )
    }

    /// Pause or resume and cancel, while the job runs. The dialog puts them
    /// beside its own way out.
    pub fn controls(&self) -> Vec<Button> {
        let Some(job) = self.job.as_ref().filter(|job| job.state.is_active()) else { return Vec::new() };
        let id = job.id;
        let cancel = Button::new("run-cancel")
            .label("Cancel")
            .accessibility_label("Cancel this task")
            .disabled(!job.can_cancel)
            .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.cancel_job(id)));
        self.pause_button().into_iter().chain([cancel]).collect()
    }
}

/// Which version an install brings.
fn version_line(job: &JobInfo) -> Option<Div> {
    let update = job.update.as_ref()?;
    // A change of profile or a restore keeps the version.
    let brings = matches!(update.source, UpdateSource::Version { .. } | UpdateSource::Patch { .. });
    brings.then(|| div().child(VersionTitle::new(update.to.clone()).wrap()))
}

/// The headline of a finished install that was not previewed in this dialog.
fn installed_title(job: &JobInfo) -> Option<SharedString> {
    let update = job.update.as_ref()?;
    let item = &job.subject;
    let title = match &update.source {
        UpdateSource::Version { .. } | UpdateSource::Patch { .. } => {
            format!("{item} is now {}", update.to.title.as_deref().unwrap_or("the version you chose"))
        }
        UpdateSource::Restore { .. } => format!("The files of {item} are restored"),
        UpdateSource::Profile { .. } => return None,
    };
    Some(title.into())
}

/// The fraction of the download that is here. What comes before it has fetched
/// nothing yet; what comes after it needed all of it.
fn downloaded(progress: &Progress) -> f32 {
    match progress.phase {
        Phase::Discovering | Phase::Scanning | Phase::Planning => 0.0,
        Phase::Downloading => progress.fraction().unwrap_or(0.0),
        _ => 1.0,
    }
}

/// The names of the steps of a job, and the one it is at.
fn steps(kind: JobKind, downloads: bool, phase: Phase) -> Option<(Vec<&'static str>, usize)> {
    if !matches!(kind, JobKind::Download | JobKind::SwitchVersion | JobKind::SwitchProfile | JobKind::InstallPatch) {
        return None;
    }
    let mut labels = vec!["Prepare", "Check", "Install"];
    if downloads {
        labels.insert(0, "Download");
    }
    let current = match phase {
        // Working out what is needed belongs to the first step, whichever that is.
        Phase::Discovering | Phase::Scanning | Phase::Planning => labels[0],
        Phase::Downloading => "Download",
        Phase::Verifying => "Check",
        Phase::Installing | Phase::KeepingHistory | Phase::CleaningUp => "Install",
        Phase::Compressing | Phase::Rebuilding => "Prepare",
    };
    let at = labels.iter().position(|label| *label == current).unwrap_or(0);
    Some((labels, at))
}

/// What cancelling does at this moment.
fn cancel_meaning(kind: JobKind, phase: Phase) -> &'static str {
    match kind {
        JobKind::CreatePatch | JobKind::Export => "Cancelling stops it. No unfinished file is left behind.",
        JobKind::CleanUp => "Cancelling stops it. What was already removed stays removed.",
        JobKind::Upload | JobKind::Share => "Cancelling stops the sending. Your files stay as they are.",
        JobKind::ImportPackage => "Cancelling stops it. The add-on is not added and your folder stays as it is.",
        JobKind::Scan | JobKind::Check | JobKind::Preview => "This only reads. Stopping it changes none of your files.",
        JobKind::Recovery => "Cancelling leaves the update unfinished. You can choose again later.",
        _ => match phase {
            Phase::Installing | Phase::KeepingHistory | Phase::CleaningUp => {
                "Files are being put in place. Cancelling now puts every one of them back."
            }
            _ => "Your folder has not been touched yet. Cancelling leaves it exactly as it is.",
        },
    }
}

/// Speed, time left and who is at the other end, as one line.
fn details_line(kind: JobKind, live: &LiveProgress) -> String {
    let progress = &live.progress;
    let mut parts = Vec::new();
    parts.extend(phase_amounts(progress));
    parts.extend(live.bytes_per_second.map(format::speed));
    parts.extend(live.seconds_left.map(|s| format!("{} left", format::duration(s))));
    if live.peers > 0 {
        let way = if matches!(kind, JobKind::Upload | JobKind::Share) { "to" } else { "from" };
        parts.push(format!("{way} {}", format::plural(live.peers.into(), "device", "devices")));
    }
    parts.join(" · ")
}

/// What an install actually saved, in a sentence.
fn saving_line(summary: &InstallSummary) -> String {
    if summary.downloaded_bytes == 0 {
        return "Nothing had to be downloaded.".into();
    }
    match format::saved_percent(summary.downloaded_bytes, summary.full_size) {
        Some(percent) => format!(
            "You downloaded {} instead of {}, {percent}% less.",
            format::bytes(summary.downloaded_bytes),
            format::bytes(summary.full_size)
        ),
        None => format!("You downloaded {}.", format::bytes(summary.downloaded_bytes)),
    }
}

/// The bar of a finished install. The same split as in the preview: all that was
/// not downloaded was here.
fn result_bar(plan: Option<Plan>, summary: &InstallSummary) -> DataBar {
    let from_file = plan.map_or(0, |plan| plan.from_file);
    let here = summary.full_size.saturating_sub(summary.downloaded_bytes).saturating_sub(from_file);
    let bar = Plan { here, from_file, download: 0 }.bar("run-result");
    match summary.downloaded_bytes {
        0 => bar,
        bytes => bar.part(Segment::Download, "Downloaded", bytes),
    }
}

impl JobRun {
    fn running(&self, job: &JobInfo, live: &LiveProgress, paused: bool, cx: &App) -> Div {
        let t = tokens(cx);
        let progress = &live.progress;
        let fraction = live.overall;
        let plan = self.plan();
        // A job opened from the library has no plan, but its kind says it downloads.
        let downloads = plan.map_or(job.kind == JobKind::Download, |plan| plan.download > 0);
        let step = steps(job.kind, downloads, progress.phase);
        let label = if paused { "Paused" } else { step_label(job.kind, progress.phase) };
        let done = fraction.map(percent).unwrap_or_default();
        let bar = plan.map(|plan| {
            let bar = plan.bar("run-data");
            if plan.download > 0 { bar.progress(Some(self.downloaded)) } else { bar }
        });
        let meaning = match job.can_cancel {
            true => cancel_meaning(job.kind, progress.phase),
            false => "It cannot be cancelled at this moment.",
        };
        let leaving = match job.kind.is_transfer() {
            true => "You can close this. It carries on, and Transfers shows how it goes.",
            false => "You can close this. It carries on, and the library shows how it goes.",
        };
        div()
            .flex()
            .flex_col()
            .children(version_line(job).map(|line| line.pb(dp(16.0))))
            .children(step.map(|(labels, at)| Steps::new(labels, at)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(dp(8.0))
                    .child(
                        div()
                            .id("run-status")
                            .role(Role::Status)
                            // Without the percentage, which the bar tells: a screen
                            // reader would announce every step of it.
                            .aria_label(label)
                            .flex()
                            .items_end()
                            .gap(dp(12.0))
                            .child(div().flex_1().min_w_0().pb(dp(2.0)).text_section_title().child(label))
                            .child(div().text_page_title().child(done)),
                    )
                    .child(JobProgressBar::new("run-progress", fraction).tone(match paused {
                        true => Tone::Neutral,
                        false => Tone::Info,
                    }))
                    .child(div().min_h(dp(19.0)).text_support().text_color(t.secondary).child(match paused {
                        true => "Nothing is lost. Resume when you like.".to_string(),
                        false => details_line(job.kind, live),
                    })),
            )
            .children(bar.map(|bar| div().pt(dp(16.0)).child(bar)))
            .child(div().pt(dp(16.0)).flex().flex_col().gap(dp(4.0)).child(hint(meaning, cx)).child(hint(leaving, cx)))
    }

    fn finished(&self, job: &JobInfo, cx: &mut Context<Self>) -> Div {
        let column = div().flex().flex_col().gap(dp(12.0)).children(version_line(job));
        match &job.state {
            JobState::Completed(outcome) => {
                let news = finished_news(job).unwrap_or_else(|| ("Done".into(), true));
                let (title, good) = match self.expected.done.clone().or_else(|| installed_title(job)) {
                    Some(title) => (title, true),
                    None => (news.0.into(), news.1),
                };
                let (icon, tone) =
                    if good { (Icons::CircleCheck, Tone::Success) } else { (Icons::TriangleAlert, Tone::Warning) };
                let column = column.child(headline(icon, tone, title, cx));
                match outcome {
                    JobOutcome::Installed(summary) => column
                        .child(say("run-saving", saving_line(summary)))
                        .child(result_bar(self.plan(), summary))
                        .when(!matches!(job.kind, JobKind::SwitchProfile), |column| {
                            column.child(hint(
                                match summary.kept_previous {
                                    true => {
                                        "The previous version is kept. You can go back to it from the Versions tab."
                                    }
                                    false => "The previous version was not kept.",
                                },
                                cx,
                            ))
                        }),
                    JobOutcome::PatchCreated(patch) => column.child(say(
                        "run-patch",
                        format!(
                            "It is {} instead of the full {}.",
                            format::bytes(patch.patch_bytes),
                            format::bytes(patch.full_size)
                        ),
                    )),
                    _ => column,
                }
            }
            JobState::Failed(failure) => {
                let notice = ErrorNotice::new("run-error", failure.clone());
                column.child(match self.expected.retry {
                    true => {
                        let run = cx.entity().downgrade();
                        notice.on_retry(move |_, cx| {
                            let _ = run.update(cx, |_, cx| cx.emit(RunEvent::Retry));
                        })
                    }
                    false => notice,
                })
            }
            _ => column
                .child(headline(Icons::Ban, Tone::Neutral, "Cancelled", cx))
                .child(say("run-cancelled", cancelled_words(job.kind))),
        }
    }
}

impl Render for JobRun {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(job) = self.job.clone() else {
            return say("run-starting", "Starting…").into_any_element();
        };
        match &job.state {
            JobState::Running(live) => self.running(&job, live, false, cx).into_any_element(),
            JobState::Paused(live) => self.running(&job, live, true, cx).into_any_element(),
            JobState::Queued => say("run-queued", "Waiting to start…").into_any_element(),
            _ => self.finished(&job, cx).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{InstallSummary, JobKind, Phase, Progress};

    use super::{cancel_meaning, downloaded, saving_line, steps};

    #[test]
    fn steps_follow_the_phase_and_skip_a_download_that_is_not_there() {
        assert_eq!(
            steps(JobKind::Download, true, Phase::Downloading),
            Some((vec!["Download", "Prepare", "Check", "Install"], 0))
        );
        // Before the download nothing has been done yet.
        assert_eq!(steps(JobKind::Download, true, Phase::Planning).map(|(_, at)| at), Some(0));
        assert_eq!(
            steps(JobKind::SwitchVersion, false, Phase::Installing),
            Some((vec!["Prepare", "Check", "Install"], 2))
        );
        assert_eq!(steps(JobKind::Scan, false, Phase::Scanning), None);
    }

    #[test]
    fn nothing_is_downloaded_before_the_download() {
        let at = |phase, done| {
            let progress = Progress { done_bytes: done, total_bytes: Some(100), ..Progress::new(phase) };
            downloaded(&progress)
        };
        assert_eq!(at(Phase::Planning, 100), 0.0);
        assert_eq!(at(Phase::Downloading, 25), 0.25);
        assert_eq!(at(Phase::Verifying, 10), 1.0);
    }

    #[test]
    fn cancelling_is_explained_for_the_moment() {
        assert!(cancel_meaning(JobKind::Download, Phase::Downloading).contains("not been touched"));
        assert!(cancel_meaning(JobKind::Download, Phase::Installing).contains("back"));
        assert!(cancel_meaning(JobKind::CleanUp, Phase::CleaningUp).contains("stays removed"), "nothing comes back");
    }

    #[test]
    fn the_saving_is_never_overstated() {
        let mut summary = InstallSummary { downloaded_bytes: 1, full_size: 1_000_000, ..InstallSummary::default() };
        assert!(saving_line(&summary).contains("99% less"));
        summary.downloaded_bytes = 0;
        assert_eq!(saving_line(&summary), "Nothing had to be downloaded.");
    }
}
