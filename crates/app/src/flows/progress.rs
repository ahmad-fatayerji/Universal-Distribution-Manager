//! One job up close, opened from Home, a folder or Activity. It says
//! what the job itself knows, and tries it again in place. Closing the dialog
//! does not stop the job.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use udm_api::{ErrorKind, Failure, JobId, JobState};

use super::parts::show_folder;
use super::run::{Expected, JobRun, RunEvent};
use crate::dialogs::{DialogView, close_button};
use crate::nav::{self, Dialog};
use crate::store::run_in;
use crate::theme::tokens;
use crate::ui::{ButtonExt as _, ErrorNotice, answer_footer, dialog_body};

pub struct ProgressDialog {
    run: Entity<JobRun>,
    /// While "Try again" is being asked for.
    retrying: Option<Task<()>>,
    /// Why it could not be started again.
    refused: Option<Failure>,
    close: FocusHandle,
    _events: Subscription,
}

fn follow(job: JobId, window: &mut Window, cx: &mut Context<ProgressDialog>) -> (Entity<JobRun>, Subscription) {
    let run = cx.new(|cx| JobRun::new(job, Expected::default(), window, cx));
    let events = cx.subscribe(&run, |_, _, _: &RunEvent, cx| cx.notify());
    (run, events)
}

impl ProgressDialog {
    pub fn new(job: JobId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (run, _events) = follow(job, window, cx);
        Self { run, retrying: None, refused: None, close: cx.focus_handle(), _events }
    }

    fn retry(&mut self, job: JobId, window: &mut Window, cx: &mut Context<Self>) {
        if self.retrying.is_some() {
            return;
        }
        self.refused = None;
        self.retrying = Some(run_in(
            window,
            cx,
            move |backend| backend.retry_job(job),
            |dialog, started, window, cx| {
                dialog.retrying = None;
                match started {
                    Ok(job) => {
                        (dialog.run, dialog._events) = follow(job, window, cx);
                        // The button that had the focus is gone.
                        dialog.close.focus(window, cx);
                    }
                    Err(failure) => dialog.refused = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }
}

impl DialogView for ProgressDialog {
    fn title(&self, cx: &App) -> SharedString {
        match self.run.read(cx).job() {
            Some(job) => crate::ui::job_title(job).into(),
            None => "Task".into(),
        }
    }

    fn footer(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let refused = self.refused.clone().map(|failure| ErrorNotice::new("retry-refused", failure));
        let run = self.run.read(cx);
        let active = run.is_active();
        let mut buttons = run.controls();
        if run.has_succeeded() {
            buttons.extend(run.job().and_then(|job| job.collection).map(|id| {
                Button::new("open-folder")
                    .caption("Open folder")
                    .on_click(move |_, window, cx| show_folder(id, window, cx))
            }));
        }
        let again = run.job().filter(|job| job.can_retry && !job.state.is_active()).map(|job| job.id);
        // An update that is no longer the same has to be looked at again first.
        let review = run.job().filter(|job| !job.can_retry).and_then(|job| match &job.state {
            JobState::Failed(failure) if failure.kind == ErrorKind::SourceChanged => {
                job.update.as_ref().map(|update| update.source.clone())
            }
            _ => None,
        });
        let close = close_button(run.leave_label()).track_focus(&self.close);
        let primary = again.is_some() || review.is_some();
        buttons.push(if active || primary { close } else { close.primary() });
        if let Some(job) = again {
            buttons.push(
                Button::new("retry")
                    .primary()
                    .caption("Try again")
                    .loading(self.retrying.is_some())
                    .main_off(self.retrying.is_some(), &tokens(cx))
                    .on_click(cx.listener(move |dialog, _, window, cx| dialog.retry(job, window, cx))),
            );
        }
        if let Some(source) = review {
            buttons.push(
                Button::new("review-again")
                    .primary()
                    .caption("Review changes")
                    .on_click(move |_, window, cx| nav::open_dialog(Dialog::Preview(source.clone()), window, cx)),
            );
        }
        answer_footer(refused, None, buttons, cx)
    }

    /// Not the first button: that one pauses the job.
    fn initial_focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.close.clone())
    }
}

impl Render for ProgressDialog {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        dialog_body().child(self.run.clone())
    }
}
