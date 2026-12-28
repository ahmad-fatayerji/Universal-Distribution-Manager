//! The list of the original files and the profiles, and what can be done with a
//! profile as a whole.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{Disableable as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{ItemDetail, ProfileInfo, UpdateSource, format};

use super::forms::FormKind;
use super::{ProfilesTab, Selection};
use crate::nav::{self, Dialog};
use crate::pages::item::words;
use crate::store::perform;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ConfirmSpec, StatusBadge, Tone, card, confirm, menu_item};

fn about(profile: &ProfileInfo) -> String {
    let all = profile.packages.len() as u64;
    let on = profile.packages.iter().filter(|e| e.enabled).count() as u64;
    if all == 0 {
        return "No add-ons".into();
    }
    format!("{} of {} switched on", format::count(on), format::plural(all, "add-on", "add-ons"))
}

impl ProfilesTab {
    pub(super) fn choices(&self, data: &ItemDetail, selected: Selection, cx: &mut Context<Self>) -> Div {
        let profiles = data.profiles.iter().map(Some);
        let list: Vec<Div> = std::iter::once(None)
            .chain(profiles)
            .map(|choice| {
                let target = choice.map_or(Selection::Original, |profile| Selection::Profile(profile.id));
                self.choice(data, choice, target, target == selected, cx)
            })
            .collect();
        card(cx).p(dp(4.0)).gap(dp(2.0)).children(list)
    }

    /// One choice: the original files, or a profile.
    fn choice(
        &self,
        data: &ItemDetail,
        choice: Option<&ProfileInfo>,
        target: Selection,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = tokens(cx);
        let id = self.item;
        let active = choice.map_or_else(|| !data.profiles.iter().any(|p| p.is_active), |profile| profile.is_active);
        let (icon, name, about) = match choice {
            Some(profile) => (Icons::Layers, profile.name.clone(), about(profile)),
            None => (Icons::Folder, "Original files".into(), "Your folder without any add-ons".into()),
        };
        let key = choice.map_or(0, |p| p.id.0.as_u128() as u64);
        let profile = choice.map(|p| p.id);
        let switch = (!active).then(|| {
            Button::new(("switch-profile", key))
                .label("Switch to this…")
                .accessibility_label(format!("Switch to {name}"))
                .disabled(!words::is_idle(&data.item.status))
                .on_click(move |_, window, cx| {
                    nav::open_dialog(Dialog::Preview(UpdateSource::Profile { item: id, profile }), window, cx)
                })
        });
        let pick = Button::new(("choose", key))
            .ghost()
            .flex_1()
            .min_w_0()
            .h(dp(56.0))
            .px(dp(0.0))
            .accessibility_label(format!("Show {name}"))
            .aria_selected(selected)
            .on_click(cx.listener(move |tab, _, _, cx| tab.select(target, cx)))
            .child(
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(dp(12.0))
                    .pr(dp(8.0))
                    // The same mark as in the sidebar.
                    .child(div().w(dp(3.0)).h(dp(32.0)).rounded_full().when(selected, |mark| mark.bg(t.primary)))
                    .child(Icon::new(icon).flex_none().size(dp(20.0)).text_color(t.secondary))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_item_name().truncate().child(name.clone()))
                            .child(div().text_support().text_color(t.secondary).truncate().child(about)),
                    ),
            );
        let menu = match choice {
            Some(profile) => self.profile_menu(profile, cx).into_any_element(),
            // Keeps the column of buttons straight.
            None => div().w(dp(32.0)).flex_none().into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap(dp(8.0))
            .pr(dp(8.0))
            .rounded(dp(8.0))
            .when(selected, |row| row.bg(t.muted))
            .child(pick)
            .when(active, |row| row.child(StatusBadge::new("In use", Icons::CircleCheck, Tone::Success)))
            .children(switch)
            .child(menu)
    }

    fn profile_menu(&self, profile: &ProfileInfo, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = cx.weak_entity();
        let (id, name, active) = (profile.id, profile.name.clone(), profile.is_active);
        Button::new(("profile-more", id.0.as_u128() as u64))
            .ghost()
            .flex_none()
            .w(dp(32.0))
            .icon(Icons::Ellipsis)
            .accessibility_label(format!("Profile actions: {name}"))
            .tooltip("Rename, duplicate or delete")
            .dropdown_menu(move |menu, _, _| {
                let rename = (tab.clone(), name.clone());
                let duplicate = (tab.clone(), name.clone());
                let delete = name.clone();
                menu.item(menu_item("Rename…").on_click(move |_, window, cx| {
                    let (tab, name) = rename.clone();
                    let _ = tab.update(cx, |tab, cx| tab.open_form(FormKind::Rename(id), name, window, cx));
                }))
                .item(menu_item("Duplicate…").on_click(move |_, window, cx| {
                    let (tab, name) = duplicate.clone();
                    let _ = tab.update(cx, |tab, cx| {
                        tab.open_form(FormKind::Duplicate(id), format!("{name} copy"), window, cx)
                    });
                }))
                .item(
                    menu_item(if active { "Delete profile (in use)" } else { "Delete profile…" })
                        .disabled(active)
                        .on_click(move |_, window, cx| {
                            let spec = ConfirmSpec {
                                title: format!("Delete the profile {delete}?").into(),
                                message: "Its add-ons stay stored and other profiles keep them. Your files do not \
                                          change."
                                    .into(),
                                action: "Delete profile".into(),
                                destructive: true,
                            };
                            confirm(spec, window, cx, move |window, cx| {
                                perform(window, cx, Some("Profile deleted"), move |b| b.delete_profile(id));
                            });
                        }),
                )
            })
    }
}
