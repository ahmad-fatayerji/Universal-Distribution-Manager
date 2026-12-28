//! Inviting a friend, or somebody into a group: choose who and what they may
//! do, then send the text the app made.

use std::sync::Arc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Failure, GroupId, GroupInfo, Invitation, Role};

use super::{DialogView, close_button};
use crate::panels::people::sharing_is_off;
use crate::panels::people::words;
use crate::store::{Loadable, Loaded, StoreEvent, run};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{
    ButtonExt as _, Disclosure, ErrorNotice, Notice, SkeletonRows, answer_footer, dialog_body, dialog_part, hint,
};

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
    copied: bool,
    primary: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl InviteDialog {
    pub fn new(group: Option<GroupId>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let groups = Loaded::new(cx, |b| b.groups().map(Arc::new), |event| matches!(event, StoreEvent::Sharing));
        let store = crate::app::store(cx);
        let _subscriptions = vec![
            cx.observe(&groups, |_, _, cx| cx.notify()),
            cx.subscribe(&store, |_, _, event: &StoreEvent, cx| {
                if matches!(event, StoreEvent::Settings) {
                    cx.notify();
                }
            }),
        ];
        Self {
            groups,
            group,
            role: Role::Member,
            details: false,
            invitation: None,
            failure: None,
            creating: None,
            copied: false,
            primary: cx.focus_handle(),
            _subscriptions,
        }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        if self.invitation.is_some() || self.creating.is_some() {
            return;
        }
        let (group, role) = (self.group, self.role);
        self.failure = None;
        self.creating = Some(run(
            cx,
            move |b| b.create_invitation(group, role),
            |dialog, result, cx| {
                dialog.creating = None;
                match result {
                    Ok(invitation) => dialog.invitation = Some(invitation),
                    Err(failure) => dialog.failure = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(invitation) = &self.invitation else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(invitation.text.clone()));
        self.copied = true;
        cx.notify();
    }

    fn form(&self, groups: &[GroupInfo], cx: &mut Context<Self>) -> Div {
        let manageable: Vec<&GroupInfo> = groups.iter().filter(|g| !words::below(g.my_role).is_empty()).collect();
        let selected = match self.group {
            None => Some(0),
            Some(id) => manageable.iter().position(|group| group.id == id).map(|at| at + 1),
        };
        // Without a group of their own there is nothing to ask.
        let only_friends = manageable.is_empty();
        let targets: Vec<Option<GroupId>> =
            std::iter::once(None).chain(manageable.iter().map(|group| Some(group.id))).collect();
        let who = RadioGroup::vertical("who")
            .gap(dp(0.0))
            .selected_index(selected)
            .on_change(cx.listener(move |dialog, at: &usize, _, cx| {
                dialog.group = targets.get(*at).copied().flatten();
                // What may be given is not the same in every group.
                dialog.role = Role::Member;
                cx.notify();
            }))
            .child(Radio::new("friend").label("A friend").py(dp(8.0)))
            .children(manageable.iter().map(|group| {
                Radio::new(SharedString::from(format!("group-{}", group.id)))
                    .label(format!("Into the group {}", group.name))
                    .py(dp(8.0))
            }));
        let group = manageable.iter().find(|group| Some(group.id) == self.group);
        let roles = group.map_or(&[][..], |group| words::below(group.my_role));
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
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .map(|form| match only_friends {
                true => form.child(hint("You get a text to send to a friend. No account is needed.", cx)),
                false => form.child(dialog_part("Who are you inviting?", "Who are you inviting?").child(who)),
            })
            .when(!roles.is_empty(), |form| {
                form.child(details)
                    .when(open, |form| form.child(dialog_part("What may they do?", "What may they do?").child(may)))
            })
    }

    fn result(&self, invitation: &Invitation, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let expires = words::day(invitation.expires).map_or_else(|| "soon".to_string(), |day| format!("on {day}"));
        div()
            .flex()
            .flex_col()
            .gap(dp(12.0))
            .child(div().child("Send this text to them, for example in a chat. They paste it into their UDM."))
            .child(
                div()
                    .id("invitation-text")
                    .role(gpui_kit::Role::Group)
                    .aria_label(format!("Invitation text: {}", invitation.text))
                    .p(dp(12.0))
                    .rounded(dp(6.0))
                    .bg(t.surface_sunken)
                    .border_1()
                    .border_color(t.border_strong)
                    .text_support()
                    .child(invitation.text.clone()),
            )
            .child(Notice::warning("treat-as-password", "Treat it like a password").text(format!(
                "Whoever has this text can use it instead of them. It works once, and expires {expires}."
            )))
    }

    fn sharing_off(&self, cx: &App) -> Option<Notice> {
        let store = crate::app::store(cx);
        sharing_is_off(cx).then(|| {
            Notice::info("sharing-off", "Sharing is off")
                .text("They cannot reach this PC until you turn it on.")
                .action(Button::new("turn-on").caption("Turn on sharing").on_click(move |_, _, cx| {
                    store.update(cx, |store, cx| store.change_settings(|s| s.sharing_enabled = true, cx));
                }))
        })
    }
}

impl DialogView for InviteDialog {
    fn title(&self, _cx: &App) -> SharedString {
        "Invite someone".into()
    }

    fn holds_work(&self, _cx: &App) -> bool {
        // An invitation is shown once.
        self.creating.is_some() || (self.invitation.is_some() && !self.copied)
    }

    fn footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.invitation.is_some() {
            let copy = Button::new("copy")
                .primary()
                .icon(if self.copied { Icons::Check } else { Icons::Copy })
                .caption(if self.copied { "Copied" } else { "Copy invitation" })
                .track_focus(&self.primary)
                .on_click(cx.listener(|dialog, _, _, cx| dialog.copy(cx)));
            let done = self.copied.then_some("Copied. Now send it to them.");
            return answer_footer(None, done, [close_button("Done"), copy], cx);
        }
        let create = Button::new("create")
            .primary()
            .caption("Create invitation")
            .loading(self.creating.is_some())
            .main_off(self.groups.read(cx).ready().is_none(), &tokens(cx))
            .track_focus(&self.primary)
            .on_click(cx.listener(|dialog, _, _, cx| dialog.create(cx)));
        answer_footer(
            self.failure.clone().map(|failure| ErrorNotice::new("action-failed", failure)),
            None,
            [close_button("Cancel"), create],
            cx,
        )
    }

    fn confirm(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        match self.invitation {
            Some(_) => self.copy(cx),
            None => self.create(cx),
        }
    }

    fn initial_focus(&self, _cx: &App) -> Option<FocusHandle> {
        Some(self.primary.clone())
    }
}

impl Render for InviteDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.invitation {
            Some(invitation) => self.result(&invitation.clone(), cx),
            None => match self.groups.read(cx).value().clone() {
                Loadable::Loading => div().child(SkeletonRows::new(2)),
                Loadable::Failed(failure) => {
                    let groups = self.groups.clone();
                    div().child(
                        ErrorNotice::new("invite-groups", failure)
                            .on_retry(move |_, cx| groups.update(cx, |groups, cx| groups.reload(cx))),
                    )
                }
                Loadable::Ready(groups) => self.form(&groups, cx),
            },
        };
        dialog_body().child(body).children(self.sharing_off(cx))
    }
}
