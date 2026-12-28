//! An update that was interrupted: finish it, or put everything back.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use udm_api::{Failure, InterruptedUpdate, RecoveryAction, TransactionId};

use super::parts::{muted, say, show_folder};
use super::request::JobRequest;
use super::run::{Expected, JobRun, RunEvent};
use crate::dialogs::{DialogView, close_button};
use crate::store::{StoreEvent, run_in};
use crate::theme::{dp, tokens};
use crate::ui::{ButtonExt as _, Disclosure, ErrorNotice, SkeletonRows, answer_footer, dialog_body, job_title};

enum Stage {
    Deciding,
    Running(Entity<JobRun>, RecoveryAction),
}

pub struct RecoveryDialog {
    transaction: TransactionId,
    stage: Stage,
    update: Option<InterruptedUpdate>,
    refused: Option<Failure>,
    /// The job asked for, while it is starting.
    request: Option<JobRequest>,
    _task: Option<Task<()>>,
    /// Has the focus while there is something to decide, so that Enter does not
    /// do it, and afterwards the button that closes.
    resting: FocusHandle,
    details: bool,
    _run_events: Option<Subscription>,
    _store: Subscription,
}

impl RecoveryDialog {
    pub fn new(transaction: TransactionId, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let find = move |cx: &App| {
            crate::app::store(cx).read(cx).interrupted().iter().find(|update| update.id == transaction).cloned()
        };
        let _store = cx.subscribe(&store, move |dialog, _, event: &StoreEvent, cx| {
            if matches!(event, StoreEvent::Library) {
                // The entry goes away once it is sorted out, here or elsewhere.
                dialog.update = find(cx);
                cx.notify();
            }
        });
        let update = find(cx);
        Self {
            transaction,
            stage: Stage::Deciding,
            update,
            refused: None,
            request: None,
            _task: None,
            resting: cx.focus_handle(),
            details: false,
            _run_events: None,
            _store,
        }
    }

    /// The update, while there is something to choose about it.
    fn undecided(&self) -> Option<&InterruptedUpdate> {
        self.update.as_ref().filter(|update| can_be_decided(update))
    }

    fn resolve(&mut self, action: RecoveryAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.is_some() {
            return;
        }
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        self.request = Some(request);
        self.refused = None;
        // The button that was pressed is off now and could not keep it.
        self.resting.focus(window, cx);
        let id = self.transaction;
        self._task = Some(run_in(
            window,
            cx,
            move |backend| backend.resolve_interrupted(id, action).map(|job| ticket.started(backend, job)),
            move |dialog, result, window, cx| {
                let request = dialog.request.take();
                match result {
                    Ok(job) => {
                        if let Some(request) = request {
                            request.settle();
                        }
                        let done = dialog.update.as_ref().map(|update| done_title(update, action).into());
                        let expected = Expected { done, retry: true, on_page: false };
                        let run = cx.new(|cx| JobRun::new(job, expected, window, cx));
                        dialog._run_events = Some(cx.subscribe_in(
                            &run,
                            window,
                            |dialog, _, event: &RunEvent, window, cx| match event {
                                RunEvent::State => cx.notify(),
                                RunEvent::Retry => {
                                    if let Stage::Running(_, action) = dialog.stage {
                                        dialog.stage = Stage::Deciding;
                                        dialog.resolve(action, window, cx);
                                    }
                                }
                            },
                        ));
                        dialog.stage = Stage::Running(run, action);
                        dialog.resting.focus(window, cx);
                    }
                    Err(failure) => dialog.refused = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }
}

/// Whether there is anything to choose. There is not when UDM's own record of
/// the update cannot be read.
fn can_be_decided(update: &InterruptedUpdate) -> bool {
    update.can_restore || update.can_continue
}

/// What the button that leads to this dialog says.
pub fn way_in(update: &InterruptedUpdate) -> &'static str {
    if can_be_decided(update) { "Resume or restore…" } else { "See details" }
}

/// The one to say where there is room for one: what can be decided goes first.
pub fn first_to_mention(updates: &[InterruptedUpdate]) -> Option<&InterruptedUpdate> {
    updates.iter().find(|update| can_be_decided(update)).or(updates.first())
}

/// The headline once it has worked.
fn done_title(update: &InterruptedUpdate, action: RecoveryAction) -> String {
    match action {
        RecoveryAction::Continue => format!("The update of {} is finished", update.item_name),
        RecoveryAction::Restore => format!("{} is back to how it was", update.item_name),
    }
}

impl DialogView for RecoveryDialog {
    fn title(&self, cx: &App) -> SharedString {
        match &self.stage {
            Stage::Deciding => "Update interrupted".into(),
            Stage::Running(run, _) => run.read(cx).job().map_or("Recovering".into(), |job| job_title(job).into()),
        }
    }

    fn footer(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = tokens(cx);
        let buttons = match &self.stage {
            Stage::Deciding => {
                let mut buttons = Vec::new();
                if let Some(update) = self.undecided() {
                    let button = |id: &'static str, label: &'static str, action| {
                        Button::new(id)
                            .label(label)
                            .off(self.request.is_some(), &t)
                            .on_click(cx.listener(move |dialog, _, window, cx| dialog.resolve(action, window, cx)))
                    };
                    if update.can_restore {
                        buttons.push(button("recovery-restore", "Put everything back", RecoveryAction::Restore));
                    }
                    if update.can_continue {
                        buttons
                            .push(button("recovery-finish", "Finish the update", RecoveryAction::Continue).primary());
                    }
                } else {
                    buttons.push(close_button("Close").track_focus(&self.resting));
                }
                buttons
            }
            Stage::Running(run, _) => {
                let run = run.read(cx);
                let active = run.is_active();
                let mut buttons = run.controls();
                if run.has_succeeded() {
                    buttons.extend(run.job().and_then(|job| job.collection).map(|id| {
                        Button::new("open-folder")
                            .label("Open folder")
                            .on_click(move |_, window, cx| show_folder(id, window, cx))
                    }));
                }
                let close = close_button(run.leave_label()).track_focus(&self.resting);
                buttons.push(if active { close } else { close.primary() });
                buttons
            }
        };
        let refused = self.refused.clone().map(|failure| ErrorNotice::new("recovery-error", failure));
        answer_footer(refused, None, buttons, cx)
    }

    /// Neither choice is taken by pressing Enter without looking. Closing decides
    /// nothing: the notice on Home stays.
    fn initial_focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.resting.clone())
    }
}

impl Render for RecoveryDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Stage::Running(run, _) = &self.stage {
            return dialog_body().child(run.clone());
        }
        let Some(update) = &self.update else {
            if crate::app::store(cx).read(cx).interrupted_is_loading() {
                return dialog_body().child(SkeletonRows::new(2));
            }
            return dialog_body()
                .child(say("recovery-gone", "This update is already sorted out. Nothing is left to do."));
        };
        let started = crate::ui::local_day(update.started).to_string();
        let what = match (update.can_continue, update.can_restore) {
            (false, false) => format!(
                "UDM cannot read its own record of the update of {}, so it can neither finish nor undo it. \
                 The files are left as they are.",
                update.item_name
            ),
            _ => format!("Updating {} stopped halfway. Your files are safe.", update.item_name),
        };
        let path = update.path.display().to_string();
        let details =
            Disclosure::new("recovery-details", "Details", self.details).on_toggle(cx.listener(|dialog, _, _, cx| {
                dialog.details = !dialog.details;
                cx.notify();
            }));
        let body = match self.undecided() {
            Some(_) => dialog_body().track_focus(&self.resting),
            None => dialog_body(),
        };
        body.child(say("recovery-calm", what)).child(
            div().flex().flex_col().child(details).children(
                self.details
                    .then(|| div().pl(dp(20.0)).child(muted(path, cx)).child(muted(format!("Started {started}"), cx))),
            ),
        )
    }
}
