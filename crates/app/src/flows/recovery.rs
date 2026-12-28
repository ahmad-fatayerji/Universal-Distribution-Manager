//! An update that was interrupted: finish it, or put everything back.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Icon};
use gpui_kit::*;
use udm_api::{CalendarDate, Failure, InterruptedUpdate, RecoveryAction, TransactionId};

use super::parts::{say, view_folder};
use super::request::JobRequest;
use super::run::{Expected, JobRun, RunEvent};
use crate::dialogs::{DialogView, close_button};
use crate::store::{StoreEvent, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ErrorNotice, KeyValueList, SkeletonRows, answer_footer, card, dialog_body, hint, job_title};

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
    later: FocusHandle,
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
            later: cx.focus_handle(),
            _run_events: None,
            _store,
        }
    }

    fn resolve(&mut self, action: RecoveryAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.is_some() {
            return;
        }
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        self.request = Some(request);
        self.refused = None;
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
                        let expected = Expected { done, retry: true, plan: None };
                        let run = cx.new(|cx| JobRun::new(job, expected, window, cx));
                        dialog._run_events = Some(cx.subscribe_in(
                            &run,
                            window,
                            |dialog, _, event: &RunEvent, window, cx| match event {
                                RunEvent::State => cx.notify(),
                                RunEvent::Retry => {
                                    if let Stage::Running(_, action) = dialog.stage {
                                        // The button that was pressed goes away.
                                        dialog.later.focus(window, cx);
                                        dialog.stage = Stage::Deciding;
                                        dialog.resolve(action, window, cx);
                                    }
                                }
                            },
                        ));
                        dialog.stage = Stage::Running(run, action);
                        dialog.later.focus(window, cx);
                    }
                    Err(failure) => dialog.refused = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }
}

/// The headline once it has worked.
fn done_title(update: &InterruptedUpdate, action: RecoveryAction) -> String {
    match action {
        RecoveryAction::Continue => format!("The update of {} is finished", update.item_name),
        RecoveryAction::Restore => format!("{} is back to how it was", update.item_name),
    }
}

/// What each button does, in the order of the buttons. Text only: a frame would
/// look as if it could be pressed.
fn choices(update: &InterruptedUpdate, cx: &App) -> Div {
    let t = tokens(cx);
    let choice = |icon: Icons, title: &'static str, text: &'static str| {
        div().flex().gap(dp(12.0)).child(Icon::new(icon).flex_none().size(dp(20.0)).text_color(t.secondary)).child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_body().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(hint(text, cx)),
        )
    };
    let restore = update.can_restore.then(|| {
        choice(
            Icons::RotateCcw,
            "Put everything back",
            "The folder returns to exactly how it was before the update started.",
        )
    });
    let finish = update.can_continue.then(|| {
        choice(
            Icons::Play,
            "Finish the update",
            "Carries on where it stopped. Data you already have is not fetched again.",
        )
    });
    div().flex().flex_col().gap(dp(12.0)).children(restore).children(finish)
}

impl DialogView for RecoveryDialog {
    fn title(&self, cx: &App) -> SharedString {
        match &self.stage {
            Stage::Deciding => match &self.update {
                Some(update) => format!("An update of {} was interrupted", update.item_name).into(),
                None => "Interrupted update".into(),
            },
            Stage::Running(run, _) => run.read(cx).job().map_or("Recovering".into(), |job| job_title(job).into()),
        }
    }

    fn footer(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let buttons = match &self.stage {
            Stage::Deciding => {
                let mut buttons = vec![
                    close_button(if self.update.is_some() { "Decide later" } else { "Close" }).track_focus(&self.later),
                ];
                if let Some(update) = &self.update {
                    let button = |id: &'static str, label: &'static str, action| {
                        Button::new(id)
                            .label(label)
                            .disabled(self.request.is_some())
                            .on_click(cx.listener(move |dialog, _, window, cx| dialog.resolve(action, window, cx)))
                    };
                    if update.can_restore {
                        buttons.push(button("recovery-restore", "Put everything back", RecoveryAction::Restore));
                    }
                    if update.can_continue {
                        buttons
                            .push(button("recovery-finish", "Finish the update", RecoveryAction::Continue).primary());
                    }
                }
                buttons
            }
            Stage::Running(run, _) => {
                let run = run.read(cx);
                let active = run.is_active();
                let mut buttons = run.controls();
                if run.has_succeeded() {
                    buttons.extend(run.job().and_then(|job| job.collection).map(view_folder));
                }
                let close = close_button(run.leave_label()).track_focus(&self.later);
                buttons.push(if active { close } else { close.primary() });
                buttons
            }
        };
        let refused = self.refused.clone().map(|failure| ErrorNotice::new("recovery-error", failure));
        answer_footer(refused, None, buttons, cx)
    }

    /// Neither choice is taken by pressing Enter without looking.
    fn initial_focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.later.clone())
    }

    fn width(&self) -> f32 {
        560.0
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
        let started = CalendarDate::from_unix(update.started).map(|date| date.to_string()).unwrap_or_default();
        dialog_body()
            .child(say(
                "recovery-calm",
                "It stopped before it was finished, for example because the PC was turned off. Your files are safe: \
                 the app kept everything it needs to go either way.",
            ))
            .child(choices(update, cx))
            .child(
                card(cx).p(dp(12.0)).child(
                    KeyValueList::new().row("Folder", update.path.display().to_string()).row("Started", started),
                ),
            )
            .child(hint(
                match (update.can_continue, update.can_restore) {
                    (false, false) => "Neither is possible right now. Keep the folder where it is and try again later.",
                    _ => "You can also decide later. Until then this folder cannot be changed.",
                },
                cx,
            ))
    }
}
