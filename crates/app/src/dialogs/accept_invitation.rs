//! Accepting an invitation. It is pasted, not typed and never shown: the dialog
//! says who invites and into what, and waits for their PC if that is accepted.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputState;
use gpui_kit::*;
use udm_api::{
    DeviceId, ErrorKind, Failure, InvitationInfo, InvitationStanding, JobId, JobState, MAX_INVITATION_MESSAGE, Role,
};

use super::{DialogView, close_button};
use crate::nav;
use crate::panels::people::words;
use crate::store::{JobWatch, perform, run, run_in};
use crate::theme::{dp, tokens};
use crate::ui::seam::SmallSeam;
use crate::ui::{
    ButtonExt as _, ErrorNotice, FormField, answer_footer, dialog_body, dialog_footer, hint, sentence, text_input,
};

/// What the pasted text turned out to be.
enum Inspection {
    /// Nothing was copied, or not all of an invitation.
    Nothing,
    Reading,
    Failed(Failure),
    Invitation(InvitationInfo),
}

enum Stage {
    Asking,
    /// Waiting for the other PC.
    Connecting(JobId),
    /// Their PC did not answer; the invitation can be tried again.
    NotReached,
    /// The invitation is used, withdrawn or too old.
    Refused(SharedString),
}

pub struct AcceptInvitationDialog {
    text: String,
    inspection: Inspection,
    stage: Stage,
    /// Why accepting could not be started.
    failure: Option<Failure>,
    accepting: bool,
    /// The name the other one will see, asked only while sharing is off.
    name: Entity<InputState>,
    /// The name the field was filled with.
    given: String,
    /// Kept to the end: as long as it lives, this dialog says how it went and
    /// not a toast as well.
    _watch: Option<JobWatch>,
    primary: FocusHandle,
    _inspecting: Option<Task<()>>,
    _accepting: Option<Task<()>>,
    _naming: Task<()>,
}

impl AcceptInvitationDialog {
    /// Without a `text` the clipboard is read, which is what *Paste invitation*
    /// asks for.
    pub fn new(text: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let naming = run_in(
            window,
            cx,
            |b| b.my_device(),
            |dialog: &mut Self, me, window, cx| {
                if let Ok(me) = me {
                    dialog.given = me.display_name.clone();
                    dialog.name.update(cx, |name, cx| name.set_value(me.display_name, window, cx));
                    cx.notify();
                }
            },
        );
        let mut dialog = Self {
            text: String::new(),
            inspection: Inspection::Nothing,
            stage: Stage::Asking,
            failure: None,
            accepting: false,
            name,
            given: String::new(),
            _watch: None,
            primary: cx.focus_handle(),
            _inspecting: None,
            _accepting: None,
            _naming: naming,
        };
        match text {
            Some(text) => dialog.inspect(text, cx),
            None => dialog.paste(cx),
        }
        dialog
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        self.inspect(text, cx);
    }

    fn inspect(&mut self, text: String, cx: &mut Context<Self>) {
        self.failure = None;
        // A huge text is not even handed on.
        if text.trim().is_empty() || text.len() > MAX_INVITATION_MESSAGE {
            self._inspecting = None;
            self.inspection = Inspection::Nothing;
            cx.notify();
            return;
        }
        self.text = text.trim().to_string();
        let text = self.text.clone();
        self.inspection = Inspection::Reading;
        self._inspecting = Some(run(
            cx,
            move |b| b.inspect_invitation(&text),
            |dialog, result, cx| {
                dialog.inspection = match result {
                    Ok(info) => Inspection::Invitation(info),
                    Err(failure) if matches!(failure.kind, ErrorKind::Malformed | ErrorKind::LimitExceeded) => {
                        Inspection::Nothing
                    }
                    Err(failure) => Inspection::Failed(failure),
                };
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// Then the invitation is read once more, as it may be accepted now.
    fn unblock(&mut self, id: DeviceId, window: &mut Window, cx: &mut Context<Self>) {
        self.failure = None;
        self._inspecting = Some(run_in(
            window,
            cx,
            move |b| b.set_blocked(id, false),
            |dialog, result, window, cx| {
                match result {
                    Ok(()) => {
                        let text = std::mem::take(&mut dialog.text);
                        dialog.inspect(text, cx);
                        // The button that had it is gone.
                        dialog.primary.focus(window, cx);
                    }
                    Err(failure) => dialog.failure = Some(failure),
                }
                cx.notify();
            },
        ));
    }

    fn info(&self) -> Option<&InvitationInfo> {
        match &self.inspection {
            Inspection::Invitation(info) => Some(info),
            _ => None,
        }
    }

    fn usable(&self) -> Option<&InvitationInfo> {
        self.info().filter(|info| !info.is_expired && info.standing == InvitationStanding::Acceptable)
    }

    /// Accepting turns sharing on, which the dialog says before.
    fn shares(cx: &App) -> bool {
        let store = crate::app::store(cx);
        store.read(cx).settings().ready().is_none_or(|settings| settings.sharing_enabled)
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.usable().is_none() || self.accepting || matches!(self.stage, Stage::Connecting(_)) {
            return;
        }
        let text = self.text.clone();
        let typed = self.name.read(cx).value().trim().to_string();
        let name = (!Self::shares(cx) && !typed.is_empty() && typed != self.given).then_some(typed);
        self.accepting = true;
        self.failure = None;
        self.stage = Stage::Asking;
        self._accepting = Some(run_in(
            window,
            cx,
            move |b| {
                if let Some(name) = name {
                    b.set_display_name(&name)?;
                }
                b.accept_invitation(&text)
            },
            |dialog, result, window, cx| {
                dialog.accepting = false;
                match result {
                    Ok(job) => {
                        dialog._watch = Some(JobWatch::new(job, window, cx, |dialog: &mut Self, info, window, cx| {
                            match &info.state {
                                JobState::Completed(_) => dialog.connected(window, cx),
                                JobState::Failed(failure) => {
                                    dialog.stage = if failure.kind == ErrorKind::Network {
                                        Stage::NotReached
                                    } else if failure.detail.is_empty() {
                                        Stage::Refused(failure.title.clone().into())
                                    } else {
                                        Stage::Refused(sentence(&failure.detail))
                                    };
                                }
                                JobState::Cancelled => dialog.stage = Stage::Asking,
                                _ => {}
                            }
                            cx.notify();
                        }));
                        dialog.stage = Stage::Connecting(job);
                    }
                    Err(failure) => dialog.failure = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// The window goes. What is offered stands on Home; only where that is
    /// nothing it is said that the connection is there.
    fn connected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.info().cloned() else { return window.close_dialog(cx) };
        window.close_dialog(cx);
        let from = info.from_device;
        // Not to know them is no failure of what was asked for.
        let offers = move |b: &dyn udm_api::Backend| Ok(b.incoming_offers().unwrap_or_default());
        // Not through the dialog, which is gone before the answer comes.
        crate::store::perform_then(window, cx, offers, move |offers, window, cx| {
            if offers.iter().any(|offer| offer.from.id == from) {
                return;
            }
            let (said, more) = match &info.group {
                Some(group) => {
                    (format!("You are in {group} now"), "What is offered there shows up under Folders.".to_string())
                }
                None => (
                    format!("You and {} are friends now", info.from),
                    format!("What {} offers you shows up under Folders.", info.from),
                ),
            };
            nav::report_with(said, more, window, cx);
        });
    }

    /// The headline and what stands below it.
    fn words(&self, cx: &App) -> (String, Vec<String>) {
        let from = |info: Option<&InvitationInfo>| info.map_or_else(|| "their".to_string(), |info| info.from.clone());
        match &self.stage {
            Stage::Connecting(_) => {
                let from = from(self.info());
                let open = format!("{from}'s PC has to have UDM open now.");
                return (format!("Connecting to {from}"), vec![open]);
            }
            Stage::NotReached => {
                let from = from(self.info());
                let until = self.info().and_then(|info| words::day(info.expires));
                let works = match until {
                    Some(day) => format!(" The invitation still works until {day}."),
                    None => String::new(),
                };
                let ask = format!("Ask {from} to open UDM, then try again.{works}");
                return (format!("{from}'s PC cannot be reached"), vec![ask]);
            }
            Stage::Refused(why) => return ("This invitation does not work".into(), vec![why.to_string()]),
            Stage::Asking => {}
        }
        let info = match &self.inspection {
            Inspection::Nothing => {
                let copy = "Copy the whole message from the chat first, then try again.";
                return ("There is no invitation to paste".into(), vec![copy.into()]);
            }
            Inspection::Reading => return ("Reading the invitation".into(), Vec::new()),
            Inspection::Failed(_) => return ("The invitation could not be read".into(), Vec::new()),
            Inspection::Invitation(info) => info,
        };
        let name = &info.from;
        let group = info.group.as_deref();
        match info.standing {
            InvitationStanding::Own => {
                ("This is your own invitation".into(), vec!["Send it to a friend, it works on their PC.".into()])
            }
            InvitationStanding::Friend => (format!("You and {name} are friends already"), Vec::new()),
            InvitationStanding::Member => (format!("You are in {} already", group.unwrap_or("this group")), Vec::new()),
            InvitationStanding::Blocked => (format!("You have blocked {name}"), Vec::new()),
            InvitationStanding::Acceptable if info.is_expired => {
                ("This invitation has expired".into(), vec![format!("Ask {name} for a new one.")])
            }
            InvitationStanding::Acceptable => {
                let title = match group {
                    Some(group) => format!("{name} invites you to {group}"),
                    None => format!("{name} invites you"),
                };
                let mut lines = vec![
                    "You can then offer each other versions of your folders. Nothing comes to this PC without your yes."
                        .to_string(),
                ];
                if group.is_some() {
                    lines.push("Everybody in it sees who is in it.".into());
                }
                if !Self::shares(cx) {
                    lines.push(format!(
                        "This turns on sharing. {name} sees your answers, and which version you have of a folder you \
                         share."
                    ));
                }
                (title, lines)
            }
        }
    }
}

impl DialogView for AcceptInvitationDialog {
    fn title(&self, cx: &App) -> SharedString {
        self.words(cx).0.into()
    }

    fn holds_work(&self, _cx: &App) -> bool {
        // Nothing is typed that a paste would not bring back.
        self.accepting
    }

    fn footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let primary = self.primary.clone();
        let main =
            |id: &'static str, label: &'static str| Button::new(id).primary().caption(label).track_focus(&primary);
        let close = || close_button("Close").track_focus(&primary);
        let again = |cx: &mut Context<Self>| {
            main("try-again", "Try again").on_click(cx.listener(|dialog, _, window, cx| match dialog.stage {
                Stage::NotReached => dialog.accept(window, cx),
                _ => dialog.paste(cx),
            }))
        };
        match &self.stage {
            Stage::Connecting(job) => {
                let job = *job;
                let stop =
                    Button::new("stop").caption("Stop waiting").track_focus(&primary).on_click(move |_, window, cx| {
                        perform(window, cx, None, move |b| b.cancel_job(job));
                    });
                return dialog_footer(None, [stop]);
            }
            Stage::NotReached => return dialog_footer(None, [close_button("Cancel"), again(cx)]),
            Stage::Refused(_) => return dialog_footer(None, [close()]),
            Stage::Asking => {}
        }
        match &self.inspection {
            Inspection::Nothing => dialog_footer(None, [close_button("Cancel"), again(cx)]),
            Inspection::Reading | Inspection::Failed(_) => dialog_footer(None, [close()]),
            Inspection::Invitation(info) if info.standing == InvitationStanding::Own => {
                let text = self.text.clone();
                let copy = Button::new("copy-own").caption("Copy invitation").on_click(move |_, window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    nav::report("Invitation copied", window, cx);
                });
                dialog_footer(None, [copy, close()])
            }
            Inspection::Invitation(info) if info.standing == InvitationStanding::Blocked => {
                let id = info.from_device;
                let lift = Button::new("unblock")
                    .caption("Unblock")
                    .on_click(cx.listener(move |dialog, _, window, cx| dialog.unblock(id, window, cx)));
                let failure = self.failure.clone().map(|failure| ErrorNotice::new("action-failed", failure));
                answer_footer(failure, None, [lift, close()], cx)
            }
            _ if self.usable().is_none() => dialog_footer(None, [close()]),
            _ => {
                let accept = main("accept-invitation", "Accept")
                    .loading(self.accepting)
                    .main_off(self.accepting, &tokens(cx))
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.accept(window, cx)));
                let failure = self.failure.clone().map(|failure| ErrorNotice::new("action-failed", failure));
                answer_footer(failure, None, [close_button("Cancel"), accept], cx)
            }
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match (&self.stage, &self.inspection) {
            (Stage::NotReached, _) => self.accept(window, cx),
            (Stage::Asking, Inspection::Nothing) => self.paste(cx),
            (Stage::Asking, _) => self.accept(window, cx),
            _ => {}
        }
    }

    fn initial_focus(&self, _cx: &App) -> Option<FocusHandle> {
        Some(self.primary.clone())
    }
}

impl Render for AcceptInvitationDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (_, lines) = self.words(cx);
        let muted = tokens(cx).fg_muted;
        let count = lines.len();
        let said = lines.into_iter().enumerate().map(|(at, line)| {
            let label: SharedString = line.clone().into();
            div()
                .id(("said", at))
                .role(gpui_kit::Role::Status)
                .aria_label(label.clone())
                .text_color(muted)
                .child(label)
                .test_support()
        });
        let mut body = dialog_body().children((count > 0).then(|| {
            // Belongs together, unlike what has to be filled in.
            div().flex().flex_col().gap(dp(8.0)).children(said)
        }));
        if matches!(self.stage, Stage::Connecting(_)) {
            body = body.child(SmallSeam::waiting("connecting", "Connecting"));
        }
        if let (Stage::Asking, Inspection::Failed(failure)) = (&self.stage, &self.inspection) {
            body = body.child(ErrorNotice::new("inspect-failed", failure.clone()));
        }
        let Some(info) = self.usable().filter(|_| matches!(self.stage, Stage::Asking)) else { return body };
        // Among friends there are no roles, and a member is what everybody is.
        let role = (info.group.is_some() && info.role != Role::Member).then(|| {
            hint(format!("Your role: {}. {}", words::role_name(info.role), words::role_ability(info.role)), cx)
        });
        let name = (!Self::shares(cx)).then(|| {
            let label = format!("{} sees you as", info.from);
            FormField::new(label.clone()).child(text_input(&self.name, label))
        });
        body.children(role).children(name)
    }
}
