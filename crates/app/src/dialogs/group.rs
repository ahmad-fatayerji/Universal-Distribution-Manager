//! A group: making one, and then who is in it, what they may do, and leaving.
//! Questions are asked inside the dialog, because dialogs do not stack.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{DeviceId, Failure, GroupId, GroupInfo, GroupMember, Presence, Role};

use super::{DialogView, close_button};
use crate::nav::{self, Dialog};
use crate::panels::people::{avatar, presence_line, words};
use crate::store::{Loadable, Loaded, StoreEvent, perform, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{
    ButtonExt as _, Disclosure, ErrorNotice, FormField, SkeletonRows, answer_footer, dialog_footer, dialog_part, hint,
    menu_item, text_input,
};

const MEMBER_HEIGHT: f32 = 60.0;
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
    /// What the roles may do, shown on request.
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
            details: false,
            members: VirtualListScrollHandle::new(),
            primary: cx.focus_handle(),
            keep: cx.focus_handle(),
            _subscriptions,
        }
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
                perform(window, cx, Some("You left the group"), move |b| {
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

    fn back_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("back")
            .caption("Back")
            .track_focus(&self.keep)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.ask(None, window, cx)))
    }

    fn answer_button(label: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new("answer")
            .danger()
            .caption(label)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.answer(window, cx)))
    }

    fn leave_button(cx: &mut Context<Self>) -> Button {
        Button::new("leave")
            .caption("Leave group…")
            .ghost()
            .on_click(cx.listener(|dialog, _, window, cx| dialog.ask(Some(Asking::Leave), window, cx)))
    }

    fn member_row(&self, group: &GroupInfo, member: &GroupMember, cx: &mut Context<Self>) -> Div {
        let row = div().flex().items_center().gap(dp(12.0)).child(who(member, cx));
        // This also keeps everybody from changing themselves.
        if words::below(group.my_role).contains(&member.role) {
            row.child(role_button(group, member, cx.weak_entity())).child(self.remove_button(member, cx))
        } else {
            row.child(hint(words::role_name(member.role), cx).flex_none())
        }
    }

    fn remove_button(&self, member: &GroupMember, cx: &mut Context<Self>) -> Button {
        let (device, name) = (member.device, member.name.clone());
        Button::new(SharedString::from(format!("remove-{device}")))
            .ghost()
            .icon(Icons::UserMinus)
            .tooltip("Remove from the group")
            .accessibility_label(format!("Remove from the group: {name}"))
            .on_click(cx.listener(move |dialog, _, window, cx| {
                dialog.ask(Some(Asking::Remove(device, name.clone())), window, cx)
            }))
    }

    fn member_list(&self, group: &GroupInfo, window: &Window, cx: &mut Context<Self>) -> Div {
        let line = dp(MEMBER_HEIGHT).to_pixels(window.rem_size());
        let count = group.members.len();
        let shown = (count as f32).min(MEMBERS_SHOWN);
        let list = v_virtual_list(cx.entity(), "members", Rc::new(vec![size(px(0.0), line); count]), {
            |dialog, range, _, cx| {
                let Some(group) = dialog.group(cx).cloned() else { return Vec::new() };
                let members = group.members.iter().skip(range.start).take(range.len());
                members.map(|member| dialog.member_row(&group, member, cx).w_full().h(dp(MEMBER_HEIGHT))).collect()
            }
        });
        div()
            .relative()
            .h(dp(MEMBER_HEIGHT * shown))
            .child(list.track_scroll(&self.members))
            .child(Scrollbar::vertical(&self.members))
    }

    fn overview(&self, group: &GroupInfo, window: &Window, cx: &mut Context<Self>) -> Div {
        let shared = (!group.shared_items.is_empty()).then(|| {
            let names = words::name_list(group.shared_items.iter().map(String::as_str));
            hint(format!("Shared here: {names}"), cx)
        });
        // Whoever is alone in it waits for the first invitation to be used.
        if group.members.len() <= 1 {
            return div()
                .flex()
                .flex_col()
                .gap(dp(8.0))
                .child(said("nobody", format!("Nobody is in {} yet", group.name), cx))
                .child(hint("Everybody joins with an invitation of their own.", cx));
        }
        let open = self.details;
        let details = Disclosure::new("group-details", "Details", open)
            .accessible_name("Details: what the roles may do")
            .on_toggle(cx.listener(|dialog, _, _, cx| {
                dialog.details = !dialog.details;
                cx.notify();
            }));
        let roles = [Role::Member, Role::Publisher, Role::Admin, Role::Owner]
            .map(|role| hint(format!("{}: {}", words::role_name(role), words::role_ability(role)), cx));
        div()
            .flex()
            .flex_col()
            .gap(dp(12.0))
            .children(shared)
            .child(self.member_list(group, window, cx))
            .child(details)
            .when(open, |body| body.children(roles))
    }

    /// An owner says who is next before leaving.
    fn hands_on(&self, group: &GroupInfo) -> bool {
        self.asking == Some(Asking::Leave) && group.my_role == Role::Owner
    }

    fn question(&self, group: &GroupInfo, cx: &mut Context<Self>) -> Div {
        let text = match &self.asking {
            Some(Asking::Remove(_, name)) => format!(
                "{name} no longer gets what is shared with {}. What they already have stays with them.",
                group.name
            ),
            Some(Asking::HandOver(_, name)) => format!(
                "{name} can then do everything in {}. You become an administrator, and only {name} can change that.",
                group.name
            ),
            _ => format!(
                "You get nothing from {} any more, and it nothing from you. Your folders stay as they are. To come \
                 back you need a new invitation.",
                group.name
            ),
        };
        let body = div().flex().flex_col().gap(dp(12.0)).child(div().child(text));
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
            .children(others.into_iter().map(|(device, name)| {
                Radio::new(SharedString::from(format!("successor-{device}"))).label(name).py(dp(6.0))
            }));
        body.child(dialog_part("successor-part", "Who looks after it then?").child(choice))
    }
}

/// A sentence that screen readers are told of.
fn said(id: &'static str, text: String, _: &App) -> impl IntoElement {
    let label: SharedString = text.into();
    div().id(id).role(gpui_kit::Role::Status).aria_label(label.clone()).child(label).test_support()
}

/// Initial, name and presence of a member.
fn who(member: &GroupMember, cx: &App) -> Div {
    let state = if member.is_me { "This PC".to_string() } else { words::presence(member.presence, None) };
    let name = SharedString::from(words::member_name(member).to_string());
    let online = member.is_me || member.presence != Presence::Offline;
    let text = div().flex_1().min_w_0().child(div().text_item_name().truncate().child(name.clone()));
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(dp(12.0))
        .child(avatar(&name, online, cx))
        .child(text.child(presence_line(state, online, cx)))
}

fn invite_button(group: GroupId, primary: bool) -> Button {
    Button::new("invite-member")
        .caption("Invite people…")
        .when(primary, |button| button.primary())
        .on_click(move |_, window, cx| nav::open_dialog(Dialog::Invite { group: Some(group) }, window, cx))
}

/// Shows the role and changes it. There is one owner, so only that one can make
/// somebody else the owner, and is asked before.
fn role_button(group: &GroupInfo, member: &GroupMember, dialog: WeakEntity<GroupDialog>) -> impl IntoElement + use<> {
    let (group, mine) = (group.id, group.my_role);
    let (device, role, name) = (member.device, member.role, member.name.clone());
    Button::new(SharedString::from(format!("role-{device}")))
        .caption(words::role_name(role))
        // As wide for every role, so that the buttons stand in a column.
        .w(dp(136.0))
        .accessibility_label(format!("Role of {}: {}", member.name, words::role_name(role)))
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            let menu = words::below(mine).iter().fold(menu, |menu, option| {
                let option = *option;
                let label = format!("{}: {}", words::role_name(option), words::role_ability(option));
                menu.item(menu_item(label).checked(option == role).on_click(move |_, window, cx| {
                    if option != role {
                        perform(window, cx, Some("Role changed"), move |b| b.set_role(group, device, option));
                    }
                }))
            });
            menu.when(mine == Role::Owner, |menu| {
                let (dialog, name) = (dialog.clone(), name.clone());
                menu.separator().item(menu_item("Make owner…").on_click(move |_, window, cx| {
                    let asking = Asking::HandOver(device, name.clone());
                    let _ = dialog.update(cx, |dialog, cx| dialog.ask(Some(asking), window, cx));
                }))
            })
        })
}

impl DialogView for GroupDialog {
    fn title(&self, cx: &App) -> SharedString {
        match (&self.asking, self.group(cx)) {
            (Some(Asking::Leave), Some(group)) => format!("Leave {}?", group.name).into(),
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
            (None, ..) => answer_footer(
                self.failure.clone().map(|failure| ErrorNotice::new("action-failed", failure)),
                None,
                [close_button("Cancel"), self.create_button(cx)],
                cx,
            ),
            (_, None, _) => dialog_footer(None, [close_button("Close").track_focus(&self.primary)]),
            (_, Some(group), Some(Asking::Leave)) if self.hands_on(group) && self.successor.is_none() => {
                dialog_footer(None, [self.back_button(cx)])
            }
            (_, _, Some(asking)) => {
                let label = match asking {
                    Asking::Leave => "Leave group",
                    Asking::Remove(..) => "Remove from group",
                    Asking::HandOver(..) => "Make owner",
                };
                dialog_footer(None, [self.back_button(cx), Self::answer_button(label, cx)])
            }
            (_, Some(group), None) => {
                // A group with nobody else in it is waiting for its first invitation.
                let alone = group.members.len() <= 1;
                let mut right = vec![close_button("Done").track_focus(&self.primary)];
                if !words::below(group.my_role).is_empty() {
                    right.insert(usize::from(alone), invite_button(group.id, alone));
                }
                // Whoever is alone in it is its owner, and there is nobody to become the next.
                dialog_footer((!alone).then(|| Self::leave_button(cx)), right)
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
            Some(_) => self.primary.clone(),
        })
    }

    fn width(&self) -> f32 {
        560.0
    }
}

impl Render for GroupDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.id.is_none() {
            let error = self.name_missing.then_some("Enter a name for the group.");
            let field = FormField::new("Group name")
                .help("Members see this name.")
                .error(error)
                .child(text_input(&self.name, "Group name"));
            let what = hint("What you offer to a group, everybody in it can get.", cx);
            div().flex().flex_col().gap(dp(12.0)).child(what).child(field).into_any_element()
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
        div().pb(dp(8.0)).child(body)
    }
}
