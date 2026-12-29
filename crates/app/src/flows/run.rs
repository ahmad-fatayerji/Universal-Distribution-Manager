//! One running job where it was started: how far it is, and then one sentence.
//! The owner keeps the entity, so a tick of progress is drawn from what is here
//! already.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{TestSupportExt as _, *};
use udm_api::{
    InstallSummary, JobId, JobInfo, JobKind, JobOutcome, JobState, LiveProgress, Phase, UpdateSource, format,
};

use super::parts::{headline, muted, outcome, say};
use crate::store::{JobWatch, perform};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{
    ButtonExt as _, ErrorNotice, JobProgressBar, Tone, cancelled_words, finished_news, icon, percent, phase_amounts,
    step_label,
};

/// What the owner knows about a job that the job itself does not say.
#[derive(Default)]
pub struct Expected {
    /// The sentence once it has worked, for example "Meridian is now V1.4.2".
    pub done: Option<SharedString>,
    /// Offers *Try again* on a failure and tells it as an event.
    pub retry: bool,
    /// It stands on a page, not in a dialog: how it ended is the big line, and
    /// its buttons are in place, as there is no button row.
    pub on_page: bool,
}

pub enum RunEvent {
    /// The job started, paused, finished or failed: the buttons change.
    State,
    /// "Try again" on a failure.
    Retry,
}

pub struct JobRun {
    job: Option<JobInfo>,
    expected: Expected,
    _watch: JobWatch,
}

impl EventEmitter<RunEvent> for JobRun {}

impl JobRun {
    pub fn new(id: JobId, expected: Expected, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let watch = JobWatch::new(id, window, cx, |run: &mut Self, job, _, cx| {
            let changed = run.job.as_ref().map(|old| std::mem::discriminant(&old.state))
                != Some(std::mem::discriminant(&job.state));
            run.job = Some(job.clone());
            if changed {
                cx.emit(RunEvent::State);
            }
            cx.notify();
        });
        let job = crate::app::store(cx).read(cx).job(id).cloned();
        Self { job, expected, _watch: watch }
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

    pub fn has_succeeded(&self) -> bool {
        self.outcome().is_some()
    }

    /// What the button says that closes a dialog around this.
    pub fn leave_label(&self) -> &'static str {
        match (self.is_active(), self.has_succeeded()) {
            (true, _) => "Hide",
            (_, true) => "Done",
            _ => "Close",
        }
    }

    /// Pause or resume, for a job that can do that.
    fn pause_button(&self) -> Option<Button> {
        let job = self.job.as_ref().filter(|job| job.state.is_active() && job.can_pause)?;
        let (id, paused) = (job.id, matches!(job.state, JobState::Paused(_)));
        Some(Button::new("run-pause").caption(if paused { "Resume" } else { "Pause" }).on_click(
            move |_, window, cx| {
                perform(window, cx, None, move |b| if paused { b.resume_job(id) } else { b.pause_job(id) });
            },
        ))
    }

    /// Cancel, while the job runs.
    fn cancel_button(&self) -> Option<Button> {
        let job = self.job.as_ref().filter(|job| job.state.is_active())?;
        let id = job.id;
        Some(
            Button::new("run-cancel")
                .caption("Cancel")
                .accessibility_label("Cancel this task")
                .disabled(!job.can_cancel)
                .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.cancel_job(id))),
        )
    }

    fn buttons(&self) -> impl Iterator<Item = Button> {
        self.pause_button().into_iter().chain(self.cancel_button())
    }

    /// Pause or resume and cancel, to put beside a dialog's own way out.
    pub fn controls(&self) -> Vec<Button> {
        if self.expected.on_page { Vec::new() } else { self.buttons().collect() }
    }

    /// What there is to say, and on a page the buttons beside it.
    fn beside_buttons(&self, said: impl IntoElement) -> Div {
        if self.expected.on_page { outcome(said, self.buttons()) } else { div().child(said) }
    }
}

/// Which version an install brings, for a task opened from elsewhere.
fn version_line(job: &JobInfo) -> Option<String> {
    let update = job.update.as_ref()?;
    // A change of profile or a restore keeps the version.
    let brings = matches!(update.source, UpdateSource::Version { .. } | UpdateSource::Patch { .. });
    brings.then(|| format!("To {}", update.to.title.as_deref().unwrap_or("an unknown version")))
}

/// The sentence for a finished install that was not previewed here.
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

/// What cancelling costs at this moment, where it costs anything.
fn cancel_warning(kind: JobKind, phase: Phase) -> Option<&'static str> {
    match kind {
        JobKind::Recovery => Some("Cancelling leaves the update unfinished."),
        JobKind::Download | JobKind::InstallPatch | JobKind::SwitchVersion | JobKind::SwitchProfile => {
            matches!(phase, Phase::Installing | Phase::KeepingHistory | Phase::CleaningUp)
                .then_some("Cancelling now puts every file back.")
        }
        _ => None,
    }
}

/// How much, how fast and how long, as one line.
fn details_line(live: &LiveProgress) -> String {
    let mut parts = Vec::new();
    parts.extend(phase_amounts(&live.progress));
    parts.extend(live.bytes_per_second.map(format::speed));
    parts.extend(live.seconds_left.map(|s| format!("{} left", format::duration(s))));
    parts.join(" · ")
}

/// What an install actually saved; nothing to say without a download.
fn saving_line(summary: &InstallSummary) -> Option<String> {
    let downloaded = format::bytes(summary.downloaded_bytes);
    // An original can take more than what changes, which is all that counts as
    // the size of a change of add-ons.
    match format::saved_percent(summary.downloaded_bytes, summary.full_size) {
        _ if summary.downloaded_bytes == 0 => None,
        Some(_) => Some(format!("{downloaded} downloaded instead of {}", format::bytes(summary.full_size))),
        None => Some(format!("{downloaded} downloaded")),
    }
}

/// A sentence with a small glyph, for how something ended.
fn ended(good: bool, text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let text: SharedString = text.into();
    let t = tokens(cx);
    let (glyph, tone) = if good { (Icons::Check, Tone::Success) } else { (Icons::TriangleAlert, Tone::Warning) };
    div()
        .id("ended")
        .role(Role::Status)
        .aria_label(text.clone())
        .flex()
        .items_start()
        .gap(dp(10.0))
        .child(div().h(dp(22.0)).flex().items_center().child(icon(glyph, 16.0, tone.color(&t))))
        .child(div().flex_1().min_w_0().text_card_title().child(text))
        .test_support()
}

impl JobRun {
    fn running(&self, job: &JobInfo, live: &LiveProgress, paused: bool, cx: &App) -> Div {
        let fraction = live.overall;
        let label = if paused { "Paused" } else { step_label(job.kind, live.progress.phase) };
        let warning = match job.can_cancel {
            true => cancel_warning(job.kind, live.progress.phase),
            false => Some("It cannot be cancelled right now."),
        };
        let details = if paused { String::new() } else { details_line(live) };
        div()
            .flex()
            .flex_col()
            .gap(dp(8.0))
            // Where the owner shows which version already, it is not said again.
            .children(version_line(job).filter(|_| self.expected.done.is_none()).map(|line| muted(line, cx)))
            .child(
                div()
                    .id("run-status")
                    .role(Role::Status)
                    // Without the percentage, which the bar tells: a screen
                    // reader would announce every step of it.
                    .aria_label(label)
                    .flex()
                    .items_center()
                    .gap(dp(12.0))
                    .text_section_title()
                    .child(div().flex_1().min_w_0().child(label))
                    .children(fraction.map(|done| div().tabular().child(percent(done)))),
            )
            .child(JobProgressBar::new("run-progress", fraction).tone(match paused {
                true => Tone::Neutral,
                false => Tone::Info,
            }))
            .child(self.beside_buttons(
                // Keeps its height without details, so that nothing below moves.
                div().min_h(dp(20.0)).child(muted(details, cx).tabular()).children(warning.map(|text| muted(text, cx))),
            ))
    }

    fn finished(&self, job: &JobInfo, cx: &mut Context<Self>) -> Div {
        let column = div().flex().flex_col().gap(dp(8.0));
        match &job.state {
            JobState::Completed(outcome) => {
                let news = finished_news(job).unwrap_or_else(|| ("Done".into(), true));
                let (title, good) = match self.expected.done.clone().or_else(|| installed_title(job)) {
                    Some(title) => (title, true),
                    None => (news.0.into(), news.1),
                };
                let more = match outcome {
                    JobOutcome::Installed(summary) => saving_line(summary),
                    _ => None,
                };
                let more = more.map(|line| say("run-saving", line).text_color(tokens(cx).fg_muted));
                if self.expected.on_page {
                    return column.gap(dp(4.0)).child(headline("ended", title)).children(more);
                }
                column.child(ended(good, title, cx)).children(more.map(|line| line.pl(dp(26.0))))
            }
            JobState::Failed(failure) => {
                let notice = ErrorNotice::new("run-error", failure.clone());
                column.child(notice.when(self.expected.retry, |notice| {
                    let (run, failed) = (cx.entity().downgrade(), job.id);
                    notice.on_retry(move |window, cx| {
                        // The new attempt takes its place in the list of tasks, so
                        // that it is not started a second time from there.
                        perform(window, cx, None, move |b| b.dismiss_job(failed));
                        let _ = run.update(cx, |_, cx| cx.emit(RunEvent::Retry));
                    })
                }))
            }
            _ => column.child(say("run-cancelled", format!("Cancelled. {}", cancelled_words(job.kind)))),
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
            JobState::Queued => self.beside_buttons(say("run-queued", "Waiting to start…")).into_any_element(),
            _ => self.finished(&job, cx).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{InstallSummary, JobKind, Phase};

    use super::{cancel_warning, saving_line};

    #[test]
    fn cancelling_is_explained_only_where_something_is_at_stake() {
        assert_eq!(cancel_warning(JobKind::Download, Phase::Downloading), None);
        assert!(cancel_warning(JobKind::Download, Phase::Installing).is_some_and(|text| text.contains("back")));
        // As long as it can be cancelled, nothing was removed.
        assert_eq!(cancel_warning(JobKind::CleanUp, Phase::CleaningUp), None);
    }

    #[test]
    fn a_saving_is_said_only_for_what_was_downloaded() {
        let mut summary = InstallSummary { downloaded_bytes: 1, full_size: 2048, ..InstallSummary::default() };
        assert_eq!(saving_line(&summary).as_deref(), Some("1 B downloaded instead of 2.0 KB"));
        summary.full_size = 0;
        assert_eq!(saving_line(&summary).as_deref(), Some("1 B downloaded"));
        summary.downloaded_bytes = 0;
        assert_eq!(saving_line(&summary), None);
    }
}
