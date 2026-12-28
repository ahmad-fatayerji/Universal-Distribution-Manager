//! What a folder should hold and what the engine should say about it, written
//! down a second time in the simplest possible way: whole contents in memory,
//! no blocks, no plans, no store.

use std::collections::{BTreeMap, BTreeSet};

use udm_core::testkit::{TEST_CHUNKING, Tree};
use udm_core::{BuildId, PackageId, ProfileId, RelPath, TrackedScope};

/// Path to content, files only.
pub type Files = BTreeMap<String, Vec<u8>>;

pub fn build_of(files: &Files) -> BuildId {
    Tree(files.clone()).manifest(TEST_CHUNKING).build_id()
}

/// One file of an add-on. `None` stands for a file that is not there.
#[derive(Debug, Clone)]
pub struct Change {
    pub original: Option<Vec<u8>>,
    pub new: Option<Vec<u8>>,
}

pub type AddOn = BTreeMap<String, Change>;

/// What makes `from` hold what `to` holds, and nothing about other files.
pub fn difference(from: &Files, to: &BTreeMap<String, Option<Vec<u8>>>) -> AddOn {
    let changes = to.iter().filter(|(path, new)| from.get(*path) != new.as_ref());
    changes.map(|(path, new)| (path.clone(), Change { original: from.get(path).cloned(), new: new.clone() })).collect()
}

fn fits(base: &Files, add_on: &AddOn) -> bool {
    add_on.iter().all(|(path, change)| match (&change.original, &change.new, base.get(path)) {
        (_, new, now) if new.as_ref() == now => true,
        (original, _, now) => original.as_ref() == now,
    })
}

#[derive(Debug, Clone)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    pub members: Vec<(PackageId, bool)>,
}

/// Everything there is to know about one item and its folder.
#[derive(Debug, Clone, Default)]
pub struct Expected {
    /// The whole folder, with files that nobody tracks.
    pub disk: Files,
    /// The version, without add-ons.
    pub base: Files,
    /// The version with the add-ons that are on.
    pub applied: Files,
    /// The user's own files that lay beside the version when it was installed.
    pub own: BTreeSet<String>,
    pub active: Option<ProfileId>,
    pub profiles: Vec<Profile>,
    pub add_ons: BTreeMap<PackageId, AddOn>,
    pub exclude: Vec<String>,
}

/// What an update brings the folder to.
#[derive(Debug, Clone)]
pub struct Goal {
    pub base: Files,
    pub applied: Files,
    pub active: Option<ProfileId>,
    pub switched_off: Vec<PackageId>,
}

impl Expected {
    fn left_out(&self, path: &str) -> bool {
        let scope = TrackedScope { only: None, exclude: self.exclude.clone() }.compile().unwrap();
        scope.is_excluded(&RelPath::parse(path).unwrap())
    }

    /// Files that a version put there are tracked whatever the rules say.
    pub fn is_tracked(&self, path: &str) -> bool {
        !self.left_out(path) || self.applied.contains_key(path) || self.base.contains_key(path)
    }

    /// The tracked part of the folder.
    pub fn found(&self) -> Files {
        self.disk.iter().filter(|(path, _)| self.is_tracked(path)).map(|(p, b)| (p.clone(), b.clone())).collect()
    }

    /// Whether the folder holds what was installed, beside files of the user's
    /// own.
    pub fn is_intact(&self) -> bool {
        self.holds(&self.found())
    }

    fn holds(&self, found: &Files) -> bool {
        self.applied.iter().all(|(path, bytes)| found.get(path) == Some(bytes))
            && found.keys().all(|path| self.applied.contains_key(path) || self.own.contains(path))
    }

    /// The version that a changed folder has: where an add-on's file still is
    /// what it was, the file behind it counts.
    pub fn base_behind(&self, found: &Files) -> Files {
        let mut base = Files::new();
        let paths: BTreeSet<&String> = found.keys().chain(self.base.keys()).collect();
        for path in paths {
            let (now, applied, original) = (found.get(path), self.applied.get(path), self.base.get(path));
            let from_add_on = now == applied && applied != original;
            let content = if from_add_on { original } else { now };
            if let Some(content) = content {
                base.insert(path.clone(), content.clone());
            }
        }
        base
    }

    /// Records what the folder holds as its version.
    pub fn scan(&mut self) {
        let found = self.found();
        self.record(found);
    }

    fn record(&mut self, found: Files) {
        if self.holds(&found) {
            return;
        }
        self.base = if self.active.is_some() { self.base_behind(&found) } else { found.clone() };
        self.applied = found;
        self.own.clear();
    }

    /// The same after other files are to be left out. Now they really are.
    pub fn leave_out(&mut self, exclude: Vec<String>) {
        self.exclude = exclude;
        let found: Files =
            self.disk.iter().filter(|(path, _)| !self.left_out(path)).map(|(p, b)| (p.clone(), b.clone())).collect();
        let left_out: Vec<String> = self.base.keys().filter(|path| self.left_out(path)).cloned().collect();
        if !self.holds(&found) {
            left_out.iter().for_each(|path| _ = self.base.remove(path));
        }
        self.record(found);
    }

    pub fn profile(&self, id: ProfileId) -> &Profile {
        self.profiles.iter().find(|profile| profile.id == id).unwrap()
    }

    /// `base` with the add-ons of a profile that fit it; later ones win.
    pub fn goal(&self, base: &Files, active: Option<ProfileId>) -> Goal {
        let mut goal = Goal { base: base.clone(), applied: base.clone(), active, switched_off: Vec::new() };
        let Some(profile) = active else { return goal };
        for (id, _) in self.profile(profile).members.iter().filter(|(_, enabled)| *enabled) {
            let add_on = &self.add_ons[id];
            if !fits(base, add_on) {
                goal.switched_off.push(*id);
                continue;
            }
            for (path, change) in add_on {
                match &change.new {
                    Some(new) => _ = goal.applied.insert(path.clone(), new.clone()),
                    None => _ = goal.applied.remove(path),
                }
            }
        }
        goal
    }

    /// Files of the user's that would be replaced or removed on the way.
    pub fn conflicts(&self, goal: &Goal) -> BTreeSet<String> {
        let changed = self.disk.iter().filter(|(path, now)| {
            let (wanted, before) = (goal.applied.get(*path), self.applied.get(*path));
            let is_affected = wanted.is_some() || (before.is_some() && self.is_tracked(path));
            is_affected && wanted != Some(now) && before != Some(now)
        });
        changed.map(|(path, _)| path.clone()).collect()
    }

    /// Everything after an update to `goal`, without copies of what was in
    /// conflict.
    pub fn install(&mut self, goal: &Goal) {
        let of_versions = |path: &String| self.applied.contains_key(path) || goal.applied.contains_key(path);
        let own: BTreeSet<String> = self.found().into_keys().filter(|path| !of_versions(path)).collect();
        let before = std::mem::take(&mut self.applied);
        self.disk.retain(|path, _| !before.contains_key(path));
        self.disk.extend(goal.applied.clone());
        self.own = own;
        (self.base, self.applied, self.active) = (goal.base.clone(), goal.applied.clone(), goal.active);
        if let Some(active) = goal.active
            && let Some(profile) = self.profiles.iter_mut().find(|profile| profile.id == active)
        {
            for (_, enabled) in profile.members.iter_mut().filter(|(id, _)| goal.switched_off.contains(id)) {
                *enabled = false;
            }
        }
    }
}
