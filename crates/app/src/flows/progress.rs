//! One job up close. Closing the dialog does not stop the job.

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::*;
use udm_api::JobId;

use super::parts::view_folder;
use super::run::{Expected, JobRun, RunEvent};
use crate::dialogs::{DialogView, close_button};
use crate::ui::{dialog_body, dialog_footer};

pub struct ProgressDialog {
    run: Entity<JobRun>,
    close: FocusHandle,
    _events: Subscription,
}

impl ProgressDialog {
    pub fn new(job: JobId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // No plan and no retry: a job alone does not say what it was asked to do.
        let run = cx.new(|cx| JobRun::new(job, Expected::default(), window, cx));
        let _events = cx.subscribe(&run, |_, _, _: &RunEvent, cx| cx.notify());
        Self { run, close: cx.focus_handle(), _events }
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
        let run = self.run.read(cx);
        let active = run.is_active();
        let mut buttons = run.controls();
        if run.has_succeeded() {
            buttons.extend(run.job().and_then(|job| job.collection).map(view_folder));
        }
        let close = close_button(run.leave_label()).track_focus(&self.close);
        buttons.push(if active { close } else { close.primary() });
        dialog_footer(None, buttons)
    }

    /// Not the first button: that one pauses the job.
    fn initial_focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.close.clone())
    }

    fn width(&self) -> f32 {
        560.0
    }
}

impl Render for ProgressDialog {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        dialog_body().child(self.run.clone())
    }
}
