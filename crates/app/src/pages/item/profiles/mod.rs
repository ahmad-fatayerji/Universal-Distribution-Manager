//! Original files, the profiles made of add-ons, and the add-ons of the chosen
//! profile. Nothing on disk changes before the preview that *Switch* and *Apply
//! changes* lead to.

mod addons;
mod choices;
mod forms;
mod model;
mod reveal;

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use udm_api::{CollectionId, ItemDetail, PackageInfo, ProfileId, ProfileInfo, UpdateSource};

use self::forms::{Form, FormKind};
use self::model::{Entries, entries};
use self::reveal::Reveal;
use super::{Detail, Packages, bottom_bar, waiting, words};
use crate::nav::{self, Dialog};
use crate::store;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, EmptyState, surface, toast_failure};

/// What the lower half of the tab is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Selection {
    Original,
    Profile(ProfileId),
}

/// A changed list that is shown at once and saved in the background.
struct Pending {
    list: Entries,
    saving: Option<Task<()>>,
    /// Changed again while it was being saved.
    again: bool,
}

pub struct ProfilesTab {
    item: CollectionId,
    detail: Detail,
    packages: Packages,
    /// `None` follows the active profile.
    chosen: Option<Selection>,
    pending: HashMap<ProfileId, Pending>,
    form: Option<Form>,
    /// Of the page, to bring into view what the user just made or moved.
    scroll: ScrollHandle,
    reveal: Option<Reveal>,
    /// Where the focus goes when a form closes.
    new_profile: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl ProfilesTab {
    pub fn new(
        item: CollectionId,
        detail: Detail,
        packages: Packages,
        scroll: ScrollHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let _subscriptions =
            [cx.observe(&detail, |tab, _, cx| tab.settle(cx)), cx.observe(&packages, |_, _, cx| cx.notify())];
        Self {
            item,
            detail,
            packages,
            chosen: None,
            pending: HashMap::new(),
            form: None,
            scroll,
            reveal: None,
            new_profile: cx.focus_handle(),
            _subscriptions,
        }
    }

    fn data(&self, cx: &App) -> Option<Arc<ItemDetail>> {
        self.detail.read(cx).ready().cloned()
    }

    /// The engine's list is here: what is shown ahead of it has done its work,
    /// except for a list that is still on its way.
    fn settle(&mut self, cx: &mut Context<Self>) {
        self.pending.retain(|_, pending| pending.saving.is_some());
        cx.notify();
    }

    fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.chosen = Some(selection);
        cx.notify();
    }

    fn selection(&self, profiles: &[ProfileInfo]) -> Selection {
        let active = || profiles.iter().find(|p| p.is_active).map_or(Selection::Original, |p| Selection::Profile(p.id));
        match self.chosen {
            Some(Selection::Profile(id)) if !profiles.iter().any(|p| p.id == id) => active(),
            Some(chosen) => chosen,
            None => active(),
        }
    }

    fn list_of(&self, profile: &ProfileInfo) -> Entries {
        self.pending.get(&profile.id).map_or_else(|| entries(profile), |pending| pending.list.clone())
    }

    fn set_entries(&mut self, profile: ProfileId, list: Entries, window: &mut Window, cx: &mut Context<Self>) {
        let pending =
            self.pending.entry(profile).or_insert_with(|| Pending { list: Vec::new(), saving: None, again: false });
        pending.list = list;
        if pending.saving.is_some() {
            pending.again = true;
        } else {
            self.save(profile, window, cx);
        }
        cx.notify();
    }

    /// One save at a time for each profile, so that the last change wins.
    fn save(&mut self, profile: ProfileId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.get_mut(&profile) else { return };
        let list = pending.list.clone();
        pending.saving = Some(store::run_in(
            window,
            cx,
            move |b| b.set_profile_packages(profile, list),
            move |tab: &mut Self, result, window, cx| {
                let Some(pending) = tab.pending.get_mut(&profile) else { return };
                if std::mem::take(&mut pending.again) {
                    return tab.save(profile, window, cx);
                }
                pending.saving = None;
                if let Err(failure) = result {
                    tab.pending.remove(&profile);
                    toast_failure(window, cx, &failure);
                }
                cx.notify();
            },
        ));
    }

    /// Opens the dialog that makes an add-on, for this folder and the profile
    /// that is being looked at.
    fn add_addon_button(&self, profile: Option<ProfileId>) -> Button {
        let item = self.item;
        Button::new("add-addon")
            .icon(Icons::Plus)
            .label("Add add-on…")
            .sized()
            .on_click(move |_, window, cx| nav::open_dialog(Dialog::NewAddon { item, profile }, window, cx))
    }

    fn open_form_card(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let form = self.form.as_ref()?;
        Some(self.form_card(form, window, cx))
    }

    /// The one button that applies what was switched, while the folder does not
    /// match its active profile. At the bottom of the page, because the list can be
    /// longer than the window.
    pub(super) fn bar(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let data = self.data(cx)?;
        let profile = data.profiles.iter().find(|profile| profile.is_active)?;
        let pending = self.pending.get(&profile.id);
        if !(profile.needs_apply || pending.is_some()) {
            return None;
        }
        let t = tokens(cx);
        let (item, id) = (self.item, Some(profile.id));
        // The preview reads the saved list.
        let ready = words::is_idle(&data.item.status) && pending.is_none_or(|pending| pending.saving.is_none());
        let text = format!("{} is not applied to your folder yet", profile.name);
        let content = div()
            .flex()
            .items_center()
            .gap(dp(12.0))
            .child(div().flex_1().min_w_0().truncate().text_support().text_color(t.fg_muted).child(text.clone()))
            .child(Button::new("apply-changes").primary().label("Apply changes…").sized().off(!ready, &t).on_click(
                move |_, window, cx| {
                    nav::open_dialog(Dialog::Preview(UpdateSource::Profile { item, profile: id }), window, cx)
                },
            ));
        Some(bottom_bar(text, content, window, cx).into_any_element())
    }

    /// Every add-on there is, with a switch for the chosen profile.
    fn addons(&mut self, profile: &ProfileInfo, packages: &[PackageInfo], cx: &mut Context<Self>) -> Div {
        let list = self.list_of(profile);
        let used = list.iter().filter_map(|(id, _)| packages.iter().find(|package| package.id == *id));
        let unused = packages.iter().filter(|package| !list.iter().any(|(used, _)| *used == package.id));
        let rows: Vec<AnyElement> =
            used.chain(unused).map(|package| self.addon_row(package, Some((profile, &list)), packages, cx)).collect();
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .child(match rows.is_empty() {
                true => muted("No add-ons yet", cx),
                false => surface(cx).children(rows),
            })
            .child(div().flex().child(self.add_addon_button(Some(profile.id))))
    }

    /// The stored add-ons while no profile says which are used.
    fn stored(&mut self, packages: &[PackageInfo], cx: &mut Context<Self>) -> Div {
        let rows: Vec<AnyElement> =
            packages.iter().map(|package| self.addon_row(package, None, packages, cx)).collect();
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .child(muted("A profile says which add-ons are used", cx))
            .child(surface(cx).children(rows))
            .child(div().flex().gap(dp(8.0)).child(self.new_profile_button(cx)).child(self.add_addon_button(None)))
    }

    fn new_profile_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("new-profile")
            .label("New profile…")
            .sized()
            .track_focus(&self.new_profile)
            .on_click(cx.listener(|tab, _, window, cx| tab.open_form(FormKind::NewProfile, String::new(), window, cx)))
    }
}

fn muted(text: &'static str, cx: &App) -> Div {
    div().text_support().text_color(tokens(cx).fg_muted).child(text)
}

impl Render for ProfilesTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(waiting) =
            waiting("profiles-error", &self.detail, cx).or_else(|| waiting("addons-error", &self.packages, cx))
        {
            return waiting;
        }
        let (Some(data), Some(packages)) = (self.data(cx), self.packages.read(cx).ready().cloned()) else {
            return Empty.into_any_element();
        };
        if data.profiles.is_empty() && packages.is_empty() {
            // A folder that is still empty has nothing that add-ons could change.
            let text = if words::is_still_empty(&data) {
                "Add-ons can be added once a version is in the folder."
            } else {
                "Add-ons change some files, such as better textures."
            };
            let empty = EmptyState::new(Icons::Layers, "No add-ons yet", text);
            let empty = if words::is_still_empty(&data) || self.form.is_some() {
                empty
            } else {
                empty.action(self.add_addon_button(None))
            };
            return div().children(self.open_form_card(window, cx)).child(empty).into_any_element();
        }
        let selection = self.selection(&data.profiles);
        let below = match data.profiles.iter().find(|p| selection == Selection::Profile(p.id)) {
            Some(profile) => self.addons(profile, &packages, cx),
            None if data.profiles.is_empty() => self.stored(&packages, cx),
            None => muted("Your folder without any add-ons", cx),
        };
        // Without a profile there is nothing to choose between.
        let choices = (!data.profiles.is_empty()).then(|| self.choices(&data, selection, cx));
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .children(choices)
            .children(self.open_form_card(window, cx))
            .child(below)
            .into_any_element()
    }
}
