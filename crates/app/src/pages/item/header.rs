//! What stands beside the tab of a folder's page: the three parts, *Create patch*
//! and everything else in a menu. The name in the tab turns into a field while the
//! folder is renamed.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{FollowMode, Following, ItemDetail, ItemStatus, LibraryItem, PatchBase, PatchTarget};

use super::{ItemPage, keep, version_before, words};
use crate::flows::people;
use crate::flows::pick::safe_name;
use crate::nav::{self, Dialog, ItemTab, PatchSides, Place, SettingsSection};
use crate::pages::actions::record_changes;
use crate::panels::people::sharing_is_on;
use crate::store::{perform, perform_then};
use crate::theme::{dp, tokens};
use crate::ui::menu::{MenuRow, menu};
use crate::ui::room::Room;
use crate::ui::{self, ButtonExt as _, ConfirmSpec, Segmented, confirm, menu_item, text_input};

impl ItemPage {
    /// The parts, then *Create patch* and the menu.
    pub(super) fn commands(
        &mut self,
        item: &LibraryItem,
        room: &Room,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = tokens(cx);
        let data = self.detail.read(cx).ready();
        let empty = data.is_some_and(|data| words::is_still_empty(data));
        let idle = words::is_idle(&item.status) && !empty;
        let sides = data.map(|data| patch_sides(data)).unwrap_or_default();
        let parts = if room.narrow() {
            self.parts_menu(window, cx).into_any_element()
        } else {
            self.parts().into_any_element()
        };
        div().flex().flex_none().items_center().gap(dp(24.0)).child(parts).child(
            div()
                .flex()
                .items_center()
                .gap(dp(8.0))
                .child(
                    Button::new("create-patch")
                        .caption("Create patch")
                        .off(!idle, &t)
                        .on_click(move |_, window, cx| nav::new_patch(sides.clone(), window, cx)),
                )
                .child(self.more_button(item, cx)),
        )
    }

    fn parts(&self) -> Segmented {
        let (id, parts) = (self.id, self.parts.clone());
        Segmented::new("folder-parts", ItemTab::ALL.map(ItemTab::label), self.tab as usize, move |at, window, cx| {
            if let Some(tab) = ItemTab::ALL.get(at) {
                nav::go(Place::Folder { id, tab: *tab }, window, cx);
                // Opening a place puts the focus on the page, and this is only
                // another part of it. Deferred, as opening is.
                let parts = parts.clone();
                window.defer(cx, move |window, cx| parts.focus(window, cx));
            }
        })
        .track_focus(&self.parts)
    }

    /// In a narrow window the parts are one button.
    fn parts_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, current) = (self.id, self.tab);
        let trigger = ui::dropdown("folder-part", current.label(), format!("Part: {}", current.label()), cx);
        let entries = move |_: &mut App| {
            ItemTab::ALL
                .into_iter()
                .map(|tab| {
                    let go = move |window: &mut Window, cx: &mut App| {
                        nav::go(Place::Folder { id, tab }, window, cx);
                    };
                    MenuRow::new(tab.label(), go).chosen(tab == current).into()
                })
                .collect()
        };
        div().w(dp(140.0)).child(menu("part-menu", trigger, entries, window, cx))
    }

    fn export_information(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .add_filter("Version file", &["udmlist"])
            .set_file_name(format!("{}.udmlist", safe_name(name)));
        self.picking = Some(cx.spawn_in(window, async move |_, cx| {
            if let Some(file) = dialog.save_file().await {
                let output = file.path().to_path_buf();
                let _ = cx.update(|window, cx| {
                    perform(window, cx, None, move |b| b.export_file_list(id, &output));
                });
            }
        }));
    }

    pub(super) fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let Some(name) = store.read(cx).item(self.id).map(|item| item.name.clone()) else { return };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let subscription = cx.subscribe_in(&input, window, |page, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => page.finish_rename(window, cx),
            _ => {}
        });
        // Deferred: a closing menu gives the focus back to its button first.
        let field = input.clone();
        window.defer(cx, move |window, cx| {
            field.focus_handle(cx).focus(window, cx);
            field.update(cx, |field, cx| field.select_all(window, cx));
        });
        self.rename = Some((input, subscription));
        cx.notify();
    }

    fn finish_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((input, _)) = &self.rename else { return };
        let name = input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let id = self.id;
        self.rename = None;
        self.resting.focus(window, cx);
        perform(window, cx, Some("Renamed"), move |b| b.rename_item(id, &name));
        cx.notify();
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rename = None;
        self.resting.focus(window, cx);
        cx.notify();
    }

    pub(super) fn rename_field(&self, cx: &mut Context<Self>) -> Div {
        let Some((input, _)) = &self.rename else { return div() };
        let empty = input.read(cx).value().trim().is_empty();
        div()
            .flex()
            .flex_1()
            .items_center()
            .gap(dp(8.0))
            .on_action(cx.listener(|page, _: &Escape, window, cx| page.cancel_rename(window, cx)))
            .child(div().flex_1().min_w(dp(200.0)).child(text_input(input, "Folder name")))
            .child(
                Button::new("save-name")
                    .primary()
                    .caption("Save name")
                    .main_off(empty, &tokens(cx))
                    .on_click(cx.listener(|page, _, window, cx| page.finish_rename(window, cx))),
            )
            .child(
                Button::new("cancel-name")
                    .caption("Cancel")
                    .on_click(cx.listener(|page, _, window, cx| page.cancel_rename(window, cx))),
            )
    }

    fn more_button(&self, item: &LibraryItem, cx: &mut Context<Self>) -> impl IntoElement {
        let item = item.clone();
        let kept = self.detail.read(cx).ready().map(|data| keep::Kept::of(data));
        let following = self.detail.read(cx).ready().and_then(|data| data.following);
        let publishers = publishers(self.detail.read(cx).ready().map(|data| data.as_ref()), item.id, cx);
        let page = cx.weak_entity();
        Button::new("more")
            .ghost()
            .icon(Icons::Ellipsis)
            .size(dp(36.0))
            .px(dp(0.0))
            .rounded(px(10.0))
            .accessibility_label("More actions")
            .tooltip("More actions")
            .dropdown_menu(move |menu, window, cx| {
                let follow = Follow { publishers: publishers.clone(), following };
                overflow_menu(menu, &item, kept, follow, page.clone(), window, cx)
            })
    }
}

/// Somebody else who offers versions of a folder, and how they are followed.
#[derive(Clone)]
struct Follow {
    publishers: Vec<(udm_api::DeviceId, String)>,
    following: Option<Following>,
}

/// Those who offer a version of this folder to this PC, or have one.
fn publishers(data: Option<&ItemDetail>, item: udm_api::CollectionId, cx: &App) -> Vec<(udm_api::DeviceId, String)> {
    if !crate::app::store(cx).read(cx).is_social() {
        return Vec::new();
    }
    let people = crate::app::store(cx).read(cx).people();
    let offered = people.incoming.iter().filter(|offer| offer.item == item).map(|offer| &offer.from);
    let held = data.into_iter().flat_map(|data| data.versions.iter().flat_map(|version| &version.peers));
    let mut all: Vec<(udm_api::DeviceId, String)> = Vec::new();
    for peer in offered.chain(held) {
        if !all.iter().any(|(id, _)| *id == peer.id) {
            all.push((peer.id, peer.name.clone()));
        }
    }
    all
}

/// From the version before the installed one to that.
pub(super) fn patch_sides(data: &ItemDetail) -> PatchSides {
    let item = data.item.id;
    let installed = data.versions.iter().find(|version| version.is_current);
    PatchSides {
        from: version_before(&data.versions).map(|version| PatchBase::KnownVersion { item, build: version.build }),
        to: installed.map(|version| PatchTarget::KnownVersion { item, build: version.build }),
    }
}

fn overflow_menu(
    menu: PopupMenu,
    item: &LibraryItem,
    kept: Option<keep::Kept>,
    follow: Follow,
    page: WeakEntity<ItemPage>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let id = item.id;
    let idle = words::is_idle(&item.status);
    let name = item.name.clone();
    let rename = page.clone();
    let menu = menu
        .item(menu_item("Open in Explorer").disabled(item.status == ItemStatus::Missing).on_click({
            let path = item.path.clone();
            move |_, _, cx| cx.reveal_path(&path)
        }))
        .item(menu_item("Rename…").on_click(move |_, window, cx| {
            let _ = rename.update(cx, |page, cx| page.start_rename(window, cx));
        }))
        .separator()
        .item(menu_item("Check files").disabled(!idle).on_click(move |_, window, cx| {
            perform(window, cx, None, move |b| b.check_files(id));
        }))
        .item(menu_item("Keep as a new version…").disabled(!idle).on_click({
            let item = item.clone();
            move |_, window, cx| record_changes(&item, window, cx)
        }))
        .item(menu_item("Save a version file…").disabled(!idle).on_click({
            let (page, name) = (page.clone(), name.clone());
            move |_, window, cx| {
                let _ = page.update(cx, |page, cx| page.export_information(&name, window, cx));
            }
        }))
        .when(!sharing_is_on(cx), |menu| {
            menu.item(menu_item("Share…").disabled(!idle).on_click(move |_, window, cx| {
                nav::open_dialog(Dialog::Share { item: id, with: Vec::new() }, window, cx);
            }))
        });
    let menu = follow.publishers.iter().fold(menu, |menu, (publisher, who)| {
        let (publisher, who, folder) = (*publisher, who.clone(), name.clone());
        let now = follow.following.filter(|f| f.publisher == publisher).map_or(FollowMode::Off, |f| f.mode);
        menu.submenu(format!("New versions from {who}"), window, cx, move |menu, _, _| {
            let choices = [
                (FollowMode::Off, "Only show them"),
                (FollowMode::Notify, "Tell me"),
                (FollowMode::Install, "Install them automatically…"),
            ];
            choices.into_iter().fold(menu, |menu, (mode, label)| {
                let (who, folder) = (who.clone(), folder.clone());
                menu.item(PopupMenuItem::new(label).checked(now == mode).on_click(move |_, window, cx| match mode {
                    FollowMode::Install => {
                        people::ask_to_install(id, publisher, &who, &folder, window, cx);
                    }
                    _ => people::follow(id, Following { publisher, mode }, window, cx),
                }))
            })
        })
    });
    let menu = menu
        .map(|menu| match kept {
            Some(kept) => {
                menu.submenu("Keep previous versions", window, cx, move |menu, _, _| keep::menu(menu, id, kept))
            }
            None => menu,
        })
        .item(
            menu_item("Free up space…")
                .on_click(move |_, window, cx| nav::open_dialog(Dialog::cleanup(Some(id)), window, cx)),
        )
        .separator()
        .item(menu_item("Apply a patch…").on_click(|_, window, cx| nav::apply_patch(None, window, cx)))
        .item(menu_item("Settings").on_click(|_, window, cx| {
            nav::open_settings(SettingsSection::default(), window, cx);
        }))
        .separator();
    let path = item.path.display().to_string();
    menu.item(menu_item("Remove from library…").on_click(move |_, window, cx| {
        let spec = ConfirmSpec {
            title: format!("Remove {name} from your library?").into(),
            message: format!(
                "The files in {path} stay exactly as they are. UDM only forgets this folder, its kept versions and \
                 its version information."
            )
            .into(),
            action: "Remove from library".into(),
            destructive: true,
        };
        confirm(spec, window, cx, move |window, cx| {
            perform_then(
                window,
                cx,
                move |b| b.remove_item(id),
                |(), window, cx| {
                    crate::nav::report("Removed from your library. Your files were not touched.", window, cx);
                    nav::back(window, cx);
                },
            );
        });
    }))
}
