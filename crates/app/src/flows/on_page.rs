//! A job that a page built on the folder shows itself: what its seam does, and the
//! words and buttons below it. The page keeps a [`crate::store::JobWatch`], so that
//! no toast says the same, and reads the job from the store.

use gpui_kit::component::button::Button;
use gpui_kit::{App, SharedString};
use udm_api::{JobInfo, JobState, Phase};

use super::run::cancel_warning;
use crate::store::perform;
use crate::theme::tokens;
use crate::ui::page::Foot;
use crate::ui::seam::SeamState;
use crate::ui::{ButtonExt as _, neutral_button, progress_line};

/// The seam of a page for a running job. The thread is only ever work that was
/// done: a job that waits or cannot say how far it is leaves the seam at rest.
pub fn seam(job: &JobInfo) -> SeamState {
    match &job.state {
        JobState::Running(live) => live.overall.map_or(SeamState::Rest, SeamState::Sewing),
        JobState::Paused(live) => live.overall.map_or(SeamState::Rest, SeamState::Paused),
        _ => SeamState::Rest,
    }
}

pub fn is_paused(job: &JobInfo) -> bool {
    matches!(job.state, JobState::Paused(_))
}

fn phase(job: &JobInfo) -> Option<Phase> {
    match &job.state {
        JobState::Running(live) | JobState::Paused(live) => Some(live.progress.phase),
        _ => None,
    }
}

/// What cancelling means, where that is not nothing.
pub fn costs(job: &JobInfo) -> Option<&'static str> {
    match (job.can_cancel, phase(job)) {
        (false, _) => Some("It cannot be cancelled right now."),
        (true, Some(phase)) => cancel_warning(job.kind, phase),
        (true, None) => None,
    }
}

/// How far it is, and what cancelling means.
pub fn words(job: &JobInfo) -> String {
    let line = progress_line(job);
    match costs(job) {
        Some(costs) if line.is_empty() => costs.into(),
        Some(costs) => format!("{line}. {costs}"),
        None => line,
    }
}

/// *Pause* or *Resume*, for work that can do that.
pub fn pause_button(job: &JobInfo) -> Option<Button> {
    let (id, paused) = (job.id, is_paused(job));
    let (name, label) = if paused { ("resume-work", "Resume") } else { ("pause-work", "Pause") };
    job.can_pause.then(|| {
        neutral_button(name, label).on_click(move |_, window, cx| {
            perform(window, cx, None, move |b| if paused { b.resume_job(id) } else { b.pause_job(id) });
        })
    })
}

pub fn cancel_button(job: &JobInfo, cx: &App) -> Button {
    let id = job.id;
    neutral_button("cancel-work", "Cancel")
        .accessibility_label("Cancel this task")
        .off(!job.can_cancel, &tokens(cx))
        .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.cancel_job(id)))
}

/// The foot of a page while its job runs.
pub fn foot(headline: impl Into<SharedString>, job: &JobInfo, cx: &App) -> Foot {
    let headline = if is_paused(job) { "Paused".into() } else { headline.into() };
    let foot = Foot::new(headline).line(words(job), cx);
    let foot = match pause_button(job) {
        Some(pause) => foot.button(pause),
        None => foot,
    };
    foot.button(cancel_button(job, cx))
}
