//! Which set of add-ons is looked at, the original files or a profile, and what
//! can be done with it as a whole.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use udm_api::{CollectionId, ItemDetail, ProfileId, ProfileInfo, UpdateSource};

use super::{ProfilesTab, Selection, muted};
use crate::nav::{self, Dialog, ProfileForm};
use crate::pages::item::words;
use crate::store::perform;
use crate::theme::{dp, tokens};
use crate::ui::menu::{MenuItem, MenuRow, menu};
use crate::ui::{ButtonExt as _, ConfirmSpec, confirm, dropdown};

impl ProfilesTab {
    pub(super) fn choices(
        &self,
        data: &ItemDetail,
        selected: Selection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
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
        let trigger = dropdown("profile-pick", shown.clone(), format!("Profile: {shown}"), cx).max_w(dp(280.0));
        let rows = move |_: &mut App| {
            let row = |(index, (label, target)): (usize, (&String, &Selection))| {
                let (tab, target) = (tab.clone(), *target);
                let choose = move |_: &mut Window, cx: &mut App| {
                    let _ = tab.update(cx, |tab, cx| tab.select(target, cx));
                };
                MenuRow::new(label.clone(), choose).chosen(index == at).into()
            };
            labels.iter().zip(&targets).enumerate().map(row).collect()
        };
        let pick = menu("profiles", trigger, rows, window, cx);
        let chosen = data.profiles.iter().find(|profile| selected == Selection::Profile(profile.id));
        let id = self.item;
        let active = chosen.map_or(in_use.is_none(), |profile| profile.is_active);
        let switch = (!active).then(|| {
            let profile = chosen.map(|profile| profile.id);
            let name = chosen.map_or_else(|| "Original files".to_string(), |profile| profile.name.clone());
            Button::new("switch-profile")
                .caption("Use this…")
                .accessibility_label(format!("Use {name}"))
                .off(!words::is_idle(&data.item.status), &tokens(cx))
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
            .child(self.profile_menu(chosen, window, cx))
    }

    /// Makes a new profile, and what can be done with the one that is shown.
    fn profile_menu(&self, shown: Option<&ProfileInfo>, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let shown = shown.map(|profile| (profile.id, profile.name.clone(), profile.is_active));
        let item = self.item;
        let trigger = Button::new("profile-more")
            .ghost()
            .icon(Icons::Ellipsis)
            .size(dp(36.0))
            .px(dp(0.0))
            .rounded(px(10.0))
            .accessibility_label("Profile actions")
            .tooltip("Profile actions");
        let rows = move |_: &mut App| {
            let mut rows = vec![opens("New profile…", item, ProfileForm::New).into()];
            if let Some((id, name, active)) = &shown {
                rows.push(MenuItem::Line);
                rows.push(opens("Rename…", item, ProfileForm::Rename(*id)).into());
                rows.push(opens("Duplicate…", item, ProfileForm::Duplicate(*id)).into());
                rows.push(delete(*id, name.clone(), *active).into());
            }
            rows
        };
        menu("profile-menu", trigger, rows, window, cx)
    }
}

/// The dialog of a profile's name.
pub(super) fn opens(label: &'static str, item: CollectionId, form: ProfileForm) -> MenuRow {
    MenuRow::new(label, move |window, cx| nav::open_dialog(Dialog::Profile { item, form }, window, cx))
}

fn delete(id: ProfileId, name: String, active: bool) -> MenuRow {
    let row = MenuRow::new("Delete profile…", move |window, cx| {
        let spec = ConfirmSpec {
            title: format!("Delete the profile {name}?").into(),
            message: "Its add-ons stay stored and other profiles keep them. Your files do not change.".into(),
            action: "Delete profile".into(),
            destructive: true,
        };
        confirm(spec, window, cx, move |window, cx| {
            perform(window, cx, Some("Profile deleted"), move |b| b.delete_profile(id));
        });
    });
    if active { row.off(true).value("In use") } else { row }
}
