//! Below the history: how many earlier versions to keep, and whose new versions
//! to follow.

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;
use udm_api::{CollectionId, DeviceId, FollowMode, Following, ItemDetail, format};

use super::VersionsTab;
use crate::nav::{self, Dialog};
use crate::pages::retention::{RETENTION, retention_words};
use crate::store::perform;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ConfirmSpec, Section, SettingRow, card, confirm, menu_item};

fn follow(id: CollectionId, publisher: DeviceId, mode: FollowMode, window: &mut Window, cx: &mut App) {
    let done = match mode {
        FollowMode::Off => "Stopped following",
        _ => "Following",
    };
    perform(window, cx, Some(done), move |b| b.follow(id, Following { publisher, mode }));
}

/// A menu entry with a line below it that says what choosing it means.
fn explained_item(label: &'static str, meaning: &'static str) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        div()
            .py(dp(6.0))
            .child(div().text_body().child(label))
            .child(div().text_support().text_color(tokens(cx).secondary).child(meaning))
    })
    .accessibility_label(label)
}

impl VersionsTab {
    pub(super) fn retention(&self, data: &ItemDetail, cx: &App) -> Section {
        let t = tokens(cx);
        let id = self.item;
        let current = data.retention;
        let (name, meaning) = retention_words(current);
        let kept: u64 = data.versions.iter().map(|v| v.kept_bytes).sum();
        let count = data.versions.iter().filter(|v| v.kept_bytes > 0).count() as u64;
        let cost = if kept == 0 {
            "No earlier versions are kept now, so they use no extra space.".to_string()
        } else {
            format!("{} now use {}.", format::plural(count, "kept version", "kept versions"), format::bytes(kept))
        };
        let choose = Button::new("retention")
            .label(name.clone())
            .accessibility_label(format!("Keep previous versions: {name}"))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (policy, name, meaning) in RETENTION {
                    menu = menu.item(explained_item(name, meaning).checked(policy == current).on_click(
                        move |_, window, cx| perform(window, cx, Some("Saved"), move |b| b.set_retention(id, policy)),
                    ));
                }
                menu
            });
        let cost_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(dp(12.0))
            .child(div().flex_1().min_w(dp(240.0)).text_support().text_color(t.secondary).child(cost))
            .children((kept > 0).then(|| {
                Button::new("free-space")
                    .label("Free up space…")
                    .on_click(move |_, window, cx| nav::open_dialog(Dialog::cleanup(Some(id)), window, cx))
            }));
        Section::new("Keep previous versions").child(
            card(cx)
                .p(dp(16.0))
                .gap(dp(12.0))
                .child(SettingRow::new("What to keep", choose).help(meaning))
                .child(cost_row),
        )
    }

    pub(super) fn following(&self, data: &ItemDetail, cx: &App) -> Section {
        let id = self.item;
        let following = data.following.filter(|f| f.mode != FollowMode::Off);
        // Everybody who offers a version of this folder can be followed.
        let mut publishers: Vec<(DeviceId, String)> = Vec::new();
        for peer in data.versions.iter().flat_map(|v| &v.peers) {
            if !publishers.iter().any(|(known, _)| *known == peer.id) {
                publishers.push((peer.id, peer.name.clone()));
            }
        }
        let name_of = |device: DeviceId| {
            publishers
                .iter()
                .find(|(id, _)| *id == device)
                .map_or_else(|| "a friend".to_string(), |(_, name)| name.clone())
        };
        let label = match following {
            None => "Off".to_string(),
            Some(f) if f.mode == FollowMode::Install => format!("{}: install", name_of(f.publisher)),
            Some(f) => format!("{}: tell me", name_of(f.publisher)),
        };
        let help = match following {
            None => "Off. You only see new versions when you look here. Nothing is installed by itself.".to_string(),
            Some(f) if f.mode == FollowMode::Install => {
                format!("New versions from {} are downloaded and installed without asking.", name_of(f.publisher))
            }
            Some(f) => format!(
                "You are told when {} shares a new version. You decide whether to receive it.",
                name_of(f.publisher)
            ),
        };
        let none_to_follow = publishers.is_empty() && following.is_none();
        let choose = Button::new("follow")
            .label(label.clone())
            .accessibility_label(format!("Follow new versions: {label}"))
            .dropdown_caret(true)
            .disabled(none_to_follow)
            .dropdown_menu(move |mut menu, _, _| {
                if let Some(active) = following {
                    menu = menu.item(
                        menu_item("Off")
                            .on_click(move |_, window, cx| follow(id, active.publisher, FollowMode::Off, window, cx)),
                    );
                }
                for (publisher, name) in publishers.clone() {
                    let checked = |mode| following.is_some_and(|f| f.publisher == publisher && f.mode == mode);
                    menu = menu.item(
                        menu_item(format!("Tell me about {name}'s versions"))
                            .checked(checked(FollowMode::Notify))
                            .on_click(move |_, window, cx| follow(id, publisher, FollowMode::Notify, window, cx)),
                    );
                    let who = name.clone();
                    menu = menu.item(
                        menu_item(format!("Install {name}'s versions automatically…"))
                            .checked(checked(FollowMode::Install))
                            .on_click(move |_, window, cx| {
                                let spec = ConfirmSpec {
                                    title: format!("Install versions from {who} automatically?").into(),
                                    message: format!(
                                        "Whatever {who} shares for this folder will replace your files without asking \
                                         first. Only do this for someone you trust completely."
                                    )
                                    .into(),
                                    action: "Install automatically".into(),
                                    destructive: true,
                                };
                                confirm(spec, window, cx, move |window, cx| {
                                    follow(id, publisher, FollowMode::Install, window, cx)
                                });
                            }),
                    );
                }
                menu
            });
        let help = if none_to_follow {
            "Off. Nobody shares this folder with you yet, so there is nobody to follow.".to_string()
        } else {
            help
        };
        Section::new("Follow new versions")
            .child(card(cx).p(dp(16.0)).child(SettingRow::new("Whose versions to follow", choose).help(help)))
    }
}
