use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Disableable as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    CheckReport, JobId, JobInfo, JobKind, JobOutcome, JobState, LiveProgress, Phase, Progress, RelPath, format,
};

use crate::store::{StoreEvent, perform};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::states::{details_button, details_text};
use crate::ui::{Tone, card};

/// What a job does, with its subject: "Checking the files of Hollow Reach".
pub fn job_title(job: &JobInfo) -> String {
    let what = &job.subject;
    match job.kind {
        JobKind::Scan => format!("Recording the files of {what}"),
        JobKind::Check => format!("Checking the files of {what}"),
        JobKind::Preview => format!("Comparing versions of {what}"),
        JobKind::Download => format!("Receiving {what}"),
        JobKind::Upload => format!("Sending {what}"),
        JobKind::InstallPatch => format!("Installing a patch for {what}"),
        JobKind::SwitchVersion => format!("Changing the version of {what}"),
        JobKind::SwitchProfile => format!("Switching the profile of {what}"),
        JobKind::CreatePatch => format!("Creating a patch for {what}"),
        JobKind::ImportPackage => format!("Adding the add-on {what}"),
        JobKind::Share => format!("Sharing {what}"),
        JobKind::CleanUp => "Freeing up space".into(),
        JobKind::Recovery => format!("Recovering {what}"),
        JobKind::Invitation => format!("Accepting the invitation {what}"),
        JobKind::Export => format!("Saving {what}"),
        JobKind::AppUpdate => "Updating this app".into(),
    }
}

pub fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Discovering => "Looking for files",
        Phase::Scanning => "Reading files",
        Phase::Planning => "Working out what changes",
        Phase::Compressing => "Packing",
        Phase::Downloading => "Downloading",
        Phase::Rebuilding => "Putting files together",
        Phase::Verifying => "Checking",
        Phase::Installing => "Putting files in place",
        Phase::KeepingHistory => "Keeping the previous version",
        Phase::CleaningUp => "Cleaning up",
    }
}

fn kind_icon(kind: JobKind) -> Icons {
    match kind {
        JobKind::Scan => Icons::ScanSearch,
        JobKind::Check => Icons::ShieldCheck,
        JobKind::Preview => Icons::GitCompare,
        JobKind::Download => Icons::Download,
        JobKind::Upload | JobKind::Share => Icons::Upload,
        JobKind::InstallPatch => Icons::PackageOpen,
        JobKind::SwitchVersion => Icons::ArrowLeftRight,
        JobKind::SwitchProfile => Icons::Layers,
        JobKind::CreatePatch => Icons::Package,
        JobKind::ImportPackage => Icons::PackagePlus,
        JobKind::CleanUp => Icons::BrushCleaning,
        JobKind::Recovery => Icons::RotateCcw,
        JobKind::Invitation => Icons::UserPlus,
        JobKind::Export => Icons::FileOutput,
        JobKind::AppUpdate => Icons::RefreshCw,
    }
}

/// A thin progress bar; without a fraction it shows an empty track.
#[derive(IntoElement)]
pub struct JobProgressBar {
    id: ElementId,
    fraction: Option<f32>,
    tone: Tone,
}

impl JobProgressBar {
    pub fn new(id: impl Into<ElementId>, fraction: Option<f32>) -> Self {
        Self { id: id.into(), fraction, tone: Tone::Info }
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

impl RenderOnce for JobProgressBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let fraction = self.fraction.unwrap_or(0.0).clamp(0.0, 1.0);
        let color = if self.tone == Tone::Info { t.primary } else { self.tone.color(&t) };
        div()
            .id(self.id)
            .role(Role::ProgressIndicator)
            .aria_label("Progress")
            .aria_numeric_value(f64::from(fraction * 100.0))
            .w_full()
            .h(dp(6.0))
            .rounded_full()
            .bg(t.border)
            .child(div().h_full().w(relative(fraction)).rounded_full().bg(color))
    }
}

/// The step a job is at. Data that moves is sent or received, as its kind says.
pub fn step_label(kind: JobKind, phase: Phase) -> &'static str {
    match (kind, phase) {
        (JobKind::Upload | JobKind::Share, Phase::Downloading) => "Sending",
        _ => phase_label(phase),
    }
}

/// `35%`, of the whole job.
pub fn percent(done: f32) -> String {
    format!("{}%", (done * 100.0) as u32)
}

/// How much of the current phase is done, where that means something to a
/// person: what is read, moved or written. The other phases start again at zero,
/// which beside the overall percentage would only confuse.
pub fn phase_amounts(progress: &Progress) -> Option<String> {
    let counted = matches!(progress.phase, Phase::Scanning | Phase::Downloading | Phase::Compressing);
    let total = progress.total_bytes.filter(|total| counted && *total > 0)?;
    Some(format!("{} of {}", format::bytes(progress.done_bytes), format::bytes(total)))
}

fn live_line(kind: JobKind, live: &LiveProgress, paused: bool) -> String {
    let progress = &live.progress;
    let step = if paused { "Paused" } else { step_label(kind, progress.phase) };
    // The percentage is of the whole job, the amounts are of the step: apart, or
    // they seem to contradict each other.
    let mut parts: Vec<_> = live.overall.map(percent).into_iter().collect();
    parts.push(match phase_amounts(progress) {
        Some(amounts) => format!("{step} {amounts}"),
        None => step.into(),
    });
    if !paused {
        parts.extend(live.bytes_per_second.map(format::speed));
        parts.extend(live.seconds_left.map(|s| format!("{} left", format::duration(s))));
        if live.peers > 0 {
            parts.push(format::plural(live.peers.into(), "device", "devices"));
        }
    }
    parts.join(" · ")
}

fn outcome_line(outcome: &JobOutcome) -> String {
    match outcome {
        JobOutcome::Installed(summary) if summary.downloaded_bytes == 0 => "Done. Nothing had to be downloaded.".into(),
        JobOutcome::Installed(summary) => match format::saved_percent(summary.downloaded_bytes, summary.full_size) {
            Some(percent) => format!(
                "Done. Downloaded {} instead of {}, {percent}% less.",
                format::bytes(summary.downloaded_bytes),
                format::bytes(summary.full_size)
            ),
            None => format!("Done. Downloaded {}.", format::bytes(summary.downloaded_bytes)),
        },
        JobOutcome::PatchCreated(patch) => format!(
            "Done. The patch is {} instead of {}.",
            format::bytes(patch.patch_bytes),
            format::bytes(patch.full_size)
        ),
        JobOutcome::Scanned { changed: false, .. } => "Done. Nothing has changed.".into(),
        JobOutcome::CleanedUp { freed_bytes } => format!("Done. Freed {}.", format::bytes(*freed_bytes)),
        JobOutcome::Checked(report) if report.is_healthy() => "Done. All files are as expected.".into(),
        JobOutcome::Checked(report) => format!("Done. {}.", damage(report)),
        _ => "Done.".into(),
    }
}

/// "2 files are different and 1 file is missing"
fn damage(report: &CheckReport) -> String {
    let count = |files: &[RelPath], one: &str, many: &str| {
        (!files.is_empty()).then(|| {
            let verb = if files.len() == 1 { one } else { many };
            format!("{} {verb}", format::plural(files.len() as u64, "file", "files"))
        })
    };
    let different = count(&report.modified, "is different", "are different");
    let missing = count(&report.missing, "is missing", "are missing");
    different.into_iter().chain(missing).collect::<Vec<_>>().join(" and ")
}

/// What it means that a job was cancelled.
pub fn cancelled_words(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Upload | JobKind::Share => "Sending has stopped. Your files stay as they are.",
        JobKind::CleanUp => "What was already removed stays removed.",
        JobKind::Recovery => "The update is still unfinished. You can choose again at any time.",
        _ => "Nothing was changed.",
    }
}

/// What a job is doing or how it ended, in one line.
pub fn job_status_line(job: &JobInfo) -> String {
    match &job.state {
        JobState::Queued => "Waiting to start".into(),
        JobState::Running(live) => live_line(job.kind, live, false),
        JobState::Paused(live) => live_line(job.kind, live, true),
        JobState::Completed(outcome) => outcome_line(outcome),
        JobState::Failed(failure) => format!("{}. {}", failure.title, failure.advice),
        JobState::Cancelled => format!("Cancelled. {}", cancelled_words(job.kind)),
    }
}

/// The news that a job has finished, as a sentence for a toast, and whether it
/// is good news. `None` where the page it was started from says it better.
pub fn finished_news(job: &JobInfo) -> Option<(String, bool)> {
    let JobState::Completed(outcome) = &job.state else { return None };
    let what = &job.subject;
    let text = match (job.kind, outcome) {
        (JobKind::Preview | JobKind::AppUpdate, _) => return None,
        (_, JobOutcome::Checked(report)) if !report.is_healthy() => {
            return Some((format!("{what}: {}", damage(report)), false));
        }
        (JobKind::Check, _) => format!("All files of {what} are as expected"),
        (JobKind::Scan, JobOutcome::Scanned { changed: false, .. }) => format!("Nothing has changed in {what}"),
        (JobKind::Scan, _) => format!("Recorded the files of {what}"),
        (JobKind::Download, _) => format!("Received {what}"),
        (JobKind::Upload, _) => format!("Sent {what}"),
        (JobKind::InstallPatch, _) => format!("Installed the patch for {what}"),
        (JobKind::SwitchVersion, _) => format!("Changed the version of {what}"),
        (JobKind::SwitchProfile, _) => format!("Switched the profile of {what}"),
        (JobKind::CreatePatch, _) => format!("Created a patch for {what}"),
        (JobKind::ImportPackage, _) => format!("Added the add-on {what}"),
        (JobKind::Share, _) => format!("Shared {what}"),
        (JobKind::CleanUp, JobOutcome::CleanedUp { freed_bytes }) => format!("Freed {}", format::bytes(*freed_bytes)),
        (JobKind::CleanUp, _) => "Freed up space".into(),
        (JobKind::Recovery, _) => format!("{what} is in order again"),
        (JobKind::Invitation, _) => format!("Accepted the invitation {what}"),
        (JobKind::Export, _) => format!("Saved {what}"),
    };
    Some((text, true))
}

/// One job as a card that follows its own progress: name, progress, what it is
/// doing or how it ended, and its controls. Create one per job and keep it.
pub struct JobRow {
    id: JobId,
    job: Option<JobInfo>,
    details: bool,
    _subscription: Subscription,
}

impl JobRow {
    pub fn new(id: JobId, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let _subscription = cx.subscribe(&store, |row, store, event: &StoreEvent, cx| {
            // `Jobs` as well: the list may have been loaded again.
            if matches!(event, StoreEvent::Job(id) if *id == row.id) || matches!(event, StoreEvent::Jobs) {
                row.job = store.read(cx).job(row.id).cloned();
                cx.notify();
            }
        });
        let job = store.read(cx).job(id).cloned();
        Self { id, job, details: false, _subscription }
    }

    fn controls(&self, job: &JobInfo, cx: &mut Context<Self>) -> Vec<Button> {
        let id = job.id;
        let mut controls = Vec::new();
        if let JobState::Failed(_) = &job.state {
            let label = if self.details { "Hide details" } else { "Details" };
            let name = format!("{label}: {}", job_title(job));
            controls.push(details_button(self.details).accessibility_label(name).on_click(cx.listener(
                |row, _, _, cx| {
                    row.details = !row.details;
                    cx.notify();
                },
            )));
        }
        if !job.state.is_active() {
            return controls;
        }
        if job.can_pause {
            let paused = matches!(job.state, JobState::Paused(_));
            let label = if paused { "Resume" } else { "Pause" };
            controls.push(
                Button::new("pause")
                    .label(label)
                    .accessibility_label(format!("{label}: {}", job.subject))
                    .icon(if paused { Icons::Play } else { Icons::Pause })
                    .on_click(move |_, window, cx| {
                        perform(window, cx, None, move |b| if paused { b.resume_job(id) } else { b.pause_job(id) });
                    }),
            );
        }
        controls.push(
            Button::new("cancel-job")
                .label("Cancel")
                .accessibility_label(format!("Cancel: {}", job.subject))
                .disabled(!job.can_cancel)
                .tooltip(match job.kind {
                    JobKind::Upload | JobKind::Share => "Cancelling stops sending. Your files stay as they are.",
                    _ => "Cancelling puts everything back",
                })
                .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.cancel_job(id))),
        );
        controls
    }
}

impl Render for JobRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let Some(job) = &self.job else {
            return div().into_any_element();
        };
        let (icon, tone, fraction) = match &job.state {
            JobState::Queued => (Icons::Hourglass, Tone::Neutral, None),
            JobState::Running(live) => (kind_icon(job.kind), Tone::Info, live.overall),
            JobState::Paused(live) => (Icons::Pause, Tone::Neutral, live.overall),
            JobState::Completed(_) => (Icons::CircleCheck, Tone::Success, None),
            JobState::Failed(_) => (Icons::CircleAlert, Tone::Danger, None),
            JobState::Cancelled => (Icons::Ban, Tone::Neutral, None),
        };
        let title = job_title(job);
        let status = job_status_line(job);
        let failure = match &job.state {
            JobState::Failed(failure) if self.details => Some(details_text(failure, cx)),
            _ => None,
        };
        let controls = self.controls(job, cx);
        card(cx)
            .id(("job", self.id.0.as_u128() as u64))
            .role(Role::Group)
            .aria_label(format!("{title}. {status}"))
            .p(dp(16.0))
            .gap(dp(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(dp(12.0))
                    .child(Icon::new(icon).flex_none().size(dp(20.0)).text_color(tone.color(&t)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_item_name().child(title))
                            .child(div().text_support().text_color(t.secondary).child(status)),
                    )
                    .child(div().flex().flex_none().gap(dp(8.0)).children(controls)),
            )
            .when(job.state.is_active(), |row| row.child(JobProgressBar::new("progress", fraction).tone(tone)))
            .children(failure)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{CheckReport, JobId, JobInfo, JobKind, JobOutcome, JobState, RelPath};

    use super::{damage, finished_news};

    fn finished(kind: JobKind, outcome: JobOutcome) -> JobInfo {
        JobInfo {
            id: JobId::new(),
            kind,
            subject: "Hollow Reach".into(),
            collection: None,
            state: JobState::Completed(outcome),
            started: 0,
            finished: Some(1),
            can_pause: false,
            can_cancel: false,
            can_retry: false,
            update: None,
        }
    }

    #[test]
    fn a_check_that_found_damage_is_not_good_news() {
        let file = |name: &str| RelPath::parse(name).expect("valid");
        let report = CheckReport {
            modified: vec![file("a.dat"), file("b.dat")],
            missing: vec![file("c.dat")],
            ..CheckReport::default()
        };
        assert_eq!(damage(&report), "2 files are different and 1 file is missing");
        let (text, good) = finished_news(&finished(JobKind::Check, JobOutcome::Checked(report))).expect("news");
        assert!(!good && text.starts_with("Hollow Reach: 2 files"));
        let healthy = JobOutcome::Checked(CheckReport::default());
        assert_eq!(
            finished_news(&finished(JobKind::Check, healthy)),
            Some(("All files of Hollow Reach are as expected".into(), true))
        );
        assert_eq!(finished_news(&finished(JobKind::Preview, JobOutcome::Done)), None);
    }
}
