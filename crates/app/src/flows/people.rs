//! What can be done with a friend or a group wherever they are named: their "…"
//! menu and its questions, and whose new versions of a folder to hear about. Each
//! question says what stays.

pub mod folders;
#[cfg(test)]
mod tests;
pub mod words;

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::*;
use udm_api::{Audience, CollectionId, DeviceId, FollowMode, Following, Friend, GroupInfo, Role};

use crate::nav::{self, Dialog};
use crate::store::{People, perform};
use crate::theme::dp;
use crate::ui::menu::{MenuItem, MenuRow, menu};
use crate::ui::{ConfirmSpec, confirm};

/// Whose menu it is.
#[derive(Clone)]
pub enum Whom {
    Friend(Friend),
    Group(GroupInfo),
}

impl Whom {
    fn name(&self) -> &str {
        match self {
            Self::Friend(friend) => &friend.name,
            Self::Group(group) => &group.name,
        }
    }

    fn audience(&self) -> Audience {
        match self {
            Self::Friend(friend) => Audience::Friend { id: friend.id, name: friend.name.clone() },
            Self::Group(group) => Audience::Group { id: group.id, name: group.name.clone() },
        }
    }
}

/// The quiet "…" of a friend or a group. `folder` is the one that the page is about,
/// if it is shared with them, and `first` are the entries only that page has.
pub fn person_menu(
    id: impl Into<SharedString>,
    whom: Whom,
    folder: Option<(CollectionId, String)>,
    first: Vec<MenuItem>,
    window: &mut Window,
    cx: &mut App,
) -> Popover {
    let id: SharedString = id.into();
    let trigger = more_button(&id, whom.name());
    menu(id, trigger, move |_| entries(&whom, folder.as_ref(), first.clone()), window, cx)
}

/// The "…" of the menu with this id, for a place that decides about more than its entries.
pub fn more_button(id: &SharedString, about: &str) -> Button {
    Button::new(SharedString::from(format!("{id}-button")))
        .ghost()
        .icon(gpui_kit::assets::IconName::Ellipsis)
        .size(dp(36.0))
        .px(dp(0.0))
        .rounded(px(10.0))
        .accessibility_label(format!("More about {about}"))
        .tooltip("More")
}

pub fn entries(whom: &Whom, folder: Option<&(CollectionId, String)>, first: Vec<MenuItem>) -> Vec<MenuItem> {
    let mut items = first;
    let mut leave = None;
    if let Whom::Group(group) = whom {
        let id = group.id;
        let open =
            move |dialog: Dialog| move |window: &mut Window, cx: &mut App| nav::open_dialog(dialog.clone(), window, cx);
        items.push(MenuRow::new("Who is in it…", open(Dialog::Group { id: Some(id) })).into());
        if !words::below(group.my_role).is_empty() {
            items.push(MenuRow::new("Invite people…", open(Dialog::Invite { group: Some(id) })).into());
        }
        // Whoever is alone in it has nobody to leave it to.
        if group.my_role != Role::Owner || group.members.len() > 1 {
            leave = Some(MenuRow::new("Leave group…", open(Dialog::LeaveGroup(id))));
        }
    }
    if let Some((folder, name)) = folder.cloned() {
        let with = whom.audience();
        let ask = move |window: &mut Window, cx: &mut App| {
            ask_to_stop_sharing(folder, &name, with.clone(), window, cx);
        };
        items.push(MenuRow::new("Stop sharing this folder…", ask).into());
    }
    let Whom::Friend(friend) = whom else {
        if let Some(leave) = leave {
            items.extend([MenuItem::Line, leave.into()]);
        }
        return items;
    };
    if !items.is_empty() {
        items.push(MenuItem::Line);
    }
    let (id, name) = (friend.id, Rc::<str>::from(friend.name.as_str()));
    // Somebody who is blocked stays in the list, so that it can be undone.
    if friend.blocked {
        items.push(MenuRow::new(format!("Unblock {name}"), move |window, cx| unblock(id, window, cx)).into());
        return items;
    }
    let who = name.clone();
    let block = MenuRow::new(format!("Block {name}…"), move |window, cx| ask_to_block(id, &who, window, cx));
    let remove = MenuRow::new("Remove friend…", move |window, cx| ask_to_remove(id, &name, window, cx));
    items.extend([block.into(), remove.into()]);
    items
}

pub fn unblock(id: DeviceId, window: &mut Window, cx: &mut App) {
    perform(window, cx, Some("Unblocked"), move |b| b.set_blocked(id, false));
}

pub fn ask_to_block(id: DeviceId, name: &str, window: &mut Window, cx: &mut App) {
    let spec = ConfirmSpec {
        title: format!("Block {name}?").into(),
        message: format!("{name} gets nothing from this PC any more, not through a group either. {name} is not told.")
            .into(),
        action: "Block".into(),
        destructive: true,
    };
    confirm(spec, window, cx, move |window, cx| {
        perform(window, cx, Some("Blocked"), move |b| b.set_blocked(id, true));
    });
}

pub fn ask_to_remove(id: DeviceId, name: &str, window: &mut Window, cx: &mut App) {
    let people = crate::app::store(cx).read(cx).people();
    let spec = ConfirmSpec {
        title: format!("Remove {name}?").into(),
        message: what_removing_means(&people, id).into(),
        action: "Remove friend".into(),
        destructive: true,
    };
    confirm(spec, window, cx, move |window, cx| {
        perform(window, cx, Some("Friend removed"), move |b| b.remove_friend(id));
    });
}

fn what_removing_means(people: &People, id: DeviceId) -> String {
    let shared = people.groups.iter().filter(|group| group.members.iter().any(|member| member.device == id));
    let groups = words::name_list(shared.map(|group| group.name.as_str()));
    let stay = if groups.is_empty() { String::new() } else { format!("You both stay in {groups}. ") };
    format!(
        "Offers between you end. The folders on both PCs stay as they are. {stay}To be friends again you need a new \
         invitation."
    )
}

pub fn ask_to_stop_sharing(folder: CollectionId, name: &str, with: Audience, window: &mut Window, cx: &mut App) {
    let (who, message) = match &with {
        Audience::Friend { name, .. } => {
            (name, format!("What {name} has already stays there. You no longer see each other's version of it."))
        }
        Audience::Group { name, .. } => {
            (name, "What people in it have already stays with them. They get nothing new of it from you.".to_string())
        }
    };
    let spec = ConfirmSpec {
        title: format!("Stop sharing {name} with {who}?").into(),
        message: message.into(),
        action: "Stop sharing".into(),
        destructive: true,
    };
    confirm(spec, window, cx, move |window, cx| {
        let with = with.clone();
        perform(window, cx, Some("Stopped sharing"), move |b| b.stop_sharing(folder, with));
    });
}

/// Whose new versions of a folder to hear about, or to install.
pub fn follow(id: CollectionId, following: Following, window: &mut Window, cx: &mut App) {
    let done = if following.mode == FollowMode::Off { "Stopped following" } else { "Following" };
    perform(window, cx, Some(done), move |b| b.follow(id, following));
}

pub fn ask_to_install(
    id: CollectionId,
    publisher: DeviceId,
    who: &str,
    folder: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let spec = ConfirmSpec {
        title: format!("Install {who}'s versions automatically?").into(),
        message: format!(
            "Whatever {who} offers for {folder} replaces the files on this PC without asking first. Only choose this \
             for someone you trust completely."
        )
        .into(),
        action: "Install automatically".into(),
        destructive: true,
    };
    confirm(spec, window, cx, move |window, cx| {
        follow(id, Following { publisher, mode: FollowMode::Install }, window, cx)
    });
}
