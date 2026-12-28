//! After the add-on is stored: putting it into a profile, switched off.

use gpui_kit::*;
use udm_api::{Backend, CollectionId, JobOutcome, PackageId, ProfileId};

use super::{ImportAddonDialog, Stage};
use crate::store::run_in;

pub(super) enum After {
    NotAsked,
    Loading,
    /// The folder's profiles; choosing the one past the last makes a new one.
    Choosing {
        profiles: Vec<(ProfileId, SharedString)>,
        chosen: usize,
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
            move |dialog, profiles, _, cx| {
                match profiles {
                    Ok(profiles) => {
                        let wanted = into.or_else(|| profiles.iter().find(|p| p.is_active).map(|p| p.id));
                        let chosen = profiles.iter().position(|p| Some(p.id) == wanted).unwrap_or(0);
                        let profiles = profiles.into_iter().map(|p| (p.id, p.name.into())).collect();
                        dialog.after = After::Choosing { profiles, chosen };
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

    pub(super) fn add_to_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let After::Choosing { profiles, chosen } = &self.after else { return };
        let (profile, chosen) = (profiles.get(*chosen).map(|(id, _)| *id), *chosen);
        let (Some(item), Some(package)) = (self.item, self.stored(cx)) else { return };
        let name = self.name.read(cx).value().trim().to_string();
        let profiles = profiles.clone();
        self.after = After::Saving;
        self.failure = None;
        self._task = Some(run_in(
            window,
            cx,
            move |backend| put(backend, item, package, profile, &name),
            move |dialog, result, _, cx| {
                match result {
                    Ok(name) => dialog.after = After::Added(name.into()),
                    Err(failure) => {
                        dialog.after = After::Choosing { profiles, chosen };
                        dialog.failure = Some(failure);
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
