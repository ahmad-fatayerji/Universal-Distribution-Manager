//! After the add-on is stored: putting it into a profile, switched off.

use gpui_kit::assets::IconName;
use gpui_kit::*;
use udm_api::{Backend, CollectionId, JobOutcome, PackageId, ProfileId};

use super::{ImportAddonDialog, Stage};
use crate::flows::choose::{Choice, ChoiceList, Chosen};
use crate::store::run_in;

pub(super) enum After {
    NotAsked,
    Loading,
    /// The folder's profiles in the order of the list; choosing the one past the
    /// last makes a new one.
    Choosing {
        list: Entity<ChoiceList>,
        profiles: Vec<ProfileId>,
    },
    Saving,
    /// The name of the profile that has it now.
    Added(SharedString),
}

/// A name for the new profile that no other one has.
fn free_name(wanted: &str, taken: &[String]) -> String {
    let free = |name: &str| !taken.iter().any(|other| other.eq_ignore_ascii_case(name));
    if free(wanted) {
        return wanted.to_string();
    }
    (2..).map(|n| format!("{wanted} {n}")).find(|name| free(name)).unwrap_or_else(|| wanted.to_string())
}

/// Puts the add-on into the profile, or into a new one, and names the profile.
/// Switched off: nothing is ever switched on here.
fn put(
    backend: &dyn Backend,
    item: CollectionId,
    package: PackageId,
    profile: Option<ProfileId>,
    name: &str,
) -> udm_api::Result<String> {
    let profiles = backend.profiles(item)?;
    let existing = profile.and_then(|id| profiles.iter().find(|profile| profile.id == id));
    let (id, name, mut entries) = match existing {
        Some(profile) => {
            let entries: Vec<_> = profile.packages.iter().map(|entry| (entry.package, entry.enabled)).collect();
            (profile.id, profile.name.clone(), entries)
        }
        None => {
            let taken: Vec<String> = profiles.iter().map(|profile| profile.name.clone()).collect();
            let name = free_name(name, &taken);
            (backend.create_profile(item, &name, &[])?, name, Vec::new())
        }
    };
    entries.push((package, false));
    backend.set_profile_packages(id, entries)?;
    Ok(name)
}

impl ImportAddonDialog {
    /// The add-on that the job stored.
    pub(super) fn stored(&self, cx: &App) -> Option<PackageId> {
        match &self.stage {
            Stage::Adding(_, run) => match run.read(cx).outcome() {
                Some(JobOutcome::PackageImported(package)) => Some(*package),
                _ => None,
            },
            _ => None,
        }
    }

    pub(super) fn ask_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.item else { return };
        let into = self.into;
        self.after = After::Loading;
        self.failure = None;
        self._task = Some(run_in(
            window,
            cx,
            move |backend| backend.profiles(item),
            move |dialog, profiles, window, cx| {
                match profiles {
                    Ok(profiles) => {
                        // The profile that was open when this started comes first.
                        let wanted = into.or_else(|| profiles.iter().find(|p| p.is_active).map(|p| p.id));
                        let mut profiles = profiles;
                        profiles.sort_by_key(|profile| Some(profile.id) != wanted);
                        let new = format!("A new profile called {}", dialog.name.read(cx).value().trim());
                        let new = Choice { glyph: Some(IconName::Plus), ..Choice::new(new) };
                        let choices = profiles.iter().map(|profile| Choice::new(profile.name.clone()));
                        let choices = choices.chain([new]).collect();
                        let list = cx.new(|cx| ChoiceList::new("Profiles", choices, window, cx));
                        dialog._chosen =
                            Some(cx.subscribe_in(&list, window, |dialog, _, chosen: &Chosen, window, cx| {
                                dialog.add_to_profile(chosen.0, window, cx)
                            }));
                        let profiles = profiles.into_iter().map(|profile| profile.id).collect();
                        dialog.after = After::Choosing { list, profiles };
                        dialog.rest(window, cx);
                    }
                    Err(failure) => {
                        dialog.after = After::NotAsked;
                        dialog.failure = Some(failure);
                    }
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// Past the last profile is a new one.
    pub(super) fn add_to_profile(&mut self, chosen: usize, window: &mut Window, cx: &mut Context<Self>) {
        let After::Choosing { list, profiles } = &self.after else { return };
        let (list, profiles) = (list.clone(), profiles.clone());
        let profile = profiles.get(chosen).copied();
        let (Some(item), Some(package)) = (self.item, self.stored(cx)) else { return };
        let name = self.name.read(cx).value().trim().to_string();
        self.after = After::Saving;
        self.failure = None;
        self.primary.focus(window, cx);
        self._task = Some(run_in(
            window,
            cx,
            move |backend| put(backend, item, package, profile, &name),
            move |dialog, result, window, cx| {
                match result {
                    Ok(name) => dialog.after = After::Added(name.into()),
                    Err(failure) => {
                        dialog.after = After::Choosing { list, profiles };
                        dialog.failure = Some(failure);
                        dialog.rest(window, cx);
                    }
                }
                cx.notify();
            },
        ));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::free_name;

    #[test]
    fn a_new_profile_does_not_take_a_name_that_is_used() {
        let taken = vec!["Night".to_string(), "night 2".to_string()];
        assert_eq!(free_name("Day", &taken), "Day");
        assert_eq!(free_name("Night", &taken), "Night 3");
    }
}
