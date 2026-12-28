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
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    CollectionId, ItemDetail, JobId, JobOutcome, JobState, PackageId, PackageInfo, ProfileId, ProfileInfo, UpdateSource,
};

use self::forms::{Form, FormKind};
use self::model::{Entries, entries};
use self::reveal::Reveal;
use super::{Detail, Packages, waiting, words};
use crate::nav::{self, Dialog};
use crate::store::{self, JobWatch};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{EmptyState, JobRow, Notice, Section, card, menu_item, rows, toast, toast_failure};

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

/// An add-on being made: the job, and the profile that gets it.
struct Import {
    name: String,
    into: Option<ProfileId>,
    row: Entity<JobRow>,
    _watch: JobWatch,
}

pub struct ProfilesTab {
    item: CollectionId,
    detail: Detail,
    packages: Packages,
    /// `None` follows the active profile.
    chosen: Option<Selection>,
    pending: HashMap<ProfileId, Pending>,
    form: Option<Form>,
    import: Option<Import>,
    /// *Move up* and *Move down* of each add-on: when one is no longer possible,
    /// the focus goes to the other.
    arrows: HashMap<PackageId, [FocusHandle; 2]>,
    /// Of the page, to bring into view what the user just made or moved.
    scroll: ScrollHandle,
    reveal: Option<Reveal>,
    /// Where the focus goes when a form closes.
    new_profile: FocusHandle,
    add_addon: FocusHandle,
    _picking: Option<Task<()>>,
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
            import: None,
            arrows: HashMap::new(),
            scroll,
            reveal: None,
            new_profile: cx.focus_handle(),
            add_addon: cx.focus_handle(),
            _picking: None,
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

    /// The add-on is being made; its progress shows until the profile has it.
    fn follow_import(&mut self, name: String, job: JobId, window: &mut Window, cx: &mut Context<Self>) {
        let into = match self.data(cx).map(|data| self.selection(&data.profiles)) {
            Some(Selection::Profile(id)) => Some(id),
            _ => None,
        };
        // A failure stays in the row, with its advice.
        let _watch = JobWatch::new(job, window, cx, |tab: &mut Self, job, window, cx| match &job.state {
            JobState::Completed(JobOutcome::PackageImported(package)) => tab.imported(*package, window, cx),
            JobState::Cancelled => {
                tab.import = None;
                cx.notify();
            }
            _ => {}
        });
        self.import = Some(Import { name, into, row: cx.new(|cx| JobRow::new(job, cx)), _watch });
        cx.notify();
    }

    /// Stored, and offered to the profile that was open, switched off: importing
    /// never switches anything on.
    fn imported(&mut self, package: PackageId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(import) = self.import.take() else { return };
        let data = self.data(cx);
        let profile = data.as_ref().and_then(|data| data.profiles.iter().find(|p| Some(p.id) == import.into));
        match profile {
            Some(profile) => {
                toast(window, cx, format!("Added {}. It is off until you switch it on.", import.name));
                let mut list = self.list_of(profile);
                list.push((package, false));
                self.set_entries(profile.id, list, window, cx);
            }
            None => toast(window, cx, format!("Added {}. Choose a profile to use it.", import.name)),
        }
        cx.notify();
    }

    fn pick_addon_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let item = Some(self.item);
        let dialog = rfd::AsyncFileDialog::new().set_parent(window).add_filter("Add-on", &["udmaddon"]);
        self._picking = Some(cx.spawn_in(window, async move |_, cx| {
            if let Some(file) = dialog.pick_file().await {
                let file = file.path().to_path_buf();
                let _ = cx.update(|window, cx| nav::open_dialog(Dialog::ImportAddon { file, item }, window, cx));
            }
        }));
    }

    fn add_addon_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = cx.weak_entity();
        Button::new("add-addon")
            .icon(Icons::Plus)
            .label("Add add-on")
            .dropdown_caret(true)
            .track_focus(&self.add_addon)
            .dropdown_menu(move |mut menu, _, _| {
                for (label, kind) in [
                    ("From a folder…", FormKind::FromFolder),
                    ("From a modified copy…", FormKind::FromCopy),
                    ("From the current changes…", FormKind::FromChanges),
                ] {
                    let tab = tab.clone();
                    menu = menu.item(menu_item(label).on_click(move |_, window, cx| {
                        let _ = tab.update(cx, |tab, cx| tab.open_form(kind, String::new(), window, cx));
                    }));
                }
                let tab = tab.clone();
                menu.item(menu_item("From an add-on file…").on_click(move |_, window, cx| {
                    let _ = tab.update(cx, |tab, cx| tab.pick_addon_file(window, cx));
                }))
            })
    }

    fn new_profile_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("new-profile").label("New profile…").track_focus(&self.new_profile).on_click(cx.listener(
            |tab, _, window, cx| {
                tab.open_form(FormKind::NewProfile, String::new(), window, cx);
            },
        ))
    }

    /// The open form, if it belongs to that part of the tab.
    fn open_form_card(&self, addon: bool, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let form = self.form.as_ref().filter(|form| form.kind.is_addon() == addon)?;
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
        window: &Window,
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
            .action(self.add_addon_button(cx))
            .children(self.apply_notice(data, profile))
            .children(self.open_form_card(true, window, cx))
            .children(self.import.as_ref().map(|import| import.row.clone()))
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
    fn stored(&self, packages: &[PackageInfo], window: &Window, cx: &mut Context<Self>) -> Section {
        let t = tokens(cx);
        let list: Vec<AnyElement> = packages.iter().map(|p| self.stored_row(p, None, cx)).collect();
        Section::new("Stored add-ons")
            .description("The original files use none of these. Choose a profile above to use add-ons.")
            .action(self.add_addon_button(cx))
            .children(self.open_form_card(true, window, cx))
            .children(self.import.as_ref().map(|import| import.row.clone()))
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
        if data.profiles.is_empty() && packages.is_empty() {
            let busy = self.form.is_some() || self.import.is_some();
            return div()
                .flex()
                .flex_col()
                .gap(dp(16.0))
                .children(self.open_form_card(true, window, cx))
                .children(self.open_form_card(false, window, cx))
                .children(self.import.as_ref().map(|import| import.row.clone()))
                .when(!busy, |tab| {
                    tab.child(
                        EmptyState::new(
                            Icons::Layers,
                            "No add-ons yet",
                            "Add-ons change some files, such as better textures. Switch them on and off without a \
                             second copy of your folder.",
                        )
                        .action(self.add_addon_button(cx))
                        .action(self.new_profile_button(cx)),
                    )
                })
                .into_any_element();
        }
        let selection = self.selection(&data.profiles);
        let below = match data.profiles.iter().find(|p| selection == Selection::Profile(p.id)) {
            Some(profile) => self.addons(&data, profile, &packages, window, cx).into_any_element(),
            None => self.stored(&packages, window, cx).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(dp(32.0))
            .child(
                Section::new("Profiles")
                    .description("Choose one to see its add-ons. Your folder changes only when you switch to it.")
                    .action(self.new_profile_button(cx))
                    .children(self.open_form_card(false, window, cx))
                    .child(self.choices(&data, selection, cx)),
            )
            .child(below)
            .into_any_element()
    }
}
