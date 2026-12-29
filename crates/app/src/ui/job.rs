//! What a job is called, what it is doing and how it ended, and its bar.

use gpui_kit::*;
use udm_api::{CheckReport, JobInfo, JobKind, JobOutcome, JobState, Phase, Progress, RelPath, format};

use crate::theme::{dp, tokens};
use crate::ui::Tone;

/// The engine's name for the task that moves what is kept to another folder.
const MOVING: &str = "Moving kept versions";

/// It is of the same kind as freeing up space, which it is not.
pub fn moves_kept_versions(job: &JobInfo) -> bool {
    job.kind == JobKind::CleanUp && job.subject == MOVING
}

/// Who gets something from here, which is forgotten with the next start.
pub fn who_gets(job: &JobInfo) -> &str {
    let name = job.person.as_ref().map(|who| who.name.as_str());
    name.filter(|name| !name.is_empty()).unwrap_or("Someone")
}

/// What a job does, with its subject: "Checking the files of Hollow Reach".
pub fn job_title(job: &JobInfo) -> String {
    let what = &job.subject;
    match job.kind {
        JobKind::Scan => format!("Reading the files of {what}"),
        JobKind::Check => format!("Checking the files of {what}"),
        JobKind::Preview => format!("Comparing versions of {what}"),
        JobKind::Download => format!("Getting {what}"),
        JobKind::Upload => format!("{} is getting {what}", who_gets(job)),
        JobKind::InstallPatch => format!("Installing a patch for {what}"),
        JobKind::SwitchVersion => format!("Changing the version of {what}"),
        JobKind::SwitchProfile => format!("Changing the add-ons of {what}"),
        JobKind::CreatePatch => format!("Creating a patch for {what}"),
        JobKind::ImportPackage => format!("Adding the add-on {what}"),
        JobKind::Share => format!("Sharing {what}"),
        JobKind::CleanUp if moves_kept_versions(job) => MOVING.into(),
        JobKind::CleanUp => "Freeing up space".into(),
        JobKind::KeepCopy => format!("Keeping a copy of {what}"),
        JobKind::Recovery => format!("Recovering {what}"),
        JobKind::Invitation => format!("Accepting the invitation: {what}"),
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

/// "4 minutes left"
pub fn time_left(seconds: u64) -> String {
    let left = match seconds.div_ceil(60) {
        0 | 1 => "less than a minute".to_string(),
        minutes if minutes < 60 => format!("{minutes} minutes"),
        _ => format::duration(seconds),
    };
    format!("{left} left")
}

/// The step a job is at and how much of that is done: "0.6 of 1.9 GB", "Reading
/// files, 12 of 48 GB", or only the step.
pub fn done_line(job: &JobInfo) -> String {
    let live = match &job.state {
        JobState::Running(live) | JobState::Paused(live) => live,
        JobState::Queued => return "Waiting".into(),
        _ => return String::new(),
    };
    let phase = live.progress.phase;
    // A safety copy says how much of the folder it has.
    if let (JobKind::KeepCopy, Some(total @ 1..)) = (job.kind, live.progress.total_bytes) {
        return format::amount(live.progress.done_bytes, total);
    }
    let amounts = phase_amounts(&live.progress).map(|_| {
        let done = format::bytes(live.progress.done_bytes);
        let total = format::bytes(live.progress.total_bytes.unwrap_or_default());
        // "0.6 of 1.9 GB": the unit once, if both share it.
        match (done.rsplit_once(' '), total.rsplit_once(' ')) {
            (Some((number, unit)), Some((_, other))) if unit == other => format!("{number} of {total}"),
            _ => format!("{done} of {total}"),
        }
    });
    match (amounts, phase) {
        (Some(amounts), Phase::Scanning) => format!("{}, {amounts}", phase_label(phase)),
        (Some(amounts), _) => amounts,
        (None, _) => step_label(job.kind, phase).to_string(),
    }
}

/// The same with the time that is left, as it stands beside a seam: "0.6 of
/// 1.9 GB, 4 minutes left".
pub fn progress_line(job: &JobInfo) -> String {
    let left = match &job.state {
        JobState::Running(live) => live.seconds_left.map(time_left),
        _ => None,
    };
    [Some(done_line(job)), left].into_iter().flatten().collect::<Vec<_>>().join(", ")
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
        let color = if self.tone == Tone::Info { t.accent } else { self.tone.color(&t) };
        div()
            .id(self.id)
            .role(Role::ProgressIndicator)
            .aria_label("Progress")
            .aria_numeric_value(f64::from(fraction * 100.0))
            .w_full()
            .h(dp(4.0))
            .rounded_full()
            .bg(t.border)
            .child(div().h_full().w(relative(fraction)).rounded_full().bg(color))
            .test_support()
    }
}

/// The step a job is at. What somebody else gets is not downloaded here.
pub fn step_label(kind: JobKind, phase: Phase) -> &'static str {
    match (kind, phase) {
        (JobKind::Upload | JobKind::Share, Phase::Downloading) => "On its way",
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
    Some(format::amount(progress.done_bytes, total))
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
        JobKind::Upload | JobKind::Share => "Your files stay as they are.",
        JobKind::Recovery => "The update is still unfinished. You can choose again at any time.",
        _ => "Nothing was changed.",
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
        (JobKind::Scan, _) => format!("Remembered the files of {what} as a version"),
        (JobKind::Download, _) => format!("Got {what}"),
        (JobKind::Upload, _) => format!("{} got {what}", who_gets(job)),
        (JobKind::InstallPatch, _) => format!("Installed the patch for {what}"),
        (JobKind::SwitchVersion, _) => format!("Changed the version of {what}"),
        (JobKind::SwitchProfile, _) => format!("Changed the add-ons of {what}"),
        (JobKind::CreatePatch, JobOutcome::NothingToPatch) => {
            format!("Both sides of {what} are identical, so there is no patch")
        }
        (JobKind::CreatePatch, JobOutcome::PatchCreated(patch)) => {
            format!("Patch created, {}", format::bytes(patch.patch_bytes))
        }
        (JobKind::CreatePatch, _) => format!("Created a patch for {what}"),
        (JobKind::ImportPackage, _) => format!("Added the add-on {what}"),
        (JobKind::Share, _) => format!("Shared {what}"),
        (JobKind::CleanUp, JobOutcome::CleanedUp { freed_bytes }) => format!("Freed {}", format::bytes(*freed_bytes)),
        (JobKind::CleanUp, _) if moves_kept_versions(job) => "Moved the kept versions".into(),
        (JobKind::CleanUp, _) => "Freed up space".into(),
        (JobKind::Recovery, _) => format!("{what} is in order again"),
        (JobKind::Invitation, _) => format!("Accepted the invitation: {what}"),
        (JobKind::Export, _) => format!("Saved {what}"),
        (JobKind::KeepCopy, _) => format!("Kept a copy of {what}"),
    };
    Some((text, true))
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use udm_api::{JobId, JobInfo, JobKind, JobState, LiveProgress, Phase, Progress};

    use super::progress_line;

    #[test]
    fn the_line_says_the_amount_where_it_means_something() {
        let mut job = JobInfo {
            id: JobId::new(),
            kind: JobKind::Download,
            subject: "Hollow Reach".into(),
            collection: None,
            person: None,
            state: JobState::Queued,
            started: 0,
            finished: None,
            can_pause: true,
            can_cancel: true,
            can_retry: false,
            update: None,
        };
        let running = |phase, seconds_left| {
            let progress = Progress { done_bytes: 600 << 20, total_bytes: Some(1900 << 20), ..Progress::new(phase) };
            JobState::Running(LiveProgress {
                progress,
                overall: Some(0.3),
                bytes_per_second: None,
                seconds_left,
                peers: 0,
            })
        };
        assert_eq!(progress_line(&job), "Waiting");
        job.state = running(Phase::Downloading, Some(230));
        assert_eq!(progress_line(&job), "600 MB of 1.9 GB, 4 minutes left");
        job.state = running(Phase::Installing, None);
        assert_eq!(progress_line(&job), "Putting files in place");
        job.state = running(Phase::Scanning, None);
        assert!(progress_line(&job).starts_with("Reading files, "));
    }
}
