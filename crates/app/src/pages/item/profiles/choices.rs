//! Which set of add-ons is looked at, the original files or a profile, and what
//! can be done with it as a whole.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu};
use gpui_kit::*;
use udm_api::{ItemDetail, ProfileId, ProfileInfo, UpdateSource};

use super::forms::FormKind;
use super::{ProfilesTab, Selection, muted};
use crate::nav::{self, Dialog};
use crate::pages::item::words;
use crate::store::perform;
use crate::theme::dp;
use crate::ui::{ButtonExt as _, ConfirmSpec, confirm, menu_item};

impl ProfilesTab {
    pub(super) fn choices(&self, data: &ItemDetail, selected: Selection, cx: &mut Context<Self>) -> Div {
        let in_use = data.profiles.iter().find(|profile| profile.is_active).map(|profile| profile.id);
        let targets: Vec<Selection> = std::iter::once(Selection::Original)
            .chain(data.profiles.iter().map(|profile| Selection::Profile(profile.id)))
            .collect();
        let labels: Vec<String> = std::iter::once("Original files".to_string())
            .chain(data.profiles.iter().map(|profile| profile.name.clone()))
            .collect();
        let at = targets.iter().position(|target| *target == selected).unwrap_or(0);
        let tab = cx.weak_entity();
        let shown = labels[at].clone();
        let pick = Button::new("profile-pick")
            .label(shown.clone())
            .accessibility_label(format!("Profile: {shown}"))
            .dropdown_caret(true)
            .sized()
            .dropdown_menu(move |mut menu, _, _| {
                for (index, (label, target)) in labels.iter().zip(&targets).enumerate() {
                    let (tab, target) = (tab.clone(), *target);
                    menu = menu.item(menu_item(label.clone()).checked(index == at).on_click(move |_, _, cx| {
                        let _ = tab.update(cx, |tab, cx| tab.select(target, cx));
                    }));
                }
                menu
            });
        let chosen = data.profiles.iter().find(|profile| selected == Selection::Profile(profile.id));
        let id = self.item;
        let active = chosen.map_or(in_use.is_none(), |profile| profile.is_active);
        let switch = (!active).then(|| {
            let profile = chosen.map(|profile| profile.id);
            let name = chosen.map_or_else(|| "Original files".to_string(), |profile| profile.name.clone());
            Button::new("switch-profile")
                .label("Use this…")
                .accessibility_label(format!("Use {name}"))
                .sized()
                .disabled(!words::is_idle(&data.item.status))
                .on_click(move |_, window, cx| {
                    nav::open_dialog(Dialog::Preview(UpdateSource::Profile { item: id, profile }), window, cx)
                })
        });
        // Which one the folder has now is said on that one only.
        let state = match switch {
            Some(switch) => switch.into_any_element(),
            None => muted("In use", cx).into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap(dp(12.0))
            .child(pick)
            .child(state)
            .child(div().flex_1())
            .child(self.profile_menu(chosen, cx))
    }

    /// Makes a new profile, and what can be done with the one that is shown.
    fn profile_menu(&self, shown: Option<&ProfileInfo>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = cx.weak_entity();
        let shown = shown.map(|profile| (profile.id, profile.name.clone(), profile.is_active));
        Button::new("profile-more")
            .ghost()
            .icon(Icons::Ellipsis)
            .h(dp(32.0))
            .w(dp(32.0))
            .px(dp(0.0))
            .accessibility_label("Profile actions")
            .tooltip("Profile actions")
            .track_focus(&self.new_profile)
            .dropdown_menu(move |menu, _, _| {
                let new = tab.clone();
                let menu = menu.item(menu_item("New profile…").on_click(move |_, window, cx| {
                    let _ = new.update(cx, |tab, cx| tab.open_form(FormKind::NewProfile, String::new(), window, cx));
                }));
                match &shown {
                    Some((id, name, active)) => actions(menu.separator(), &tab, *id, name, *active),
                    None => menu,
                }
            })
    }
}

fn actions(menu: PopupMenu, tab: &WeakEntity<ProfilesTab>, id: ProfileId, name: &str, active: bool) -> PopupMenu {
    let rename = (tab.clone(), name.to_string());
    let duplicate = (tab.clone(), name.to_string());
    let delete = name.to_string();
    menu.item(menu_item("Rename…").on_click(move |_, window, cx| {
        let (tab, name) = rename.clone();
        let _ = tab.update(cx, |tab, cx| tab.open_form(FormKind::Rename(id), name, window, cx));
    }))
    .item(menu_item("Duplicate…").on_click(move |_, window, cx| {
        let (tab, name) = duplicate.clone();
        let _ = tab.update(cx, |tab, cx| tab.open_form(FormKind::Duplicate(id), format!("{name} copy"), window, cx));
    }))
    .item(
        menu_item(if active { "Delete profile (in use)" } else { "Delete profile…" }).disabled(active).on_click(
            move |_, window, cx| {
                let spec = ConfirmSpec {
                    title: format!("Delete the profile {delete}?").into(),
                    message: "Its add-ons stay stored and other profiles keep them. Your files do not change.".into(),
                    action: "Delete profile".into(),
                    destructive: true,
                };
                confirm(spec, window, cx, move |window, cx| {
                    perform(window, cx, Some("Profile deleted"), move |b| b.delete_profile(id));
                });
            },
        ),
    )
}
