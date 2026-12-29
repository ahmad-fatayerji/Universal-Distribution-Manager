//! The add-ons of a folder, and the profiles that say which of them are used.
//! Nothing on disk changes before the preview that *Use this* and *Apply
//! changes* lead to.

mod addons;
mod choices;
mod model;
mod reveal;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::Button;
use gpui_kit::*;
use udm_api::{
    CollectionId, ItemDetail, JobInfo, JobKind, PackageId, PackageInfo, ProfileId, ProfileInfo, UpdateSource,
};

use self::model::{Entries, entries};
use self::reveal::Reveal;
use super::{Detail, Packages, Part, waiting, words};
use crate::flows::change::model::{not_restored_help, not_restored_title};
use crate::flows::on_page;
use crate::nav::{self, Dialog, MadeProfile};
use crate::store;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::page::Foot;
use crate::ui::room::Room;
use crate::ui::{ghost_in_folder, neutral_button, toast_failure};

/// What the lower half of the tab is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Selection {
    Original,
    Profile(ProfileId),
}

/// The lists as the folders had them when they were last seen to match, which is
/// what *Discard* goes back to. It outlives the page.
#[derive(Default)]
struct Applied(HashMap<ProfileId, Entries>);

impl Global for Applied {}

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
    /// Of the page, to bring into view what the user just moved.
    scroll: ScrollHandle,
    reveal: Option<Reveal>,
    /// The first profile is being made.
    making: Option<Task<()>>,
    _subscriptions: [Subscription; 3],
}

/// The profile that is made when the first add-on is switched on. The other choice
/// beside it is *Original files*.
const FIRST_PROFILE: &str = "With add-ons";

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
            cx.observe(&packages, |_, _, cx| cx.notify()),
            cx.observe_global::<MadeProfile>(|tab, cx| {
                let made = cx.global::<MadeProfile>().0;
                tab.select(Selection::Profile(made), cx);
            }),
        ];
        let mut tab = Self {
            item,
            detail,
            packages,
            chosen: None,
            pending: HashMap::new(),
            scroll,
            reveal: None,
            making: None,
            _subscriptions,
        };
        // The page has read the folder already, if another part was opened first.
        tab.settle(cx);
        tab
    }

    fn data(&self, cx: &App) -> Option<Arc<ItemDetail>> {
        self.detail.read(cx).ready().cloned()
    }

    /// The engine's list is here: what is shown ahead of it has done its work,
    /// except for a list that is still on its way.
    fn settle(&mut self, cx: &mut Context<Self>) {
        self.pending.retain(|_, pending| pending.saving.is_some());
        if let Some(data) = self.data(cx) {
            for profile in data.profiles.iter().filter(|profile| !profile.needs_apply) {
                cx.default_global::<Applied>().0.insert(profile.id, entries(profile));
            }
        }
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

    /// Switches an add-on on where no profile says yet which are used. Nobody has to
    /// know about profiles for that. What it changes is shown first, as always.
    fn use_first(&mut self, package: PackageId, window: &mut Window, cx: &mut Context<Self>) {
        if self.making.is_some() {
            return;
        }
        let item = self.item;
        self.making = Some(store::run_in(
            window,
            cx,
            move |b| {
                let profile = b.create_profile(item, FIRST_PROFILE, &[])?;
                b.set_profile_packages(profile, vec![(package, true)])?;
                Ok(profile)
            },
            move |tab: &mut Self, made, window, cx| {
                tab.making = None;
                match made {
                    Ok(profile) => {
                        tab.select(Selection::Profile(profile), cx);
                        let source = UpdateSource::Profile { item, profile: Some(profile) };
                        nav::open_dialog(Dialog::Preview(source), window, cx);
                    }
                    Err(failure) => toast_failure(window, cx, &failure),
                }
            },
        ));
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
        neutral_button("add-addon", "Add an add-on…")
            .icon(Icons::Plus)
            .on_click(move |_, window, cx| nav::open_dialog(Dialog::NewAddon { item, profile }, window, cx))
    }

    /// The active profile while the folder does not match it, and whether it
    /// can be applied now.
    fn waiting_change(&self, cx: &App) -> Option<(ProfileInfo, bool)> {
        let data = self.data(cx)?;
        let profile = data.profiles.iter().find(|profile| profile.is_active)?;
        let pending = self.pending.get(&profile.id);
        if !(profile.needs_apply || pending.is_some()) {
            return None;
        }
        // The preview reads the saved list.
        let ready = words::is_idle(&data.item.status) && pending.is_none_or(|pending| pending.saving.is_none());
        Some((profile.clone(), ready))
    }

    /// What applying would do, in the words of one add-on where it is only one.
    fn change_line(&self, profile: &ProfileInfo, cx: &App) -> String {
        let list = self.list_of(profile);
        let on = |list: &Entries, id| list.iter().any(|&(listed, on)| listed == id && on);
        let applied = cx.try_global::<Applied>().and_then(|applied| applied.0.get(&profile.id)).cloned();
        let packages = self.packages.read(cx).ready().cloned().unwrap_or_default();
        let turned: Vec<String> = applied
            .map(|applied| {
                packages
                    .iter()
                    .filter(|package| on(&applied, package.id) != on(&list, package.id))
                    .map(|package| {
                        let goes = if on(&list, package.id) { "comes on" } else { "goes off" };
                        format!("{} {goes}.", package.name)
                    })
                    .collect()
            })
            .unwrap_or_default();
        match turned.as_slice() {
            [one] => one.clone(),
            _ => format!("{} is not applied to your folder yet.", profile.name),
        }
    }

    fn discard(&mut self, profile: ProfileId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(list) = cx.try_global::<Applied>().and_then(|applied| applied.0.get(&profile).cloned()) {
            self.set_entries(profile, list, window, cx);
        }
    }

    /// The change of add-ons that runs in this folder.
    fn switching(&self, cx: &App) -> Option<JobInfo> {
        let store = crate::app::store(cx).read(cx);
        let job = store.job(store.item(self.item)?.active_job?)?;
        (job.kind == JobKind::SwitchProfile && job.state.is_active()).then(|| job.clone())
    }

    /// The foot of the folder while something that was switched is not applied, and
    /// while it is.
    fn foot(&self, cx: &mut Context<Self>) -> Option<Foot> {
        if let Some(job) = self.switching(cx) {
            return Some(on_page::foot("Changing the add-ons", &job, cx));
        }
        let Some((profile, ready)) = self.waiting_change(cx) else { return self.lost(cx) };
        let (item, id) = (self.item, profile.id);
        let line = self.change_line(&profile, cx);
        let known = cx.try_global::<Applied>().is_some_and(|applied| applied.0.contains_key(&id));
        let mut foot = Foot::new("Not applied yet").line(line, cx);
        if known {
            let discard = neutral_button("discard-addons", "Discard")
                .on_click(cx.listener(move |tab, _, window, cx| tab.discard(id, window, cx)));
            foot = foot.button(discard);
        }
        let apply = move |window: &mut Window, cx: &mut App| {
            nav::open_dialog(Dialog::Preview(UpdateSource::Profile { item, profile: Some(id) }), window, cx)
        };
        Some(foot.main("Apply changes…", !ready, apply, cx))
    }

    /// What the last change could not put back, until it was read.
    fn lost(&self, cx: &mut Context<Self>) -> Option<Foot> {
        let id = self.item;
        let count = crate::app::store(cx).read(cx).not_put_back(id)?;
        let origin = self.data(cx)?.item.origin.clone();
        let close = neutral_button("not-put-back-read", "OK").on_click(cx.listener(move |_, _, _, cx| {
            crate::app::store(cx).update(cx, |store, _| store.forget_not_put_back(id));
            cx.notify();
        }));
        let help = not_restored_help(origin.as_deref());
        Some(Foot::new(not_restored_title(count)).line(help, cx).button(close))
    }

    /// The add-ons as a part of the folder's page: what stands in the folder and
    /// what stands below it.
    pub(crate) fn part(&mut self, room: &Room, window: &mut Window, cx: &mut Context<Self>) -> Part {
        let content = div()
            .id("addons")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .py(dp(room.pad))
            .child(self.content(room, window, cx));
        // Clear of the round corner, which does not cut it off.
        let ghost = div().absolute().inset_0().mr(dp(14.0)).overflow_hidden().child(ghost_in_folder(cx));
        let body = div().relative().size_full().child(ghost).child(content).into_any_element();
        Part { body, foot: self.foot(cx) }
    }

    /// Every add-on there is, with its switch.
    fn rows(
        &mut self,
        profile: Option<&ProfileInfo>,
        packages: &[PackageInfo],
        room: &Room,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let list = profile.map(|profile| self.list_of(profile)).unwrap_or_default();
        let used = list.iter().filter_map(|(id, _)| packages.iter().find(|package| package.id == *id));
        let unused = packages.iter().filter(|package| !list.iter().any(|(used, _)| *used == package.id));
        let line = tokens(cx).border;
        used.chain(unused)
            .enumerate()
            .map(|(at, package)| {
                let row = self.addon_row(package, profile.map(|profile| (profile, &list)), packages, room, window, cx);
                let between = (at > 0).then(|| div().ml(dp(room.text)).mr(dp(room.pad)).h(px(1.0)).bg(line));
                div().children(between).child(row).into_any_element()
            })
            .collect()
    }

    fn content(&mut self, room: &Room, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let at_text = |part: AnyElement| div().flex().pl(dp(room.text)).pr(dp(room.pad)).child(part);
        if let Some(waiting) =
            waiting("profiles-error", &self.detail, cx).or_else(|| waiting("addons-error", &self.packages, cx))
        {
            return at_text(waiting).into_any_element();
        }
        let (Some(data), Some(packages)) = (self.data(cx), self.packages.read(cx).ready().cloned()) else {
            return Empty.into_any_element();
        };
        let selection = self.selection(&data.profiles);
        let profile = data.profiles.iter().find(|profile| selection == Selection::Profile(profile.id));
        // Without a profile there is nothing to choose between.
        let choices = (!data.profiles.is_empty()).then(|| {
            div().pl(dp(room.text)).pr(dp(room.pad)).pb(dp(12.0)).child(self.choices(&data, selection, window, cx))
        });
        let original = profile.is_none() && !data.profiles.is_empty();
        let body = if original {
            at_text(muted("Your folder without any add-ons", cx).into_any_element()).into_any_element()
        } else if packages.is_empty() {
            let still_empty = words::is_still_empty(&data);
            // A folder that is still empty has nothing that add-ons could change.
            let text = if still_empty {
                "Add-ons can be added once a version is in the folder."
            } else {
                "Add-ons change some files, such as better textures."
            };
            let button = (!still_empty).then(|| {
                let id = profile.map(|profile| profile.id);
                at_text(self.add_addon_button(id).into_any_element()).mt(dp(16.0))
            });
            div().child(at_text(div().text_body().child(text).into_any_element())).children(button).into_any_element()
        } else {
            let rows = self.rows(profile, &packages, room, window, cx);
            let add = self.add_addon_button(profile.map(|profile| profile.id));
            div().children(rows).child(at_text(add.into_any_element()).mt(dp(16.0))).into_any_element()
        };
        div().flex().flex_col().children(choices).child(body).into_any_element()
    }
}

fn muted(text: &'static str, cx: &App) -> Div {
    div().text_support().text_color(tokens(cx).fg_muted).child(text)
}
