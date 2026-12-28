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
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, ItemDetail, PackageId, PackageInfo, ProfileId, ProfileInfo, UpdateSource};

use self::forms::{Form, FormKind};
use self::model::{Entries, entries};
use self::reveal::Reveal;
use super::{Detail, Packages, waiting, words};
use crate::nav::{self, Dialog, ItemTab, Page};
use crate::store;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{EmptyState, Notice, Section, card, rows, toast_failure};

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
    /// *Move up* and *Move down* of each add-on: when one is no longer possible,
    /// the focus goes to the other.
    arrows: HashMap<PackageId, [FocusHandle; 2]>,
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
        let _subscriptions = [
            cx.observe(&detail, |tab, _, cx| tab.settle(cx)),
            cx.observe(&packages, |tab, packages, cx| {
                if let Some(packages) = packages.read(cx).ready() {
                    tab.arrows.retain(|id, _| packages.iter().any(|p| p.id == *id));
                }
                cx.notify();
            }),
        ];
        Self {
            item,
            detail,
            packages,
            chosen: None,
            pending: HashMap::new(),
            form: None,
            arrows: HashMap::new(),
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
            .on_click(move |_, window, cx| nav::open_dialog(Dialog::NewAddon { item, profile }, window, cx))
    }

    fn new_profile_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("new-profile").label("New profile…").track_focus(&self.new_profile).on_click(cx.listener(
            |tab, _, window, cx| {
                tab.open_form(FormKind::NewProfile, String::new(), window, cx);
            },
        ))
    }

    fn open_form_card(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let form = self.form.as_ref()?;
        Some(self.form_card(form, window, cx))
    }

    /// Offered while the folder does not match its active profile.
    fn apply_notice(&self, data: &ItemDetail, profile: &ProfileInfo) -> Option<Notice> {
        let pending = self.pending.get(&profile.id);
        if !profile.is_active || !(profile.needs_apply || pending.is_some()) {
            return None;
        }
        let (item, profile) = (self.item, Some(profile.id));
        // The preview reads the saved list.
        let ready = words::is_idle(&data.item.status) && pending.is_none_or(|pending| pending.saving.is_none());
        Some(
            Notice::info("apply", "Changes are not applied yet")
                .text("Your folder stays as it is until you apply them. You see what changes first.")
                .action(Button::new("apply-changes").primary().label("Apply changes…").disabled(!ready).on_click(
                    move |_, window, cx| {
                        nav::open_dialog(Dialog::Preview(UpdateSource::Profile { item, profile }), window, cx)
                    },
                )),
        )
    }

    /// The add-ons of the chosen profile, and the stored ones it does not use.
    fn addons(
        &mut self,
        data: &ItemDetail,
        profile: &ProfileInfo,
        packages: &[PackageInfo],
        cx: &mut Context<Self>,
    ) -> Div {
        let list = self.list_of(profile);
        let used: Vec<AnyElement> =
            (0..list.len()).filter_map(|at| self.entry_row(profile, &list, at, packages, cx)).collect();
        let unused: Vec<AnyElement> = packages
            .iter()
            .filter(|p| !list.iter().any(|(used, _)| *used == p.id))
            .map(|p| self.stored_row(p, Some((profile, &list)), cx))
            .collect();
        let t = tokens(cx);
        let description = match (used.len(), profile.is_active) {
            (0, _) => "This profile has no add-ons yet, so it is the same as the original files.",
            (1, _) => "Switch it on or off. Your original files are always kept.",
            (_, true) => "The order matters: where two change the same file, the lower one is used.",
            (_, false) => {
                "Changes take effect when you switch to this profile. Where two change the same file, the lower one \
                 is used."
            }
        };
        let section = Section::new(format!("Add-ons in {}", profile.name))
            .description(description)
            .action(self.add_addon_button(Some(profile.id)))
            .children(self.apply_notice(data, profile))
            .when(!used.is_empty(), |section| section.child(rows(used, cx)));
        let rest = (!unused.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(dp(8.0))
                .child(div().text_support().text_color(t.secondary).child("Stored, but not in this profile"))
                .child(rows(unused, cx))
        });
        div().flex().flex_col().gap(dp(16.0)).child(section).children(rest)
    }

    /// Shown when the original files are chosen.
    fn stored(&self, packages: &[PackageInfo], cx: &mut Context<Self>) -> Section {
        let t = tokens(cx);
        let list: Vec<AnyElement> = packages.iter().map(|p| self.stored_row(p, None, cx)).collect();
        Section::new("Stored add-ons")
            .description("The original files use none of these. Choose a profile above to use add-ons.")
            .action(self.add_addon_button(None))
            .map(|section| {
                if list.is_empty() {
                    let none = div().text_body().text_color(t.secondary).child("Nothing is stored yet.");
                    section.child(card(cx).p(dp(16.0)).child(none))
                } else {
                    section.child(rows(list, cx))
                }
            })
    }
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
        if data.profiles.is_empty() && packages.is_empty() && words::is_still_empty(&data) {
            let id = self.item;
            return EmptyState::new(
                Icons::Layers,
                "Nothing to add to yet",
                "Add-ons change the files of a version, and this folder is still empty. Receive a version first.",
            )
            .action(
                Button::new("see-versions")
                    .label("See versions")
                    .on_click(move |_, window, cx| nav::go(Page::Item { id, tab: ItemTab::Versions }, window, cx)),
            )
            .into_any_element();
        }
        if data.profiles.is_empty() && packages.is_empty() {
            let busy = self.form.is_some();
            return div()
                .flex()
                .flex_col()
                .gap(dp(16.0))
                .children(self.open_form_card(window, cx))
                .when(!busy, |tab| {
                    tab.child(
                        EmptyState::new(
                            Icons::Layers,
                            "No add-ons yet",
                            "Add-ons change some files, such as better textures. Switch them on and off without a \
                             second copy of your folder.",
                        )
                        .action(self.add_addon_button(None))
                        .action(self.new_profile_button(cx)),
                    )
                })
                .into_any_element();
        }
        let selection = self.selection(&data.profiles);
        let below = match data.profiles.iter().find(|p| selection == Selection::Profile(p.id)) {
            Some(profile) => self.addons(&data, profile, &packages, cx).into_any_element(),
            None => self.stored(&packages, cx).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(dp(32.0))
            .child(
                Section::new("Profiles")
                    .description("Choose one to see its add-ons. Your folder changes only when you switch to it.")
                    .action(self.new_profile_button(cx))
                    .children(self.open_form_card(window, cx))
                    .child(self.choices(&data, selection, cx)),
            )
            .child(below)
            .into_any_element()
    }
}
