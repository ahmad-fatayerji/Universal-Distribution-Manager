//! How each row of the page looks.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{FollowMode, Friend, GroupInfo, SharedItem, format};

use super::model::{People, Row, SharedFolder, audience_names, offer_line};
use super::{FriendsPage, menus, words};
use crate::nav::{self, Dialog};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{EmptyState, ErrorNotice, IconTile, PageHeader, Section, SkeletonRows, Tone, card, hint, main_button};

/// A state as icon and words inside a line of supporting text.
fn state_line(icon: Icons, tone: Tone, text: impl Into<SharedString>, cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .flex()
        .items_center()
        .gap(dp(6.0))
        .text_support()
        .text_color(t.secondary)
        .child(Icon::new(icon).flex_none().size(dp(14.0)).text_color(tone.color(&t)))
        .child(div().min_w_0().child(text.into()))
}

/// A person, group or folder: tile, name, lines about it, and what can be done.
struct Entry {
    id: String,
    tile: IconTile,
    name: SharedString,
    lines: Vec<Div>,
    actions: Vec<AnyElement>,
}

impl Entry {
    /// The buttons move below the text when there is no room beside it.
    fn show(self) -> Stateful<Div> {
        div()
            .id(SharedString::from(self.id))
            .role(Role::Group)
            .aria_label(self.name.clone())
            .flex()
            .flex_wrap()
            .items_center()
            .gap(dp(12.0))
            .min_h(dp(40.0))
            .child(self.tile)
            .child(
                div()
                    .flex_1()
                    .min_w(dp(200.0))
                    .child(div().text_item_name().truncate().child(self.name))
                    .children(self.lines),
            )
            .child(div().flex().flex_wrap().gap(dp(8.0)).children(self.actions))
    }
}

fn invite_button() -> Button {
    main_button("invite", "Invite a friend")
        .icon(Icons::UserPlus)
        .on_click(|_, window, cx| nav::open_dialog(Dialog::Invite { group: None }, window, cx))
}

fn accept_button() -> Button {
    Button::new("accept")
        .label("Accept invitation…")
        .h(dp(36.0))
        .on_click(|_, window, cx| nav::open_dialog(Dialog::AcceptInvitation { text: None }, window, cx))
}

fn new_group_button() -> Button {
    Button::new("new-group")
        .label("New group…")
        .icon(Icons::Plus)
        .on_click(|_, window, cx| nav::open_dialog(Dialog::Group { id: None }, window, cx))
}

impl FriendsPage {
    pub(super) fn row(&mut self, at: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(&row) = self.rows.get(at) else { return Empty.into_any_element() };
        let next = self.rows.get(at + 1);
        let content = self.content(row, cx).unwrap_or_else(|| Empty.into_any_element());
        let is_entry = matches!(row, Row::Offer(_) | Row::Friend(_) | Row::Group(_) | Row::Folder(_));
        let content = if is_entry {
            let first = !row.joins(at.checked_sub(1).and_then(|before| self.rows.get(before)));
            surface(first, !row.joins(next), cx).child(content).into_any_element()
        } else {
            content
        };
        div().pb(dp(row.gap(next))).child(content).into_any_element()
    }

    /// `None` when the lists changed since the rows were made; they are about to be again.
    fn content(&self, row: Row, cx: &mut Context<Self>) -> Option<AnyElement> {
        let people = self.people.read(cx).ready().cloned();
        let folders = self.folders.read(cx).ready().cloned();
        Some(match row {
            Row::Header => header(people.as_deref(), self.offers.len()).into_any_element(),
            Row::Loading => SkeletonRows::new(4).into_any_element(),
            Row::Failed => {
                let people = self.people.clone();
                let failure = people.read(cx).value().failure()?.clone();
                ErrorNotice::new("friends-error", failure)
                    .on_retry(move |_, cx| people.update(cx, |people, cx| people.reload(cx)))
                    .into_any_element()
            }
            Row::ThisPc => self.this_pc(&people?.me, cx).into_any_element(),
            Row::OffersHeading => Section::new("Shared with you")
                .description("Folders that friends offer and you do not have yet.")
                .into_any_element(),
            Row::Offer(at) => offer(self.offers.get(at)?, cx).into_any_element(),
            Row::Welcome => welcome(cx).into_any_element(),
            Row::FriendsHeading => Section::new("Friends").into_any_element(),
            Row::NoFriends => {
                hint("No friends yet. All it takes is an invitation you send them.", cx).into_any_element()
            }
            Row::Friend(at) => self.friend(people?.friends.get(at)?, cx).into_any_element(),
            Row::GroupsHeading => Section::new("Groups").action(new_group_button()).into_any_element(),
            Row::NoGroups => {
                hint("No groups yet. With a group you share with several people at once.", cx).into_any_element()
            }
            Row::Group(at) => group(people?.groups.get(at)?, cx).into_any_element(),
            Row::FoldersHeading => Section::new("What you share")
                .description("Who can receive each folder from you, and whose new versions of it you follow.")
                .into_any_element(),
            Row::FoldersFailed => {
                let folders = self.folders.clone();
                let failure = folders.read(cx).value().failure()?.clone();
                ErrorNotice::new("folders-error", failure)
                    .on_retry(move |_, cx| folders.update(cx, |folders, cx| folders.reload(cx)))
                    .into_any_element()
            }
            Row::Folder(at) => folder(folders?.get(at)?, cx).into_any_element(),
        })
    }

    fn friend(&self, friend: &Friend, cx: &App) -> Stateful<Div> {
        let state = if friend.blocked {
            state_line(Icons::Ban, Tone::Danger, "Blocked: cannot see or receive anything from you", cx)
        } else {
            let (icon, tone) = words::presence_icon(friend.presence);
            let mut text = words::presence(friend.presence, friend.last_seen);
            if let Some(exchange) = self.exchanges.get(&friend.id) {
                text = format!("{text} · {exchange}");
            }
            state_line(icon, tone, text, cx)
        };
        let unblock = friend.blocked.then(|| menus::unblock_button(friend).into_any_element());
        let name = SharedString::from(friend.name.clone());
        Entry {
            id: format!("friend-{}", friend.id),
            tile: IconTile::new(name.clone()),
            name,
            lines: vec![state],
            actions: unblock.into_iter().chain([menus::friend_menu(friend).into_any_element()]).collect(),
        }
        .show()
    }
}

/// One row of a list surface: rounded at the ends of its group, with a hairline
/// between rows.
fn surface(first: bool, last: bool, cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .px(dp(16.0))
        .py(dp(12.0))
        .bg(t.surface)
        .border_1()
        .border_color(t.border)
        .map(|row| if last { row.rounded_b(dp(10.0)) } else { row.border_b_0() })
        .when(first, |row| row.rounded_t(dp(10.0)))
}

fn header(people: Option<&People>, offers: usize) -> PageHeader {
    let nobody = people.is_some_and(|p| p.friends.is_empty() && p.groups.is_empty());
    let status = people.filter(|_| !nobody).map_or_else(String::new, |people| {
        format!(
            "{} · {}",
            format::plural(people.friends.len() as u64, "friend", "friends"),
            format::plural(people.groups.len() as u64, "group", "groups")
        )
    });
    // With nobody here, the invitation to start has the buttons, unless offers push it down.
    let acting = people.is_some() && (!nobody || offers > 0);
    let header = PageHeader::new("Friends & groups").status(status);
    if acting { header.action(accept_button()).action(invite_button()) } else { header }
}

fn welcome(cx: &App) -> Div {
    card(cx).child(
        EmptyState::new(
            Icons::Users,
            "No friends or groups yet",
            "No account is needed: you invite someone with a piece of text. Offline patches work without any of this.",
        )
        .action(invite_button())
        .action(accept_button())
        .action(new_group_button().h(dp(36.0))),
    )
}

fn offer(offer: &SharedItem, cx: &App) -> Stateful<Div> {
    let id = offer.collection;
    let name = SharedString::from(offer.name.clone());
    let receive = Button::new(SharedString::from(format!("receive-{id}")))
        .label("Get this folder…")
        .accessibility_label(format!("Get this folder: {name}"))
        .on_click(move |_, window, cx| nav::open_dialog(Dialog::LinkItem { collection: id }, window, cx));
    Entry {
        id: format!("offer-{id}"),
        tile: IconTile::new(name.clone()),
        name,
        lines: vec![hint(offer_line(offer), cx)],
        actions: vec![receive.into_any_element()],
    }
    .show()
}

fn group(group: &GroupInfo, cx: &App) -> Stateful<Div> {
    let id = group.id;
    let name = SharedString::from(group.name.clone());
    let mut lines = vec![hint(words::members(&group.members), cx), hint(words::my_role(group.my_role), cx)];
    if !group.shared_items.is_empty() {
        let shared = words::name_list(group.shared_items.iter().map(String::as_str));
        lines.push(hint(format!("Shared here: {shared}"), cx));
    }
    let invite = words::can_manage(group.my_role).then(|| {
        Button::new(SharedString::from(format!("invite-{id}")))
            .label("Invite…")
            .accessibility_label(format!("Invite into: {name}"))
            .on_click(move |_, window, cx| nav::open_dialog(Dialog::Invite { group: Some(id) }, window, cx))
    });
    let mut actions: Vec<AnyElement> = invite.map(IntoElement::into_any_element).into_iter().collect();
    let members = Button::new(SharedString::from(format!("members-{id}")))
        .label("Members…")
        .accessibility_label(format!("Members: {name}"))
        .on_click(move |_, window, cx| nav::open_dialog(Dialog::Group { id: Some(id) }, window, cx));
    actions.push(members.into_any_element());
    Entry { id: format!("group-{id}"), tile: IconTile::new(name.clone()).glyph(Icons::Users), name, lines, actions }
        .show()
}

fn folder(folder: &SharedFolder, cx: &App) -> Stateful<Div> {
    let id = folder.id;
    let name = SharedString::from(folder.name.clone());
    let audiences = audience_names(&folder.audiences);
    let mut lines = vec![hint(format!("Shared with {audiences}"), cx)];
    if let Some(following) = folder.following {
        let who = menus::publisher_name(folder, following);
        let line = match following.mode {
            FollowMode::Install => format!("New versions from {who} are installed without asking"),
            _ => format!("You are told when {who} shares a new version"),
        };
        lines.push(state_line(Icons::Bell, Tone::Info, line, cx));
    }
    let share = Button::new(SharedString::from(format!("share-{id}")))
        .label("Share my version…")
        .accessibility_label(format!("Share my version: {name}"))
        .on_click(move |_, window, cx| nav::open_dialog(Dialog::Share { item: id }, window, cx));
    let mut actions = vec![share.into_any_element()];
    if !folder.publishers.is_empty() {
        actions.push(menus::follow_button(folder).into_any_element());
    }
    actions.push(menus::folder_menu(folder).into_any_element());
    Entry { id: format!("folder-{id}"), tile: IconTile::new(name.clone()).glyph(Icons::Folder), name, lines, actions }
        .show()
}
