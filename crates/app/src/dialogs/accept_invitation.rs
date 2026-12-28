//! Accepting an invitation: paste it, see who invites you, into what and as
//! what, and only then accept.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{ErrorKind, Failure, InvitationInfo, InvitationStanding, JobId, JobState, MAX_INVITATION_MESSAGE};

use super::{DialogView, close_button};
use crate::panels::people::sharing_is_off;
use crate::panels::people::{avatar, words};
use crate::store::{JobWatch, perform, run, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, ErrorNotice, FormField, Notice, answer_footer, dialog_footer, hint, text_input};

/// What the text in the field turned out to be.
enum Inspection {
    Nothing,
    /// *Paste* was pressed with no text to paste.
    NothingToPaste,
    Reading,
    /// Not an invitation, or only part of one.
    Damaged,
    Failed(Failure),
    Invitation(InvitationInfo),
}

enum Stage {
    Entering,
    /// Waiting for the other side to confirm.
    Waiting {
        job: JobId,
    },
    Accepted,
}

pub struct AcceptInvitationDialog {
    input: Entity<InputState>,
    inspection: Inspection,
    stage: Stage,
    /// Why accepting did not work.
    failure: Option<Failure>,
    accepting: bool,
    /// Kept to the end: as long as it lives, this dialog says how it went and
    /// not a toast as well.
    _watch: Option<JobWatch>,
    primary: FocusHandle,
    _inspecting: Option<Task<()>>,
    _accepting: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl AcceptInvitationDialog {
    pub fn new(text: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("udm1…"));
        let _subscriptions = vec![cx.subscribe(&input, |dialog: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                dialog.inspect(cx);
            }
        })];
        let mut dialog = Self {
            input,
            inspection: Inspection::Nothing,
            stage: Stage::Entering,
            failure: None,
            accepting: false,
            _watch: None,
            primary: cx.focus_handle(),
            _inspecting: None,
            _accepting: None,
            _subscriptions,
        };
        if let Some(text) = text {
            dialog.set_text(text, window, cx);
        }
        dialog
    }

    fn set_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if text.len() > MAX_INVITATION_MESSAGE {
            // Nor into the field, which would be busy with it for long.
            self._inspecting = None;
            self.inspection = Inspection::Damaged;
            cx.notify();
            return;
        }
        self.input.update(cx, |input, cx| input.set_value(text.trim().to_string(), window, cx));
        // Setting a value from code tells nobody.
        self.inspect(cx);
    }

    fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_string()
    }

    fn inspect(&mut self, cx: &mut Context<Self>) {
        self.failure = None;
        let text = self.text(cx);
        if text.is_empty() {
            self._inspecting = None;
            self.inspection = Inspection::Nothing;
            cx.notify();
            return;
        }
        self.inspection = Inspection::Reading;
        self._inspecting = Some(run(
            cx,
            move |b| b.inspect_invitation(&text),
            |dialog, result, cx| {
                dialog.inspection = match result {
                    Ok(info) => Inspection::Invitation(info),
                    Err(failure) if matches!(failure.kind, ErrorKind::Malformed | ErrorKind::LimitExceeded) => {
                        Inspection::Damaged
                    }
                    Err(failure) => Inspection::Failed(failure),
                };
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn usable(&self) -> Option<&InvitationInfo> {
        match &self.inspection {
            Inspection::Invitation(info) if !info.is_expired && info.standing == InvitationStanding::Acceptable => {
                Some(info)
            }
            _ => None,
        }
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.usable().is_none() || self.accepting || !matches!(self.stage, Stage::Entering) {
            return;
        }
        let text = self.text(cx);
        self.accepting = true;
        self.failure = None;
        self._accepting = Some(run_in(
            window,
            cx,
            move |b| b.accept_invitation(&text),
            |dialog, result, window, cx| {
                dialog.accepting = false;
                match result {
                    Ok(job) => {
                        let watch = JobWatch::new(job, window, cx, |dialog: &mut Self, info, _, cx| {
                            match &info.state {
                                JobState::Completed(_) => dialog.stage = Stage::Accepted,
                                JobState::Failed(failure) => {
                                    dialog.failure = Some(failure.clone());
                                    dialog.stage = Stage::Entering;
                                }
                                JobState::Cancelled => dialog.stage = Stage::Entering,
                                _ => {}
                            }
                            cx.notify();
                        });
                        dialog._watch = Some(watch);
                        dialog.stage = Stage::Waiting { job };
                    }
                    Err(failure) => dialog.failure = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match cx.read_from_clipboard().and_then(|item| item.text()).filter(|text| !text.trim().is_empty()) {
            Some(text) => self.set_text(text, window, cx),
            None => {
                self.inspection = Inspection::NothingToPaste;
                cx.notify();
            }
        }
    }

    fn details(&self, info: &InvitationInfo, cx: &App) -> Div {
        let what = match &info.group {
            Some(group) => format!("to join the group {group}"),
            None => "to be friends".into(),
        };
        // Among friends there are no roles.
        let role = info
            .group
            .is_some()
            .then(|| format!("{}. {}", words::role_name(info.role), words::role_ability(info.role)));
        let expires = words::day(info.expires).map_or_else(String::new, |day| day.to_string());
        div().flex().items_center().gap(dp(12.0)).child(avatar(&info.from, true, cx)).child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_item_name().child(format!("{} invites you {what}", info.from)))
                .children(role.map(|role| hint(format!("Your role: {role}"), cx)))
                .child(hint(format!("Valid until {expires}"), cx)),
        )
    }

    fn entering(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        // Its own line rather than the field's, which does not wrap a long sentence.
        let problem = match self.inspection {
            Inspection::Damaged => {
                Some("This is not a complete invitation. Copy the whole text your friend sent you, and paste it again.")
            }
            Inspection::NothingToPaste => Some("Nothing is copied yet. Copy the text your friend sent you first."),
            _ => None,
        };
        let problem = problem.map(|text| {
            div()
                .id("problem")
                .role(gpui_kit::Role::Alert)
                .aria_label(text)
                .text_support()
                .text_color(t.danger)
                .child(text)
        });
        let field = FormField::new("Invitation text");
        let field = if problem.is_some() { field } else { field.help("Paste the text your friend sent you.") };
        let field = field.child(
            div()
                .flex()
                .gap(dp(8.0))
                .child(div().flex_1().min_w_0().child(text_input(&self.input, "Invitation text")))
                .child(
                    Button::new("paste")
                        .caption("Paste")
                        .icon(Icons::ClipboardPaste)
                        .on_click(cx.listener(|dialog, _, window, cx| dialog.paste(window, cx))),
                ),
        );
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .child(div().flex().flex_col().gap(dp(4.0)).child(field).children(problem))
            .map(|body| match &self.inspection {
                Inspection::Invitation(info) if info.standing != InvitationStanding::Acceptable => {
                    let (title, why) = not_for_this_pc(info);
                    body.child(Notice::warning("standing", title).text(why))
                }
                Inspection::Invitation(info) if info.is_expired => {
                    let expired = words::day(info.expires).map_or_else(String::new, |day| format!(" on {day}"));
                    body.child(
                        Notice::warning("expired", "This invitation has expired")
                            .text(format!("It ended{expired}. Ask {} for a new one.", info.from)),
                    )
                }
                Inspection::Invitation(info) => body.child(self.details(info, cx)).when(sharing_is_off(cx), |body| {
                    body.child(hint("Accepting turns sharing on, so that you can reach each other.", cx))
                }),
                Inspection::Failed(failure) => body.child(ErrorNotice::new("inspect-failed", failure.clone())),
                _ => body,
            })
    }
}

/// Why an invitation that was read is not one to accept.
fn not_for_this_pc(info: &InvitationInfo) -> (String, &'static str) {
    let from = &info.from;
    match info.standing {
        InvitationStanding::Own => ("This is your own invitation".into(), "Send it to a friend, it works on their PC."),
        InvitationStanding::Friend => (format!("You and {from} are friends already"), "There is nothing to accept."),
        InvitationStanding::Member => {
            let group = info.group.as_deref().unwrap_or("this group");
            (format!("You are in {group} already"), "There is nothing to accept.")
        }
        InvitationStanding::Blocked => (format!("You have blocked {from}"), "Unblock them first to accept it."),
        InvitationStanding::Acceptable => (format!("{from} invites you"), ""),
    }
}

impl DialogView for AcceptInvitationDialog {
    fn title(&self, _cx: &App) -> SharedString {
        "Accept invitation".into()
    }

    fn holds_work(&self, cx: &App) -> bool {
        matches!(self.stage, Stage::Entering) && !self.input.read(cx).value().trim().is_empty()
    }

    fn footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match &self.stage {
            Stage::Entering => {
                let accept = Button::new("accept-invitation")
                    .primary()
                    .caption("Accept invitation")
                    .loading(self.accepting)
                    .main_off(self.usable().is_none(), &tokens(cx))
                    .track_focus(&self.primary)
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.accept(window, cx)));
                answer_footer(
                    self.failure.clone().map(|failure| ErrorNotice::new("action-failed", failure)),
                    None,
                    [close_button("Cancel"), accept],
                    cx,
                )
            }
            Stage::Waiting { job } => {
                let job = *job;
                let stop = Button::new("stop").caption("Stop waiting").on_click(move |_, window, cx| {
                    perform(window, cx, None, move |b| b.cancel_job(job));
                });
                dialog_footer(Some(stop), [close_button("Close").track_focus(&self.primary)])
            }
            Stage::Accepted => dialog_footer(None, [close_button("Done").primary().track_focus(&self.primary)]),
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.stage {
            Stage::Entering => self.accept(window, cx),
            Stage::Accepted => gpui_kit::component::WindowExt::close_dialog(window, cx),
            Stage::Waiting { .. } => {}
        }
    }

    fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(self.input.focus_handle(cx))
    }
}

impl Render for AcceptInvitationDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.stage {
            Stage::Entering => self.entering(cx).into_any_element(),
            Stage::Waiting { .. } => {
                let from = self.usable().map_or_else(|| "the other side".to_string(), |info| info.from.clone());
                div()
                    .id("waiting")
                    .role(gpui_kit::Role::Status)
                    .aria_label(format!("Waiting for {from} to confirm"))
                    .flex()
                    .items_center()
                    .gap(dp(12.0))
                    .py(dp(16.0))
                    .child(Spinner::new())
                    .child(div().child(format!("Waiting for {from} to confirm…")))
                    .into_any_element()
            }
            Stage::Accepted => {
                let text = match self.usable() {
                    Some(InvitationInfo { group: Some(group), from, .. }) => {
                        format!("You joined {group}. What {from} and the others share appears under Shared with you.")
                    }
                    Some(info) => {
                        format!(
                            "You and {0} are now friends. What {0} shares appears under Shared with you.",
                            info.from
                        )
                    }
                    None => "Invitation accepted.".into(),
                };
                Notice::success("accepted", "Accepted").text(text).into_any_element()
            }
        };
        div().pb(dp(8.0)).child(body)
    }
}
