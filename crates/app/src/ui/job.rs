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

/// What a job does, with its subject: "Checking the files of Hollow Reach".
pub fn job_title(job: &JobInfo) -> String {
    let what = &job.subject;
    match job.kind {
        JobKind::Scan => format!("Reading the files of {what}"),
        JobKind::Check => format!("Checking the files of {what}"),
        JobKind::Preview => format!("Comparing versions of {what}"),
        JobKind::Download => format!("Downloading {what}"),
        JobKind::Upload => format!("Sending {what}"),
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
        (JobKind::Scan, _) => format!("Read the files of {what}"),
        (JobKind::Download, _) => format!("Downloaded {what}"),
        (JobKind::Upload, _) => format!("Sent {what}"),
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
