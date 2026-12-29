//! A group: making one, and then who is in it, what they may do, and leaving.
//! Questions are asked inside the dialog, because dialogs do not stack.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::radio::RadioGroup;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{DeviceId, Failure, GroupId, GroupInfo, GroupMember, PeerRef, Presence, Role};

use super::{DialogView, close_button};
use crate::flows::people::words;
use crate::nav::{self, Dialog};
use crate::store::{Loadable, Loaded, StoreEvent, perform, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::menu::{MenuItem, MenuRow, menu};
use crate::ui::person::Disc;
use crate::ui::{
    ButtonExt as _, Disclosure, ErrorNotice, FormField, SkeletonRows, answer_footer, answer_option, dialog_body,
    dialog_footer, dialog_part, dropdown, hint, text_input,
};

const MEMBER_HEIGHT: f32 = 62.0;
/// Room for this many members; more of them scroll. Not a whole number, so that
/// a cut row shows that there is more.
const MEMBERS_SHOWN: f32 = 5.6;

/// A question that replaces the list until it is answered.
#[derive(Clone, PartialEq)]
enum Asking {
    Leave,
    Remove(DeviceId, String),
    HandOver(DeviceId, String),
}

pub struct GroupDialog {
    /// `None` until the group is made.
    id: Option<GroupId>,
    name: Entity<InputState>,
    name_missing: bool,
    creating: Option<Task<()>>,
    /// The group was just made and is not in the list yet.
    arriving: bool,
    /// Why the group could not be made.
    failure: Option<Failure>,
    groups: Entity<Loaded<Arc<Vec<GroupInfo>>>>,
    asking: Option<Asking>,
    /// Who looks after the group once its owner has left.
    successor: Option<DeviceId>,
    /// It was opened to leave the group, so there is no list to go back to.
    leaving: bool,
    /// What the roles may do and what is shared, shown on request.
    details: bool,
    members: VirtualListScrollHandle,
    primary: FocusHandle,
    keep: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl GroupDialog {
    pub fn new(id: Option<GroupId>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("For example: Friday Crew"));
        let groups = Loaded::new(cx, |b| b.groups().map(Arc::new), |event| matches!(event, StoreEvent::Sharing));
        let _subscriptions = vec![
            cx.observe(&groups, |dialog, _, cx| {
                dialog.arriving &= dialog.group(cx).is_none();
                cx.notify();
            }),
            cx.subscribe(&name, |dialog: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    dialog.name_missing = false;
                    cx.notify();
                }
            }),
        ];
        Self {
            id,
            name,
            name_missing: false,
            creating: None,
            arriving: false,
            failure: None,
            groups,
            asking: None,
            successor: None,
            leaving: false,
            details: false,
            members: VirtualListScrollHandle::new(),
            primary: cx.focus_handle(),
            keep: cx.focus_handle(),
            _subscriptions,
        }
    }

    /// Asks at once whether to leave it.
    pub fn leaving(id: GroupId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { leaving: true, asking: Some(Asking::Leave), ..Self::new(Some(id), window, cx) }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.id.is_some() || self.creating.is_some() {
            return;
        }
        cx.notify();
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.name_missing = true;
            self.name.focus_handle(cx).focus(window, cx);
            return;
        }
        self.failure = None;
        let work = move |b: &dyn udm_api::Backend| b.create_group(&name);
        self.creating = Some(run_in(window, cx, work, |dialog, result, window, cx| {
            dialog.creating = None;
            match result {
                Ok(id) => {
                    dialog.id = Some(id);
                    dialog.arriving = true;
                    dialog.primary.focus(window, cx);
                }
                Err(failure) => dialog.failure = Some(failure),
            }
            cx.notify();
        }));
    }

    fn group<'a>(&self, cx: &'a App) -> Option<&'a GroupInfo> {
        let id = self.id?;
        self.groups.read(cx).ready()?.iter().find(|group| group.id == id)
    }

    fn ask(&mut self, asking: Option<Asking>, window: &mut Window, cx: &mut Context<Self>) {
        self.asking = asking;
        self.successor = None;
        // The harmless button, so that Enter does no harm.
        if self.asking.is_some() { &self.keep } else { &self.primary }.focus(window, cx);
        cx.notify();
    }

    fn answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(group), Some(asking)) = (self.id, self.asking.clone()) else { return };
        match asking {
            Asking::Leave => {
                let successor = self.successor;
                let alone = self.group(cx).is_some_and(|group| group.members.len() <= 1);
                let done = if alone { "The group was deleted" } else { "You left the group" };
                perform(window, cx, Some(done), move |b| {
                    if let Some(successor) = successor {
                        b.set_role(group, successor, Role::Owner)?;
                    }
                    b.leave_group(group)
                });
                gpui_kit::component::WindowExt::close_dialog(window, cx);
            }
            Asking::Remove(device, _) => {
                perform(window, cx, Some("Removed from the group"), move |b| b.remove_member(group, device));
                self.ask(None, window, cx);
            }
            Asking::HandOver(device, _) => {
                perform(window, cx, Some("Owner changed"), move |b| b.set_role(group, device, Role::Owner));
                self.ask(None, window, cx);
            }
        }
    }

    fn create_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("create-group")
            .primary()
            .caption("Create group")
            .loading(self.creating.is_some())
            .main_off(self.name.read(cx).value().trim().is_empty(), &tokens(cx))
            .on_click(cx.listener(|dialog, _, window, cx| dialog.create(window, cx)))
    }

    /// The way out of a question: to the list, or away with the dialog.
    fn back_button(&self, cx: &mut Context<Self>) -> Button {
        if self.leaving {
            return close_button("Cancel").track_focus(&self.keep);
        }
        Button::new("back")
            .caption("Back")
            .track_focus(&self.keep)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.ask(None, window, cx)))
    }

    fn answer_button(label: &'static str, off: bool, cx: &mut Context<Self>) -> Button {
        let t = tokens(cx);
        Button::new("answer")
            .danger()
            .caption(label)
            .main_off(off, &t)
            .when(off, |button| button.bg(t.danger).border_color(t.danger).text_color(t.on_danger))
            .on_click(cx.listener(|dialog, _, window, cx| dialog.answer(window, cx)))
    }

    fn leave_button(alone: bool, cx: &mut Context<Self>) -> Button {
        Button::new("leave")
            .caption(if alone { "Delete group…" } else { "Leave group…" })
            .ghost()
            .on_click(cx.listener(|dialog, _, window, cx| dialog.ask(Some(Asking::Leave), window, cx)))
    }

    fn member_row(&self, group: &GroupInfo, member: &GroupMember, window: &mut Window, cx: &mut Context<Self>) -> Div {
        // This also keeps everybody from changing themselves.
        let may_change = words::below(group.my_role).contains(&member.role);
        let role = match may_change {
            true => role_button(group, member, window, cx).into_any_element(),
            false => hint(words::role_name(member.role), cx).flex_none().into_any_element(),
        };
        div().flex().items_center().gap(dp(16.0)).child(who(member, cx)).child(role)
    }

    fn member_list(&self, group: &GroupInfo, window: &Window, cx: &mut Context<Self>) -> Div {
        let line = dp(MEMBER_HEIGHT).to_pixels(window.rem_size());
        let count = group.members.len();
        let shown = (count as f32).min(MEMBERS_SHOWN);
        let list = v_virtual_list(cx.entity(), "members", Rc::new(vec![size(px(0.0), line); count]), {
            |dialog, range, window, cx| {
                let Some(group) = dialog.group(cx).cloned() else { return Vec::new() };
                let members = group.members.iter().skip(range.start).take(range.len());
                members
                    .map(|member| dialog.member_row(&group, member, window, cx).w_full().h(dp(MEMBER_HEIGHT)))
                    .collect()
            }
        });
        div()
            .relative()
            .h(dp(MEMBER_HEIGHT * shown))
            .child(list.track_scroll(&self.members))
            .child(Scrollbar::vertical(&self.members))
    }

    fn overview(&self, group: &GroupInfo, window: &Window, cx: &mut Context<Self>) -> Div {
        // Whoever is alone in it waits for the first invitation to be used.
        if group.members.len() <= 1 {
            return dialog_body()
                .gap(dp(8.0))
                .child(said("nobody", format!("Nobody is in {} yet", group.name), cx))
                .child(hint("Everybody joins with an invitation of their own.", cx));
        }
        let open = self.details;
        let details = Disclosure::new("group-details", "Details", open)
            .accessible_name("Details: what is offered and what the roles may do")
            .on_toggle(cx.listener(|dialog, _, _, cx| {
                dialog.details = !dialog.details;
                cx.notify();
            }));
        let more = open.then(|| {
            let shared = (!group.shared_items.is_empty()).then(|| {
                let names = words::name_list(group.shared_items.iter().map(String::as_str));
                hint(format!("Offered here: {names}"), cx).pb(dp(8.0))
            });
            let roles = [Role::Member, Role::Publisher, Role::Admin, Role::Owner]
                .map(|role| hint(format!("{}: {}", words::role_name(role), words::role_ability(role)), cx));
            div().flex().flex_col().gap(dp(4.0)).pt(dp(4.0)).children(shared).children(roles)
        });
        dialog_body()
            .gap(dp(12.0))
            .child(hint("What you offer to it, all of them can get.", cx))
            .child(self.member_list(group, window, cx))
            .child(div().child(details).children(more))
    }

    /// An owner says who is next before leaving.
    fn hands_on(&self, group: &GroupInfo) -> bool {
        self.asking == Some(Asking::Leave) && group.my_role == Role::Owner && group.members.len() > 1
    }

    fn question(&self, group: &GroupInfo, cx: &mut Context<Self>) -> Div {
        let text = match &self.asking {
            Some(Asking::Remove(_, name)) => format!(
                "{name} no longer gets what is offered to {}. What they already have stays with them.",
                group.name
            ),
            Some(Asking::HandOver(_, name)) => format!(
                "{name} can then do everything in {}. You become an administrator, and only {name} can change that.",
                group.name
            ),
            _ if group.members.len() <= 1 => {
                format!("Invitations to {} stop working. Your folders stay as they are.", group.name)
            }
            _ => format!(
                "You get nothing from {} any more, and it nothing from you. Your folders stay as they are. To come \
                 back you need a new invitation.",
                group.name
            ),
        };
        let body = dialog_body().child(div().text_color(tokens(cx).fg_muted).child(text));
        if !self.hands_on(group) {
            return body;
        }
        let others: Vec<(DeviceId, String)> =
            group.members.iter().filter(|m| !m.is_me).map(|m| (m.device, m.name.clone())).collect();
        let chosen = others.iter().position(|(device, _)| Some(*device) == self.successor);
        let ids: Vec<DeviceId> = others.iter().map(|(device, _)| *device).collect();
        let choice = RadioGroup::vertical("successor")
            .gap(dp(0.0))
            .selected_index(chosen)
            .on_change(cx.listener(move |dialog, at: &usize, _, cx| {
                dialog.successor = ids.get(*at).copied();
                cx.notify();
            }))
            .children(
                others
                    .into_iter()
                    .map(|(device, name)| answer_option(SharedString::from(format!("successor-{device}")), name)),
            );
        body.child(dialog_part("successor-part", "Who looks after it then?").child(choice))
    }
}

/// A sentence that screen readers are told of.
fn said(id: &'static str, text: String, _: &App) -> impl IntoElement {
    let label: SharedString = text.into();
    div().id(id).role(gpui_kit::Role::Status).aria_label(label.clone()).child(label).test_support()
}

/// The disc, name and presence of a member.
fn who(member: &GroupMember, cx: &App) -> Div {
    let people = crate::app::store(cx).read(cx).people();
    // This PC can always be reached.
    let presence = if member.is_me { Presence::Direct } else { member.presence };
    let state = match presence {
        _ if member.is_me => "This PC",
        Presence::Offline => "Offline",
        Presence::Direct | Presence::Relayed => "Online",
    };
    let disc = Disc::of(&PeerRef { id: member.device, name: member.name.clone(), presence }, &people);
    let name = SharedString::from(words::member_name(member).to_string());
    let text = div().flex_1().min_w_0().child(div().text_item_name().truncate().child(name)).child(hint(state, cx));
    div().flex().flex_1().min_w_0().items_center().gap(dp(14.0)).child(disc.listed()).child(text)
}

fn invite_button(group: GroupId, primary: bool) -> Button {
    Button::new("invite-member")
        .caption("Invite people…")
        .when(primary, |button| button.primary())
        .on_click(move |_, window, cx| nav::open_dialog(Dialog::Invite { group: Some(group) }, window, cx))
}

/// The role of a member, and all that can be done with them. There is one owner,
/// so only that one can make somebody else the owner, and is asked before.
fn role_button(
    group: &GroupInfo,
    member: &GroupMember,
    window: &mut Window,
    cx: &mut Context<GroupDialog>,
) -> impl IntoElement + use<> {
    let (group, mine, dialog) = (group.id, group.my_role, cx.weak_entity());
    let (device, role, name) = (member.device, member.role, member.name.clone());
    let id = SharedString::from(format!("role-{device}"));
    // As wide for every role, so that the buttons stand in a column.
    let spoken = format!("Role of {name}: {}", words::role_name(role));
    let trigger = dropdown(SharedString::from(format!("{id}-button")), words::role_name(role), spoken, cx).w(dp(156.0));
    let entries = move |_: &mut App| {
        let ask = |asking: Asking| {
            let dialog = dialog.clone();
            move |window: &mut Window, cx: &mut App| {
                let asking = asking.clone();
                let _ = dialog.update(cx, |dialog, cx| dialog.ask(Some(asking), window, cx));
            }
        };
        let roles = words::below(mine).iter().map(|&option| {
            let give = move |window: &mut Window, cx: &mut App| {
                if option != role {
                    perform(window, cx, Some("Role changed"), move |b| b.set_role(group, device, option));
                }
            };
            let row = MenuRow::new(words::role_name(option), give).second(words::role_ability(option));
            row.chosen(option == role).into()
        });
        let mut entries: Vec<MenuItem> = roles.collect();
        entries.push(MenuItem::Line);
        if mine == Role::Owner {
            entries.push(MenuRow::new("Make owner…", ask(Asking::HandOver(device, name.clone()))).into());
        }
        entries.push(MenuRow::new("Remove from the group…", ask(Asking::Remove(device, name.clone()))).into());
        entries
    };
    menu(id, trigger, entries, window, cx)
}

impl DialogView for GroupDialog {
    fn title(&self, cx: &App) -> SharedString {
        match (&self.asking, self.group(cx)) {
            (Some(Asking::Leave), Some(group)) => {
                let verb = if group.members.len() <= 1 { "Delete" } else { "Leave" };
                format!("{verb} {}?", group.name).into()
            }
            (Some(Asking::Remove(_, name)), _) => format!("Remove {name}?").into(),
            (Some(Asking::HandOver(_, name)), _) => format!("Make {name} the owner?").into(),
            (None, Some(group)) => group.name.clone().into(),
            _ if self.id.is_none() => "New group".into(),
            _ => "Group".into(),
        }
    }

    fn holds_work(&self, cx: &App) -> bool {
        self.id.is_none() && !self.name.read(cx).value().trim().is_empty()
    }

    fn footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match (self.id, self.group(cx), &self.asking) {
            (None, ..) => {
                let failure = self.failure.clone().map(|failure| ErrorNotice::new("action-failed", failure));
                let nameless = self.name.read(cx).value().trim().is_empty();
                let buttons = [close_button("Cancel"), self.create_button(cx)];
                answer_footer(failure, nameless.then_some("Give it a name"), buttons, cx)
            }
            (_, None, _) => dialog_footer(None, [close_button("Close").track_focus(&self.primary)]),
            (_, Some(group), Some(asking)) => {
                let unanswered = self.hands_on(group) && self.successor.is_none();
                let label = match asking {
                    Asking::Leave if group.members.len() <= 1 => "Delete group",
                    Asking::Leave => "Leave group",
                    Asking::Remove(..) => "Remove from group",
                    Asking::HandOver(..) => "Make owner",
                };
                let buttons = [self.back_button(cx), Self::answer_button(label, unanswered, cx)];
                answer_footer(None, unanswered.then_some("Choose who looks after it"), buttons, cx)
            }
            (_, Some(group), None) => {
                // A group with nobody else in it is waiting for its first invitation.
                let alone = group.members.len() <= 1;
                let mut right = vec![close_button("Done").track_focus(&self.primary)];
                if !words::below(group.my_role).is_empty() {
                    right.insert(usize::from(alone), invite_button(group.id, alone));
                }
                dialog_footer(Some(Self::leave_button(alone, cx)), right)
            }
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.id.is_none() {
            self.create(window, cx);
        }
    }

    fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(match self.id {
            None => self.name.focus_handle(cx),
            // The harmless button.
            Some(_) if self.asking.is_some() => self.keep.clone(),
            Some(_) => self.primary.clone(),
        })
    }

    fn width(&self) -> f32 {
        // Wider only for the list and its roles.
        if self.id.is_some() && self.asking.is_none() { 560.0 } else { 460.0 }
    }
}

impl Render for GroupDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.id.is_none() {
            let error = self.name_missing.then_some("Enter a name for the group.");
            let field = FormField::new("Group name").error(error).child(text_input(&self.name, "Group name"));
            let what = hint("What you offer to a group, everybody in it can get.", cx);
            dialog_body().child(what).child(field).into_any_element()
        } else {
            match (self.groups.read(cx).value().clone(), self.group(cx).cloned()) {
                (_, Some(group)) if self.asking.is_some() => self.question(&group, cx).into_any_element(),
                (_, Some(group)) => self.overview(&group, window, cx).into_any_element(),
                (Loadable::Failed(failure), None) => {
                    let groups = self.groups.clone();
                    ErrorNotice::new("group-error", failure)
                        .on_retry(move |_, cx| groups.update(cx, |groups, cx| groups.reload(cx)))
                        .into_any_element()
                }
                (Loadable::Loading, None) => SkeletonRows::new(2).into_any_element(),
                (Loadable::Ready(_), None) if self.arriving => SkeletonRows::new(2).into_any_element(),
                (Loadable::Ready(_), None) => {
                    div().child("This group is not there any more, or you are no longer in it.").into_any_element()
                }
            }
        };
        div().text_body().child(body)
    }
}
