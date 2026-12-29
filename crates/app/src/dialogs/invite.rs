//! Inviting a friend, or people into a group. The invitation goes to the
//! clipboard and is never shown: nobody can read or type it.

use std::sync::Arc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::*;
use udm_api::{Failure, GroupId, GroupInfo, Invitation, Role};

use super::{DialogView, close_button};
use crate::flows::invitation::{self, Into as Whom};
use crate::panels::people::words;
use crate::store::{Loaded, StoreEvent, run};
use crate::theme::{dp, tokens};
use crate::ui::{ButtonExt as _, Disclosure, ErrorNotice, answer_footer, dialog_body, dialog_part, hint};

pub struct InviteDialog {
    groups: Entity<Loaded<Arc<Vec<GroupInfo>>>>,
    /// `None` invites a friend.
    group: Option<GroupId>,
    role: Role,
    /// The role is rarely changed, so it is behind *Details*. Friends have none.
    details: bool,
    invitation: Option<Invitation>,
    failure: Option<Failure>,
    creating: Option<Task<()>>,
    primary: FocusHandle,
    _subscription: Subscription,
}

impl InviteDialog {
    pub fn new(group: Option<GroupId>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let groups = Loaded::new(cx, |b| b.groups().map(Arc::new), |event| matches!(event, StoreEvent::Sharing));
        let _subscription = cx.observe(&groups, |_, _, cx| cx.notify());
        Self {
            groups,
            group,
            role: Role::Member,
            details: false,
            invitation: None,
            failure: None,
            creating: None,
            primary: cx.focus_handle(),
            _subscription,
        }
    }

    /// Makes an invitation and puts it on the clipboard. It works once, so every
    /// person gets one of their own.
    fn create(&mut self, cx: &mut Context<Self>) {
        if self.creating.is_some() {
            return;
        }
        let into = self.group.map_or(Whom::Friends, |group| Whom::Group(group, self.role));
        self.failure = None;
        self.creating = Some(run(
            cx,
            move |b| invitation::invite(b, into, None, None),
            |dialog, result, cx| {
                dialog.creating = None;
                match result {
                    Ok(made) => {
                        invitation::copy(&made, cx);
                        dialog.invitation = Some(made);
                    }
                    Err(failure) => dialog.failure = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// The group that is invited into, once it is read.
    fn group<'a>(&self, cx: &'a App) -> Option<&'a GroupInfo> {
        self.groups.read(cx).ready()?.iter().find(|group| Some(group.id) == self.group)
    }

    /// What may be chosen for them there.
    fn roles(&self, cx: &App) -> &'static [Role] {
        self.group(cx).map_or(&[][..], |group| words::below(group.my_role))
    }
}

impl DialogView for InviteDialog {
    fn title(&self, cx: &App) -> SharedString {
        match (self.group, self.group(cx)) {
            (_, Some(group)) => format!("Invite people to {}", group.name).into(),
            (Some(_), None) => "Invite people".into(),
            (None, None) => "Invite someone".into(),
        }
    }

    fn holds_work(&self, _cx: &App) -> bool {
        self.creating.is_some()
    }

    fn footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let failure = self.failure.clone().map(|failure| ErrorNotice::new("action-failed", failure));
        if self.invitation.is_some() {
            let again = Button::new("copy-again").caption("Copy again").on_click(cx.listener(|dialog, _, _, cx| {
                if let Some(made) = &dialog.invitation {
                    invitation::copy(made, cx);
                }
            }));
            // The next person needs one of their own.
            let next = self.group.is_some().then(|| {
                Button::new("invite-next")
                    .caption("Invite another")
                    .loading(self.creating.is_some())
                    .on_click(cx.listener(|dialog, _, _, cx| dialog.create(cx)))
            });
            let done = close_button("Done").primary().track_focus(&self.primary);
            return answer_footer(failure, None, next.into_iter().chain([again, done]), cx);
        }
        let create = Button::new("copy")
            .primary()
            .caption("Copy invitation")
            .loading(self.creating.is_some())
            .main_off(self.creating.is_some(), &tokens(cx))
            .track_focus(&self.primary)
            .on_click(cx.listener(|dialog, _, _, cx| dialog.create(cx)));
        answer_footer(failure, None, [close_button("Cancel"), create], cx)
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.invitation {
            Some(_) => gpui_kit::component::WindowExt::close_dialog(window, cx),
            None => self.create(cx),
        }
    }

    fn initial_focus(&self, _cx: &App) -> Option<FocusHandle> {
        Some(self.primary.clone())
    }
}

impl Render for InviteDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = tokens(cx).fg_muted;
        let said = |id: &'static str, text: String| {
            let label: SharedString = text.into();
            let words = div().id(id).role(gpui_kit::Role::Status).aria_label(label.clone()).text_color(muted);
            words.child(label).test_support()
        };
        if let Some(made) = &self.invitation {
            let until = words::day(made.expires).map_or_else(|| "it ends".to_string(), |day| day.to_string());
            let text = format!("Copied. Paste it in a chat. It can be used once, until {until}, by whoever has it.");
            return dialog_body().child(said("copied", text));
        }
        let body = dialog_body();
        if self.group.is_none() {
            return body.child(said("about", "Send it to a friend in a chat. They paste it into their UDM.".into()));
        }
        let roles = self.roles(cx);
        let may = RadioGroup::vertical("role")
            .gap(dp(4.0))
            .selected_index(roles.iter().position(|role| *role == self.role))
            .on_change(cx.listener(move |dialog, at: &usize, _, cx| {
                if let Some(role) = roles.get(*at) {
                    dialog.role = *role;
                }
                cx.notify();
            }))
            .children(roles.iter().map(|role| {
                Radio::new(words::role_name(*role))
                    .label(words::role_name(*role))
                    .py(dp(6.0))
                    .child(hint(words::role_ability(*role), cx))
            }));
        let open = self.details;
        let details = Disclosure::new("invite-details", "Details", open)
            .accessible_name("Details: what they may do")
            .on_toggle(cx.listener(|dialog, _, _, cx| {
                dialog.details = !dialog.details;
                cx.notify();
            }));
        body.child(said(
            "about",
            "People in the group see who else is in it, and may get what is offered to it.".into(),
        ))
        .child(said("once", "Send it to one person in a chat. The next one needs a new invitation.".into()))
        .child(details)
        .children(open.then(|| dialog_part("What may they do?", "What may they do?").child(may)))
    }
}
