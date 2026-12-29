//! Add-ons and profiles of the sample world.

use udm_api::*;

use super::seed::{self, Item};
use super::state::{State, name_of, not_found};

/// These two change some of the same files.
const OVERLAPPING: [&str; 2] = ["HD Texture Pack", "Better Lighting"];
/// Made for the version that is installed at the start, and only for that one.
const FITS_ONE_VERSION: &str = "Better Lighting";

/// The add-ons that are switched on, in their order.
fn enabled(profile: &ProfileInfo) -> Vec<PackageId> {
    profile.packages.iter().filter(|entry| entry.enabled).map(|entry| entry.package).collect()
}

impl Item {
    /// Puts the add-ons of the active profile into the folder.
    pub fn apply_addons(&mut self) {
        self.applied = self.profiles.iter().find(|p| p.is_active).map(enabled).unwrap_or_default();
        self.profiles.iter_mut().filter(|p| p.is_active).for_each(|p| p.needs_apply = false);
    }

    /// Whether `profile` is the one in use and was changed since it was applied.
    pub fn is_waiting(&self, profile: ProfileId) -> bool {
        self.profiles.iter().any(|known| known.id == profile && known.is_active && known.needs_apply)
    }

    /// The active profile's enabled add-ons that would not fit `target`.
    pub fn dropped_by(&self, target: BuildId) -> Vec<String> {
        let active = self.profiles.iter().find(|p| p.is_active);
        let enabled = active.into_iter().flat_map(|p| &p.packages).filter(|entry| entry.enabled);
        enabled
            .filter_map(|entry| self.packages.iter().find(|p| p.id == entry.package))
            .filter(|package| package.name == FITS_ONE_VERSION && target != seed::build(0, 0))
            .map(|package| package.name.clone())
            .collect()
    }

    /// After a change of version: what does not fit is switched off in every
    /// profile and stays stored.
    pub fn refit_addons(&mut self, installed: BuildId) {
        for package in self.packages.iter_mut().filter(|p| p.name == FITS_ONE_VERSION) {
            if installed == seed::build(0, 0) {
                package.fit = PackageFit::Fits;
                continue;
            }
            let examples = vec![seed::path("shaders/lighting.fx")];
            package.fit = PackageFit::DoesNotFit { examples, count: 1 };
            for profile in &mut self.profiles {
                for entry in profile.packages.iter_mut().filter(|e| e.package == package.id && e.enabled) {
                    entry.enabled = false;
                    entry.switched_off_by_update = true;
                }
            }
        }
        self.refresh_addons();
    }

    /// Works out again what follows from the profiles' lists.
    pub fn refresh_addons(&mut self) {
        for package in &mut self.packages {
            let uses = |profile: &&ProfileInfo| profile.packages.iter().any(|entry| entry.package == package.id);
            package.used_by = self.profiles.iter().filter(uses).map(|profile| profile.id).collect();
        }
        for profile in &mut self.profiles {
            let shared: Vec<PackageId> = profile
                .packages
                .iter()
                .filter(|entry| entry.enabled)
                .filter(|entry| {
                    let named = |p: &PackageInfo| p.id == entry.package && OVERLAPPING.contains(&p.name.as_str());
                    self.packages.iter().any(named)
                })
                .map(|entry| entry.package)
                .collect();
            profile.overlaps = match shared[..] {
                [first, used] => {
                    vec![PackageOverlap { first, used, files: 4, examples: vec![seed::path("textures/sky.dds")] }]
                }
                _ => Vec::new(),
            };
        }
        self.info.active_profile = self.profiles.iter().find(|p| p.is_active).map(|p| p.name.clone());
    }
}

impl State {
    pub(super) fn create_profile(&mut self, id: CollectionId, name: &str, packages: &[PackageId]) -> Result<ProfileId> {
        let name = name_of(name)?;
        let item = self.item_mut(id)?;
        let entry = |package: &PackageId| ProfilePackage {
            package: *package,
            enabled: item.packages.iter().any(|p| p.id == *package && p.fit == PackageFit::Fits),
            switched_off_by_update: false,
        };
        let profile = ProfileInfo {
            id: ProfileId::new(),
            name,
            is_active: false,
            packages: packages.iter().map(entry).collect(),
            needs_apply: false,
            overlaps: Vec::new(),
        };
        let created = profile.id;
        item.profiles.push(profile);
        item.refresh_addons();
        Ok(created)
    }

    /// Returns the item, for the event.
    pub(super) fn set_profile_packages(
        &mut self,
        id: ProfileId,
        packages: Vec<(PackageId, bool)>,
    ) -> Result<CollectionId> {
        let (item, at) = self.profile_mut(id)?;
        for (package, enabled) in &packages {
            let package = item.packages.iter().find(|p| p.id == *package).ok_or_else(not_found)?;
            match package.fit {
                _ if !enabled => {}
                PackageFit::Fits => {}
                PackageFit::DoesNotFit { .. } => {
                    return Err(Error::new(ErrorKind::IncompatibleBase, "the files it changes are different now"));
                }
                PackageFit::Protected { .. } => {
                    return Err(Error::new(ErrorKind::ProtectedComponent, "it replaces bin/anticheat.sys"));
                }
            }
        }
        let profile = &mut item.profiles[at];
        let before = std::mem::take(&mut profile.packages);
        profile.packages = packages
            .into_iter()
            .map(|(package, enabled)| ProfilePackage {
                package,
                enabled,
                switched_off_by_update: !enabled
                    && before.iter().any(|old| old.package == package && old.switched_off_by_update),
            })
            .collect();
        profile.needs_apply = profile.is_active && enabled(profile) != item.applied;
        item.refresh_addons();
        Ok(item.info.id)
    }

    pub(super) fn duplicate_profile(&mut self, id: ProfileId, name: &str) -> Result<(CollectionId, ProfileId)> {
        let name = name_of(name)?;
        let (item, at) = self.profile_mut(id)?;
        let copy = ProfileInfo {
            id: ProfileId::new(),
            name,
            is_active: false,
            needs_apply: false,
            ..item.profiles[at].clone()
        };
        let created = copy.id;
        item.profiles.push(copy);
        item.refresh_addons();
        Ok((item.info.id, created))
    }

    pub(super) fn rename_profile(&mut self, id: ProfileId, name: &str) -> Result<CollectionId> {
        let name = name_of(name)?;
        let (item, at) = self.profile_mut(id)?;
        item.profiles[at].name = name;
        item.refresh_addons();
        Ok(item.info.id)
    }

    pub(super) fn delete_profile(&mut self, id: ProfileId) -> Result<CollectionId> {
        let (item, at) = self.profile_mut(id)?;
        if item.profiles[at].is_active {
            return Err(Error::new(ErrorKind::Busy, "the active profile cannot be deleted"));
        }
        item.profiles.remove(at);
        item.refresh_addons();
        Ok(item.info.id)
    }

    pub(super) fn delete_package(&mut self, id: PackageId) -> Result<CollectionId> {
        let item = self.items.iter_mut().find(|i| i.packages.iter().any(|p| p.id == id)).ok_or_else(not_found)?;
        let uses = |p: &ProfileInfo| p.is_active && p.packages.iter().any(|e| e.package == id && e.enabled);
        if item.profiles.iter().any(uses) {
            return Err(Error::new(ErrorKind::Busy, "the active profile uses this add-on"));
        }
        item.packages.retain(|p| p.id != id);
        for profile in &mut item.profiles {
            profile.packages.retain(|entry| entry.package != id);
        }
        item.refresh_addons();
        Ok(item.info.id)
    }
}
