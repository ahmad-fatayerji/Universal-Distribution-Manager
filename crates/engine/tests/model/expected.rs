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
    /// The version with the add-ons that are on, as the folder is recorded.
    pub applied: Files,
    /// What the add-ons gave: `applied`, except for files of theirs that their
    /// program had changed when the folder was recorded.
    pub gave: Files,
    /// The user's own files that lay beside the version when it was installed.
    pub own: BTreeSet<String>,
    pub active: Option<ProfileId>,
    pub profiles: Vec<Profile>,
    pub add_ons: BTreeMap<PackageId, AddOn>,
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Another version, with the add-ons.
    Version,
    /// Other add-ons on the same version.
    Switch,
    /// Back to what is recorded.
    Restore,
}

/// What an update brings the folder to.
#[derive(Debug, Clone)]
pub struct Goal {
    pub kind: Kind,
    pub base: Files,
    /// The base with the add-ons; for undoing changes, what is recorded.
    pub composed: Files,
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

    /// The folder with each file that still is what an add-on gave taken back
    /// to the version behind it.
    pub fn without_add_ons(&self, found: &Files) -> Files {
        let paths: BTreeSet<&String> = found.keys().chain(self.base.keys()).collect();
        let content = |path: &String| {
            let (now, gave, original) = (found.get(path), self.gave.get(path), self.base.get(path));
            if now == gave && gave != original { original } else { now }
        };
        paths.into_iter().filter_map(|path| Some((path.clone(), content(path)?.clone()))).collect()
    }

    /// The version that a changed folder has: what an add-on brought or
    /// replaced never counts.
    fn base_behind(&self, found: &Files) -> Files {
        let paths: BTreeSet<&String> = found.keys().chain(self.base.keys()).collect();
        let content = |path: &String| {
            let (now, original) = (found.get(path), self.base.get(path));
            match self.gave.get(path) {
                Some(gave) if Some(gave) != original => original,
                Some(_) => now,
                None => now.or(original),
            }
        };
        paths.into_iter().filter_map(|path| Some((path.clone(), content(path)?.clone()))).collect()
    }

    /// What the add-ons still stand for in a folder recorded like this.
    fn still_given(&self, found: &Files) -> Files {
        let content = |(path, now): (&String, &Vec<u8>)| {
            let original = self.base.get(path);
            let kept = self.gave.get(path).filter(|gave| Some(*gave) != original && Some(now) != original);
            (path.clone(), kept.unwrap_or(now).clone())
        };
        found.iter().map(content).collect()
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
        (self.base, self.gave) = match self.active {
            Some(_) => (self.base_behind(&found), self.still_given(&found)),
            None => (found.clone(), found.clone()),
        };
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
    pub fn goal(&self, kind: Kind, base: &Files, active: Option<ProfileId>) -> Goal {
        let composed = base.clone();
        let mut goal = Goal { kind, base: base.clone(), composed, active, switched_off: Vec::new() };
        let Some(profile) = active else { return goal };
        for (id, _) in self.profile(profile).members.iter().filter(|(_, enabled)| *enabled) {
            let add_on = &self.add_ons[id];
            if !fits(base, add_on) {
                goal.switched_off.push(*id);
                continue;
            }
            for (path, change) in add_on {
                match &change.new {
                    Some(new) => _ = goal.composed.insert(path.clone(), new.clone()),
                    None => _ = goal.composed.remove(path),
                }
            }
        }
        goal
    }

    /// Back to what is recorded.
    pub fn undo(&self) -> Goal {
        let (base, composed) = (self.base.clone(), self.applied.clone());
        Goal { kind: Kind::Restore, base, composed, active: self.active, switched_off: Vec::new() }
    }

    /// What the folder is compared with, to notice changes by others.
    fn before<'a>(&'a self, goal: &Goal) -> &'a Files {
        if goal.kind == Kind::Restore { &self.applied } else { &self.gave }
    }

    /// `composed` where the add-ons give something else than before, and
    /// `otherwise` everywhere else; a switch leaves those alone.
    fn switched(&self, composed: &Files, otherwise: &Files) -> Files {
        let paths: BTreeSet<&String> = composed.keys().chain(self.gave.keys()).chain(otherwise.keys()).collect();
        let content = |path: &String| {
            let stays = self.gave.get(path) == composed.get(path);
            if stays { otherwise.get(path) } else { composed.get(path) }
        };
        paths.into_iter().filter_map(|path| Some((path.clone(), content(path)?.clone()))).collect()
    }

    /// What the update makes of the files it is responsible for.
    fn target(&self, goal: &Goal) -> Files {
        match goal.kind {
            Kind::Switch => self.switched(&goal.composed, &self.found()),
            Kind::Version | Kind::Restore => goal.composed.clone(),
        }
    }

    /// Files of the user's that would be replaced or removed on the way.
    pub fn conflicts(&self, goal: &Goal) -> BTreeSet<String> {
        let target = self.target(goal);
        let changed = self.disk.iter().filter(|(path, now)| {
            let (wanted, before) = (target.get(*path), self.before(goal).get(*path));
            let is_affected = wanted.is_some() || (before.is_some() && self.is_tracked(path));
            is_affected && wanted != Some(now) && before != Some(now)
        });
        changed.map(|(path, _)| path.clone()).collect()
    }

    /// Everything after an update to `goal`, without copies of what was in
    /// conflict.
    pub fn install(&mut self, goal: &Goal) {
        let target = self.target(goal);
        let (applied, gave) = match goal.kind {
            Kind::Version => (goal.composed.clone(), goal.composed.clone()),
            Kind::Switch => (self.switched(&goal.composed, &self.applied), goal.composed.clone()),
            Kind::Restore => (self.applied.clone(), self.gave.clone()),
        };
        let before = self.before(goal).clone();
        let of_versions = |path: &String| before.contains_key(path) || applied.contains_key(path);
        let own: BTreeSet<String> = self.found().into_keys().filter(|path| !of_versions(path)).collect();
        self.disk.retain(|path, _| !before.contains_key(path));
        self.disk.extend(target);
        self.own = own;
        (self.base, self.applied, self.gave, self.active) = (goal.base.clone(), applied, gave, goal.active);
        if let Some(active) = goal.active
            && let Some(profile) = self.profiles.iter_mut().find(|profile| profile.id == active)
        {
            for (_, enabled) in profile.members.iter_mut().filter(|(id, _)| goal.switched_off.contains(id)) {
                *enabled = false;
            }
        }
    }
}
