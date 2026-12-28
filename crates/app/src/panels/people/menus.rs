//! What can be done with a friend or a shared folder, behind a menu, and the
//! questions asked before something is taken away.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Audience, CollectionId, DeviceId, FollowMode, Following, Friend};

use super::model::{SharedFolder, audience_name};
use crate::store::perform;
use crate::theme::dp;
use crate::ui::{ButtonExt as _, ConfirmSpec, confirm, hint, menu_item};

/// A menu with more entries than this may not fit in a small window.
const LONG_MENU: usize = 8;

/// The "…" at the end of a row.
fn more_button(id: String, about: &str) -> Button {
    Button::new(SharedString::from(id))
        .ghost()
        .icon(Icons::Ellipsis)
        .h(dp(28.0))
        .w(dp(28.0))
        .px(dp(0.0))
        .accessibility_label(format!("More actions: {about}"))
        .tooltip("More actions")
}

/// `exchange` is what goes back and forth, which the menu begins with.
pub fn friend_menu(friend: &Friend, exchange: Option<String>) -> impl IntoElement + use<> {
    let (id, name, blocked) = (friend.id, friend.name.clone(), friend.blocked);
    more_button(format!("more-{id}"), &name).dropdown_menu(move |menu, _, _| {
        let (to_block, to_remove) = (name.clone(), name.clone());
        menu.when_some(exchange.clone(), |menu, exchange| {
            menu.item(
                PopupMenuItem::element(move |_, cx| {
                    div().max_w(dp(280.0)).py(dp(4.0)).child(hint(exchange.clone(), cx))
                })
                .disabled(true),
            )
            .separator()
        })
        // Somebody who is blocked stays in the list, so that it can be undone.
        .map(|menu| match blocked {
            true => menu.item(menu_item("Unblock").on_click(move |_, window, cx| {
                perform(window, cx, Some("Unblocked"), move |b| b.set_blocked(id, false));
            })),
            false => menu
                .item(menu_item("Block…").on_click(move |_, window, cx| ask_to_block(id, &to_block, window, cx)))
                .item(
                    menu_item("Remove friend…")
                        .on_click(move |_, window, cx| ask_to_remove(id, &to_remove, window, cx)),
                ),
        })
    })
}

fn ask_to_block(id: DeviceId, name: &str, window: &mut Window, cx: &mut App) {
    let spec = ConfirmSpec {
        title: format!("Block {name}?").into(),
        message: format!("{name} can no longer see or get anything from this PC. You can unblock them later.").into(),
        action: "Block".into(),
        destructive: true,
    };
    confirm(spec, window, cx, move |window, cx| {
        perform(window, cx, Some("Blocked"), move |b| b.set_blocked(id, true));
    });
}

fn ask_to_remove(id: DeviceId, name: &str, window: &mut Window, cx: &mut App) {
    let spec = ConfirmSpec {
        title: format!("Remove {name}?").into(),
        message: format!(
            "{name} no longer gets what you share with them. The folders on both PCs stay as they are. To \
             connect again, one of you needs a new invitation."
        )
        .into(),
        action: "Remove friend".into(),
        destructive: true,
    };
    confirm(spec, window, cx, move |window, cx| {
        perform(window, cx, Some("Friend removed"), move |b| b.remove_friend(id));
    });
}

pub fn folder_menu(folder: &SharedFolder) -> impl IntoElement + use<> {
    let (id, item, audiences) = (folder.id, folder.name.clone(), folder.audiences.clone());
    more_button(format!("more-{id}"), &item).dropdown_menu(move |menu, _, _| {
        audiences.iter().fold(menu.scrollable(audiences.len() > LONG_MENU), |menu, audience| {
            let (audience, item) = (audience.clone(), item.clone());
            menu.item(
                menu_item(format!("Stop sharing with {}…", audience_name(&audience)))
                    .on_click(move |_, window, cx| ask_to_stop(id, &item, audience.clone(), window, cx)),
            )
        })
    })
}

fn ask_to_stop(id: CollectionId, item: &str, audience: Audience, window: &mut Window, cx: &mut App) {
    let who = audience_name(&audience);
    let spec = ConfirmSpec {
        title: format!("Stop sharing with {who}?").into(),
        message: format!("{who} can no longer get {item} from this PC. What they already have stays with them.").into(),
        action: "Stop sharing".into(),
        destructive: true,
    };
    confirm(spec, window, cx, move |window, cx| {
        let audience = audience.clone();
        perform(window, cx, Some("Stopped sharing"), move |b| b.stop_sharing(id, audience));
    });
}

pub fn publisher_name(folder: &SharedFolder, following: Following) -> &str {
    let publisher = folder.publishers.iter().find(|(id, _)| *id == following.publisher);
    publisher.map_or("a friend", |(_, name)| name)
}

/// Whose new versions of a folder to hear about, or to install.
pub fn follow_button(folder: &SharedFolder) -> impl IntoElement + use<> {
    let (id, item, following) = (folder.id, folder.name.clone(), folder.following);
    let label = match following {
        Some(following) => format!("Following {}", publisher_name(folder, following)),
        None => "Follow".into(),
    };
    let spoken = format!("{label}: {item}");
    let publishers = folder.publishers.clone();
    Button::new(SharedString::from(format!("follow-{id}")))
        .label(label)
        .accessibility_label(spoken)
        .sized()
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            menu = menu.scrollable(publishers.len() > LONG_MENU / 2);
            for (publisher, name) in &publishers {
                let (publisher, who, item) = (*publisher, name.clone(), item.clone());
                let chosen = |mode| following == Some(Following { publisher, mode });
                menu = menu
                    .item(
                        menu_item(format!("Tell me about {name}'s versions"))
                            .checked(chosen(FollowMode::Notify))
                            .on_click(move |_, window, cx| {
                                follow(id, Following { publisher, mode: FollowMode::Notify }, window, cx)
                            }),
                    )
                    .item(
                        menu_item(format!("Install {name}'s versions automatically…"))
                            .checked(chosen(FollowMode::Install))
                            .on_click(move |_, window, cx| ask_to_install(id, publisher, &who, &item, window, cx)),
                    );
            }
            match following {
                Some(current) => menu.separator().item(menu_item("Stop following").on_click(move |_, window, cx| {
                    follow(id, Following { mode: FollowMode::Off, ..current }, window, cx)
                })),
                None => menu,
            }
        })
}

fn follow(id: CollectionId, following: Following, window: &mut Window, cx: &mut App) {
    let done = if following.mode == FollowMode::Off { "Stopped following" } else { "Following" };
    perform(window, cx, Some(done), move |b| b.follow(id, following));
}

fn ask_to_install(id: CollectionId, publisher: DeviceId, who: &str, item: &str, window: &mut Window, cx: &mut App) {
    let spec = ConfirmSpec {
        title: format!("Install {who}'s versions automatically?").into(),
        message: format!(
            "Whatever {who} shares for {item} replaces the files on this PC without asking first. Only choose this for \
             someone you trust completely."
        )
        .into(),
        action: "Install automatically".into(),
        destructive: true,
    };
    confirm(spec, window, cx, move |window, cx| {
        follow(id, Following { publisher, mode: FollowMode::Install }, window, cx)
    });
}
