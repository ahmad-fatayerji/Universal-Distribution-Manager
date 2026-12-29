//! Closing the window. While work is running it asks first and says what
//! closing does to it; then the engine brings every task to a safe point, off
//! the UI thread, before the window goes.

use std::time::Duration;

use futures::future::{Either, select};
use gpui_kit::component::WindowExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{JobInfo, JobKind, JobState, Phase};

use super::Shell;
use crate::desktop::{self, behaviour};
use crate::theme::{TextRole as _, tokens};
use crate::ui::{ConfirmSpec, confirm};

/// How many tasks are named one by one.
const NAMED: usize = 3;

/// Closing is over before this, unless something is being put back. A word that
/// flashes up and goes would only startle.
const AT_ONCE: Duration = Duration::from_millis(300);

/// The window on its way out.
pub(super) struct Closing {
    /// It takes long enough to say so.
    is_slow: bool,
    _task: Task<()>,
}

/// What closing does to this job, or `None` if it loses nothing that matters:
/// reading, comparing and sending start again by themselves or are asked anew,
/// and a safety copy goes on where it stopped.
fn loss(job: &JobInfo) -> Option<String> {
    let what = &job.subject;
    Some(match job.kind {
        JobKind::Scan | JobKind::Check | JobKind::Preview | JobKind::Upload | JobKind::KeepCopy => return None,
        JobKind::Download | JobKind::InstallPatch | JobKind::SwitchVersion | JobKind::SwitchProfile => format!(
            "The update of {what} stops. The folder is put back as it was, or you are asked to finish it next time."
        ),
        JobKind::Recovery => {
            format!("Repairing {what} stops. You are asked about it again next time.")
        }
        JobKind::CreatePatch => format!("The patch for {what} is not saved."),
        JobKind::ImportPackage => format!("The add-on {what} is not added."),
        JobKind::Export => format!("The file for {what} is not saved."),
        // The app looks for updates by itself, and whoever closes it then does not
        // even know.
        JobKind::AppUpdate => match &job.state {
            JobState::Running(live) if live.progress.phase == Phase::Downloading => {
                "The update of this app is not downloaded.".into()
            }
            _ => return None,
        },
        JobKind::Share | JobKind::CleanUp | JobKind::Invitation => {
            format!("\u{201c}{}\u{201d} stops unfinished.", crate::ui::job_title(job))
        }
    })
}

/// What the question says, or `None` if there is nothing to ask about.
fn question<'a>(jobs: impl Iterator<Item = &'a JobInfo>) -> Option<String> {
    let losses: Vec<String> = jobs.filter(|job| job.state.is_active()).filter_map(loss).collect();
    if losses.is_empty() {
        return None;
    }
    let others = losses.len().saturating_sub(NAMED);
    let mut text = losses.into_iter().take(NAMED).collect::<Vec<_>>().join(" ");
    if others > 0 {
        text.push_str(&format!(" {others} more {} as well.", if others == 1 { "stops" } else { "stop" }));
    }
    Some(text)
}

impl Shell {
    /// The engine is being closed, and the window goes when that is done.
    pub fn is_closing(&self) -> bool {
        self.closing.is_some()
    }

    /// Asked by the system before the window closes. `true` lets it.
    pub(super) fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.is_closing() {
            return false;
        }
        // It has to be answered first, as everywhere in Windows.
        if desktop::has_system_dialog(window) {
            window.activate_window();
            return false;
        }
        let when = crate::app::store(cx).read(cx).settings().ready().map(|settings| settings.when_closed);
        if behaviour::hides_when_closed(when.unwrap_or_default(), desktop::get(cx).tray.is_there()) {
            // Another program may ask one that is there already.
            if !self.hidden {
                self.hide(window, cx);
            }
            return false;
        }
        self.may_quit(window, cx)
    }

    /// *Quit UDM*, from the tray or from a page.
    pub fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_quit(window, cx) {
            window.remove_window();
        }
    }

    /// Asks first where work would be lost, and brings the window up for that.
    /// `true` if nothing is left to do but to close the window.
    fn may_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.is_closing() {
            return false;
        }
        let store = crate::app::store(cx);
        let asked = store.read(cx).jobs().ready().and_then(|jobs| question(jobs.iter()));
        match asked {
            Some(message) => {
                let shell = cx.weak_entity();
                let spec = ConfirmSpec {
                    title: "Quit while UDM is working?".into(),
                    message: message.into(),
                    action: "Quit UDM".into(),
                    destructive: true,
                };
                // It may be in the tray, or have been closed from the taskbar.
                self.show(window, cx);
                confirm(spec, window, cx, move |window, cx| {
                    let _ = shell.update(cx, |shell, cx| shell.close(window, cx));
                });
                false
            }
            // Sample data has no engine to wait for.
            None if self.lifecycle.is_none() => true,
            None => {
                self.close(window, cx);
                false
            }
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_all_dialogs(cx);
        let lifecycle = self.lifecycle.clone();
        let saving = self.saving.take();
        let _task = cx.spawn_in(window, async move |shell, cx| {
            let closed = cx.background_spawn(async move {
                if let Some(lifecycle) = lifecycle {
                    lifecycle.close();
                }
            });
            let patience = cx.background_executor().timer(AT_ONCE);
            if let Either::Right((_, closed)) = select(closed, patience).await {
                let _ = shell.update(cx, |shell, cx| {
                    shell.closing.iter_mut().for_each(|closing| closing.is_slow = true);
                    shell.tell_tray(cx);
                    cx.notify();
                });
                closed.await;
            }
            // It would end with the window, and with it the last change of the tabs.
            if let Some(saving) = saving {
                saving.await;
            }
            let _ = cx.update(|window, _| window.remove_window());
        });
        self.closing = Some(Closing { is_slow: false, _task });
        cx.notify();
    }

    /// Over the window while the tasks come to their safe points: nothing can be
    /// started any more.
    pub(super) fn closing_cover(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let is_slow = self.closing.as_ref()?.is_slow;
        let t = tokens(cx);
        let cover = div().id("closing").absolute().inset_0().occlude();
        Some(cover.when(is_slow, |cover| {
            let text = "Closing. Tasks are being stopped safely\u{2026}";
            cover
                .role(Role::Status)
                .aria_label(text)
                .flex()
                .items_center()
                .justify_center()
                .bg(t.bg.opacity(0.9))
                .text_body()
                .child(text)
        }))
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{JobId, JobInfo, JobKind, JobState, LiveProgress, Phase, Progress};

    use super::question;

    fn job(kind: JobKind, subject: &str, state: JobState) -> JobInfo {
        JobInfo {
            id: JobId::new(),
            kind,
            subject: subject.into(),
            collection: None,
            state,
            started: 0,
            finished: None,
            can_pause: false,
            can_cancel: true,
            can_retry: false,
            update: None,
            person: None,
        }
    }

    #[test]
    fn only_work_that_would_be_lost_is_asked_about() {
        let cheap = [JobKind::Scan, JobKind::Check, JobKind::Preview, JobKind::Upload, JobKind::KeepCopy]
            .map(|kind| job(kind, "Docs", JobState::Queued));
        assert_eq!(question(cheap.iter()), None);
        let finished = job(JobKind::CreatePatch, "Docs", JobState::Cancelled);
        assert_eq!(question([finished].iter()), None);
    }

    #[test]
    fn looking_for_an_update_of_the_app_holds_nobody_up() {
        let update = |phase| {
            let progress = Progress::new(phase);
            let live = LiveProgress { progress, overall: None, bytes_per_second: None, seconds_left: None, peers: 0 };
            question([job(JobKind::AppUpdate, "App update", JobState::Running(live))].iter())
        };
        assert_eq!(update(Phase::Planning), None);
        assert!(update(Phase::Downloading).is_some());
    }

    #[test]
    fn what_happens_is_said_for_each_and_the_rest_is_counted() {
        let jobs = [
            job(JobKind::SwitchVersion, "Game", JobState::Queued),
            job(JobKind::CreatePatch, "Docs", JobState::Queued),
            job(JobKind::Share, "Kit", JobState::Queued),
            job(JobKind::Export, "List", JobState::Queued),
        ];
        let said = question(jobs.iter()).expect("asked");
        assert!(said.contains("The update of Game stops") && said.contains("The patch for Docs is not saved."));
        assert!(said.contains("Sharing Kit") && said.ends_with("1 more stops as well."), "{said}");
    }
}
