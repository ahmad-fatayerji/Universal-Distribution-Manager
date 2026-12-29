//! What can happen to an item, one thing at a time.

use std::collections::BTreeMap;
use std::fs;

use udm_api::{
    Availability, Backend, CopyState, CreatePatch, ImportPackage, JobOutcome, JobState, PackageSource, PatchBase,
    PatchTarget, Preset, RetentionPolicy, UpdatePreview, UpdateSource,
};
use udm_core::testkit::{Tree, random_bytes};
use udm_core::{ErrorKind, JobId, PackageId, ProfileId};
use udm_engine::testing::wait_for;

use crate::expected::{Files, Goal, Profile, build_of, difference};
use crate::world::{Trouble, World};

/// Few names, so that versions, add-ons and the user meet at the same files.
const PATHS: [&str; 12] = [
    "app.exe",
    "one.pak",
    "two.pak",
    "readme.txt",
    "debug.log",
    "data/a.bin",
    "data/b.bin",
    "data/deep/c.bin",
    "data/deep/d.log",
    "mods/extra.bin",
    "saves/first.sav",
    "saves/old/second.sav",
];
const RULES: [&[&str]; 4] = [&[], &["**/*.log"], &["saves"], &["**/*.log", "data/deep"]];

impl World {
    /// A file of a few blocks. Many share blocks with others.
    fn content(&mut self) -> Vec<u8> {
        let seed = self.dice.below(6);
        let mut bytes = random_bytes(seed as u64, 200 + seed * 5_000);
        match self.dice.below(8) {
            0 => bytes.clear(),
            1..=4 => {
                let at = self.dice.below(bytes.len() - 100);
                bytes[at..at + 100].copy_from_slice(&random_bytes(self.dice.next(), 100));
            }
            // Everything behind it moves.
            5 => _ = bytes.splice(0..0, random_bytes(self.dice.next(), 40)),
            _ => {}
        }
        bytes
    }

    fn path(&mut self) -> String {
        PATHS[self.dice.below(PATHS.len())].to_owned()
    }

    /// Something new, or `from` with a few differences.
    pub fn some_version(&mut self, from: Option<&Files>) -> Files {
        let mut files = from.cloned().unwrap_or_default();
        for _ in 0..self.dice.below(4) + if from.is_some() { 1 } else { 4 } {
            let path = self.path();
            if from.is_some() && self.dice.once_in(3) {
                files.remove(&path);
            } else {
                let content = self.content();
                files.insert(path, content);
            }
        }
        if files.is_empty() {
            files.insert("app.exe".into(), random_bytes(0, 5_000));
        }
        files
    }

    /// The same with, at times, a file where another version has a folder.
    fn next_version(&mut self, from: Option<&Files>) -> Files {
        let mut files = self.some_version(from);
        if self.dice.once_in(3) {
            files.retain(|path, _| !path.starts_with("kit"));
            let path = if self.dice.once_in(2) { "kit" } else { "kit/part.bin" };
            files.insert(path.into(), self.content());
        }
        files
    }

    pub fn step(&mut self) {
        let at = self.dice.below(self.items.len());
        let what = self.dice.below(37);
        if what > 8 {
            // It may be replaced or given up now.
            self.items.iter_mut().for_each(|item| item.copied = None);
        }
        match what {
            0..=4 => self.edit(at),
            5..=7 => self.scan(at),
            8 => self.check_files(at),
            9..=14 => self.install_patch(at),
            15..=20 => self.install_known(at),
            21 | 22 => self.restore(at),
            23 | 24 => self.import(at),
            25 | 26 => self.change_profiles(at),
            27..=29 => self.switch(at),
            30 => self.set_retention(at),
            31 => self.pin(at),
            32 => self.clean_up(at),
            33..=35 => self.copy(at),
            _ => match self.dice.below(4) {
                0 => self.move_folder(at),
                1 => self.leave_out(at),
                2 => self.move_history(),
                _ => {
                    self.note("reopen");
                    self.reopen();
                }
            },
        }
    }

    /// The user wants a safety copy of an item, or no longer.
    fn copy(&mut self, at: usize) {
        let keep = !self.dice.once_in(4);
        let trouble = if self.dice.once_in(4) { self.trouble() } else { Trouble::None };
        self.note(format!("{at}: safety copy {keep}, {trouble:?}"));
        match trouble {
            Trouble::Crash(phase) => self.test.crash_in(phase),
            Trouble::Close(_) | Trouble::None => {}
        }
        self.test.engine.set_keep_copy(self.items[at].id, keep).unwrap();
        // The next steps run beside it, or it is finished first.
        if let Trouble::Close(after) = trouble {
            std::thread::sleep(after);
        } else if self.dice.once_in(2) {
            self.wait_idle();
        }
        if !matches!(trouble, Trouble::None) {
            self.reopen();
        }
    }

    /// The user or another program changes files.
    fn edit(&mut self, at: usize) {
        if let CopyState::Complete(version) = self.test.engine.item(self.items[at].id).unwrap().copy {
            assert_eq!(version.build, build_of(&self.items[at].expected.base), "a copy of the installed version");
            self.items[at].copied = Some(version.build);
        }
        for _ in 0..=self.dice.below(3) {
            let path = self.path();
            let native = self.items[at].folder.join(&path);
            let bytes = if self.dice.once_in(3) { None } else { Some(self.content()) };
            self.note(format!("{at}: {path} {}", if bytes.is_some() { "is written" } else { "is deleted" }));
            let expected = &mut self.items[at].expected;
            match bytes {
                Some(bytes) => {
                    fs::create_dir_all(native.parent().unwrap()).unwrap();
                    fs::write(&native, &bytes).unwrap();
                    expected.disk.insert(path.clone(), bytes);
                }
                None if expected.disk.remove(&path).is_some() => fs::remove_file(&native).unwrap(),
                None => {}
            }
            // Kept versions count on the blocks of the installed files.
            if expected.disk.get(&path) != expected.applied.get(&path) {
                self.items[at].promised.clear();
            }
        }
        if self.items[at].copied.is_some() {
            let undone = self.preview(UpdateSource::Restore { item: self.items[at].id }).unwrap();
            assert_eq!(undone.unavailable_bytes, 0, "the safety copy has all of it");
        }
    }

    fn scan(&mut self, at: usize) {
        let trouble = self.trouble();
        self.note(format!("{at}: scan, {trouble:?}"));
        let id = self.items[at].id;
        if self.run(trouble, |test| test.engine.scan(id).unwrap()).is_none() {
            // It may have been recorded or not. This time it is.
            self.run(Trouble::None, |test| test.engine.scan(id).unwrap());
        }
        self.items[at].expected.scan();
        let copied = self.items[at].copied.take();
        if let Some(copied) = copied.filter(|copied| *copied != build_of(&self.items[at].expected.base)) {
            assert!(self.offline(at).contains(&copied), "the safety copy has version {copied}");
        }
    }

    fn check_files(&mut self, at: usize) {
        self.note(format!("{at}: check"));
        let item = &self.items[at];
        let JobOutcome::Checked(report) = self.test.done(self.test.engine.check_files(item.id).unwrap()) else {
            panic!("not a check")
        };
        let (found, applied) = (item.expected.found(), &item.expected.applied);
        let names = |paths: &[udm_core::RelPath]| paths.iter().map(ToString::to_string).collect::<Vec<_>>();
        let expected =
            |wanted: &dyn Fn(&String) -> bool, of: &Files| of.keys().filter(|p| wanted(p)).cloned().collect();
        let modified: Vec<String> = expected(&|path| found.get(path).is_some_and(|now| *now != applied[path]), applied);
        let missing: Vec<String> = expected(&|path| !found.contains_key(path), applied);
        let extra: Vec<String> = expected(&|path| !applied.contains_key(path), &found);
        assert_eq!((names(&report.modified), names(&report.missing), names(&report.extra)), (modified, missing, extra));
    }

    /// The preview shows what the model foresees.
    fn compare(&self, at: usize, preview: &UpdatePreview, goal: &Goal) {
        let expected = &self.items[at].expected;
        let conflicts: Vec<String> = preview.conflicts.iter().map(|conflict| conflict.path.to_string()).collect();
        assert_eq!(conflicts, expected.conflicts(goal).into_iter().collect::<Vec<_>>(), "conflicts");
        assert_eq!(preview.dropped_packages.len(), goal.switched_off.len(), "add-ons that no longer fit");
        assert_eq!(
            (preview.from.as_ref().unwrap().build, preview.to.build),
            (build_of(&expected.base), build_of(&goal.base))
        );
        assert_eq!(preview.download_bytes, preview.unavailable_bytes, "nobody else is there");
    }

    /// Only the installed version is not worth installing. The folder may hold
    /// another one already, but that has to be recorded.
    fn is_installed(&self, at: usize, preview: &UpdatePreview, goal: &Goal) -> bool {
        assert_eq!(preview.is_same_version(), self.items[at].expected.base == goal.base);
        preview.is_same_version()
    }

    fn install_patch(&mut self, at: usize) {
        let number = self.name();
        let from = if self.dice.once_in(4) { None } else { Some(self.items[at].expected.base.clone()) };
        let new = self.next_version(from.as_ref());
        let mut old = self.items[at].expected.found();
        // The user's own files are no source of an update.
        old.retain(|path, _| self.items[at].expected.applied.contains_key(path) || new.contains_key(path));
        if old == new {
            return;
        }
        self.note(format!("{at}: patch to {}", build_of(&new)));
        // Everything that the folder lacks is in the patch.
        let old_folder = self.test.folder(&format!("old {number}"), &Tree(old));
        let new_folder = self.test.folder(&format!("new {number}"), &Tree(new.clone()));
        let file = self.test.path(&format!("{number}.udmpatch"));
        let request = CreatePatch {
            new: PatchTarget::Folder(new_folder.clone()),
            base: PatchBase::OldFolder(old_folder.clone()),
            output: file.clone(),
            preset: Preset::Fast,
            label: None,
            notes: String::new(),
        };
        self.test.done(self.test.engine.create_patch(request).unwrap());
        fs::remove_dir_all(old_folder).unwrap();
        fs::remove_dir_all(new_folder).unwrap();
        let shown = self.preview(UpdateSource::Patch { file: file.clone(), folder: self.items[at].folder.clone() });
        let expected = &self.items[at].expected;
        let goal = expected.goal(&new, expected.active);
        if new.keys().all(|path| expected.is_tracked(path)) {
            let preview = shown.unwrap();
            if !self.is_installed(at, &preview, &goal) {
                self.compare(at, &preview, &goal);
                assert_eq!(preview.unavailable_bytes, 0, "the patch has everything");
                self.install(at, &preview, &goal);
            }
        } else {
            assert_eq!(shown.unwrap_err(), ErrorKind::NotPossible, "it has files that are left out here");
        }
        fs::remove_file(file).unwrap();
    }

    fn install_known(&mut self, at: usize) {
        self.look(at);
        let builds: Vec<_> = self.versions(at).into_iter().map(|v| (v.build, v.availability)).collect();
        let offline: Vec<_> = builds.iter().filter(|(_, how)| *how == Availability::Offline).copied().collect();
        // Mostly one that can be installed.
        let from = if self.dice.once_in(4) { &builds } else { &offline };
        let Some(&(build, availability)) = self.dice.pick(from) else { return };
        self.note(format!("{at}: back to {build}, {availability:?}"));
        let item = &self.items[at];
        let files = item.known[&build].clone();
        let goal = item.expected.goal(&files, item.expected.active);
        let preview = self.preview(UpdateSource::Version { item: item.id, build }).unwrap();
        if self.is_installed(at, &preview, &goal) {
            return;
        }
        self.compare(at, &preview, &goal);
        if preview.unavailable_bytes == 0 {
            self.install(at, &preview, &goal);
        } else {
            assert_ne!(availability, Availability::Offline, "it was said to be here");
        }
    }

    fn restore(&mut self, at: usize) {
        self.note(format!("{at}: undo changes"));
        let item = &self.items[at];
        let expected = &item.expected;
        let goal = Goal {
            base: expected.base.clone(),
            applied: expected.applied.clone(),
            active: expected.active,
            switched_off: Vec::new(),
        };
        let preview = self.preview(UpdateSource::Restore { item: item.id }).unwrap();
        self.compare(at, &preview, &goal);
        assert!(preview.unavailable_bytes == 0 || !item.expected.is_intact());
        if preview.unavailable_bytes == 0 {
            self.install(at, &preview, &goal);
        }
    }

    fn import(&mut self, at: usize) {
        let number = self.name();
        let (item, expected) = (self.items[at].id, self.items[at].expected.clone());
        let mut folder = None;
        let (wanted, from) = match self.dice.below(3) {
            0 => {
                let files = self.some_version(Some(&Files::new()));
                let there = self.test.folder(&format!("overlay {number}"), &Tree(files.clone()));
                folder = Some(there.clone());
                let tracked = files.into_iter().filter(|(path, _)| expected.is_tracked(path));
                (tracked.map(|(path, bytes)| (path, Some(bytes))).collect(), PackageSource::Folder(there))
            }
            1 => {
                let files = self.some_version(Some(&expected.base));
                let there = self.test.folder(&format!("copy {number}"), &Tree(files.clone()));
                folder = Some(there.clone());
                let mut all: BTreeMap<_, _> = expected.base.keys().map(|path| (path.clone(), None)).collect();
                let tracked = files.into_iter().filter(|(path, _)| expected.is_tracked(path));
                all.extend(tracked.map(|(path, bytes)| (path, Some(bytes))));
                (all, PackageSource::ModifiedCopy(there))
            }
            _ => {
                let mut changed = expected.base_behind(&expected.found());
                changed.retain(|path, _| !expected.own.contains(path));
                let mut all: BTreeMap<_, _> = expected.base.keys().map(|path| (path.clone(), None)).collect();
                all.extend(changed.into_iter().map(|(path, bytes)| (path, Some(bytes))));
                (all, PackageSource::CurrentChanges)
            }
        };
        let add_on = difference(&expected.base, &wanted);
        self.note(format!("{at}: import {number} with {:?}", add_on.keys().collect::<Vec<_>>()));
        let request = ImportPackage { item, name: format!("Add-on {number}"), from, leave_out: Vec::new() };
        let state = self.test.finish(self.test.engine.import_package(request).unwrap());
        if let Some(folder) = folder {
            fs::remove_dir_all(folder).unwrap();
        }
        match state {
            JobState::Completed(JobOutcome::PackageImported(package)) => {
                assert!(!add_on.is_empty(), "there is nothing in it");
                self.items[at].expected.add_ons.insert(package, add_on);
            }
            JobState::Failed(failure) => {
                assert!(add_on.is_empty(), "{failure:?}");
                assert_eq!(failure.kind, ErrorKind::NotPossible);
            }
            other => panic!("{other:?}"),
        }
    }

    fn some_add_ons(&mut self, at: usize) -> Vec<PackageId> {
        let mut chosen: Vec<PackageId> = Vec::new();
        for id in self.items[at].expected.add_ons.keys().copied().collect::<Vec<_>>() {
            if self.dice.once_in(2) {
                chosen.insert(self.dice.below(chosen.len() + 1), id);
            }
        }
        chosen
    }

    fn change_profiles(&mut self, at: usize) {
        let id = self.items[at].id;
        let chosen = self.some_add_ons(at);
        let profiles: Vec<ProfileId> = self.items[at].expected.profiles.iter().map(|profile| profile.id).collect();
        let engine = self.test.engine.clone();
        match (self.dice.below(6), self.dice.pick(&profiles).copied()) {
            (0 | 1, _) | (_, None) => {
                let name = format!("Profile {}", self.name());
                self.note(format!("{at}: {name} with {} add-ons", chosen.len()));
                let profile = engine.create_profile(id, &name, &chosen).unwrap();
                let members = chosen.into_iter().map(|package| (package, true)).collect();
                self.items[at].expected.profiles.push(Profile { id: profile, name, members });
            }
            (2 | 3, Some(profile)) => {
                let members: Vec<_> = chosen.into_iter().map(|package| (package, !self.dice.once_in(3))).collect();
                self.note(format!("{at}: another choice of {} add-ons", members.len()));
                engine.set_profile_packages(profile, members.clone()).unwrap();
                let profiles = &mut self.items[at].expected.profiles;
                profiles.iter_mut().find(|known| known.id == profile).unwrap().members = members;
            }
            (4, Some(profile)) => {
                self.note(format!("{at}: delete a profile"));
                let deleted = engine.delete_profile(profile).map_err(|error| error.kind());
                let expected = &mut self.items[at].expected;
                if expected.active == Some(profile) {
                    assert_eq!(deleted, Err(ErrorKind::Busy));
                } else {
                    deleted.unwrap();
                    expected.profiles.retain(|known| known.id != profile);
                }
            }
            _ => {
                let Some(package) = self.dice.pick(&chosen).copied() else { return };
                self.note(format!("{at}: delete an add-on"));
                let deleted = engine.delete_package(package).map_err(|error| error.kind());
                let expected = &mut self.items[at].expected;
                if expected.active.is_some_and(|id| expected.profile(id).members.contains(&(package, true))) {
                    assert_eq!(deleted, Err(ErrorKind::Busy));
                } else {
                    deleted.unwrap();
                    expected.add_ons.remove(&package);
                    expected.profiles.iter_mut().for_each(|known| known.members.retain(|(id, _)| *id != package));
                }
            }
        }
    }

    fn switch(&mut self, at: usize) {
        let item = &self.items[at];
        let profiles: Vec<ProfileId> = item.expected.profiles.iter().map(|profile| profile.id).collect();
        let (id, was_intact) = (item.id, item.expected.is_intact());
        let profile = if self.dice.once_in(3) { None } else { self.dice.pick(&profiles).copied() };
        self.note(format!("{at}: switch to {profile:?}"));
        let preview = self.preview(UpdateSource::Profile { item: id, profile }).unwrap();
        let expected = &self.items[at].expected;
        let goal = expected.goal(&expected.base, profile);
        self.compare(at, &preview, &goal);
        if preview.unavailable_bytes == 0 {
            self.install(at, &preview, &goal);
        } else {
            assert!(!was_intact, "the original files are kept while add-ons hide them");
        }
    }

    fn set_retention(&mut self, at: usize) {
        let policy = match self.dice.below(7) {
            0 => RetentionPolicy::LatestOnly,
            1 => RetentionPolicy::KeepPrevious,
            2 => RetentionPolicy::KeepLast(self.dice.below(4) as u32),
            3 => RetentionPolicy::PinnedOnly,
            4 => RetentionPolicy::Budget { max_bytes: self.dice.next() % 100_000 },
            5 => RetentionPolicy::ListOnly,
            _ => RetentionPolicy::KeepAll,
        };
        self.note(format!("{at}: {policy:?}"));
        self.test.engine.set_retention(self.items[at].id, policy).unwrap();
    }

    fn pin(&mut self, at: usize) {
        self.look(at);
        let offline = self.offline(at);
        let Some(build) = self.dice.pick(&offline).copied() else { return };
        let pinned = !self.dice.once_in(4);
        self.note(format!("{at}: pin {build}: {pinned}"));
        let item = &mut self.items[at];
        item.promised.retain(|promised| *promised != build);
        match self.test.engine.set_version_pinned(item.id, build, pinned) {
            Ok(()) if pinned && item.expected.is_intact() => item.promised.push(build),
            Ok(()) => {}
            // Its blocks happen to be here, but nobody keeps them.
            Err(error) => assert_eq!((error.kind(), pinned), (ErrorKind::NotPossible, true)),
        }
    }

    fn clean_up(&mut self, at: usize) {
        let scope = if self.dice.once_in(2) { None } else { Some(self.items[at].id) };
        let trouble = self.trouble();
        self.note(format!("clean up {scope:?}, {trouble:?}"));
        self.test.engine.preview_cleanup(scope).unwrap();
        let start = |test: &udm_engine::testing::TestEngine| -> JobId { test.engine.clean_up(scope).unwrap() };
        if let Some(outcome) = self.run(trouble, start) {
            assert!(matches!(outcome, JobOutcome::CleanedUp { .. }));
            let left = self.test.engine.preview_cleanup(scope).unwrap();
            assert_eq!((left.freed_bytes, left.removed_versions.len()), (0, 0), "nothing is left to clean up");
        }
        for at in 0..self.items.len() {
            self.look(at);
            self.check_promises(at);
        }
    }

    /// Everything that is kept goes to another folder, while the app is used or
    /// closed.
    fn move_history(&mut self) {
        let mut settings = self.test.engine.settings().unwrap();
        let number = self.name();
        settings.history_folder =
            if self.dice.once_in(3) { None } else { Some(self.test.path(&format!("kept {number}"))) };
        let started = self.test.engine.save_settings(settings.clone());
        let after = self.dice.below(3);
        self.note(format!("kept versions move to {:?}, {after}", settings.history_folder));
        match (started, after) {
            (Err(error), _) => assert_eq!(error.kind(), ErrorKind::Busy, "one move at a time"),
            (Ok(()), 0) => {
                self.wait_idle();
                assert_eq!(self.test.engine.settings().unwrap(), settings);
            }
            (Ok(()), 1) => {
                std::thread::sleep(std::time::Duration::from_micros(self.dice.next() % 20_000));
                self.reopen();
            }
            // The next steps run beside it.
            (Ok(()), _) => {}
        }
    }

    fn move_folder(&mut self, at: usize) {
        let number = self.name();
        let to = self.test.path(&format!("moved {number}"));
        self.note(format!("{at}: move to {}", to.display()));
        let id = self.items[at].id;
        let from = std::mem::replace(&mut self.items[at].folder, to.clone());
        // A virus scanner may still be looking at files that were just written.
        wait_for("the folder to be free", || fs::rename(&from, &to).ok());
        assert_eq!(self.test.item(id).status, udm_api::ItemStatus::Missing);
        match self.test.finish(self.test.engine.relocate_item(id, &to).unwrap()) {
            JobState::Completed(_) => assert!(self.items[at].expected.is_intact(), "it holds something else"),
            JobState::Failed(failure) => {
                assert_eq!(failure.kind, ErrorKind::NotPossible, "{failure:?}");
                assert!(!self.items[at].expected.is_intact());
                fs::rename(&to, &from).unwrap();
                self.items[at].folder = from;
            }
            other => panic!("{other:?}"),
        }
    }

    fn leave_out(&mut self, at: usize) {
        let rules: Vec<String> = RULES[self.dice.below(RULES.len())].iter().map(|rule| (*rule).to_owned()).collect();
        let trouble = self.trouble();
        self.note(format!("{at}: leave out {rules:?}, {trouble:?}"));
        let id = self.items[at].id;
        let set = |test: &udm_engine::testing::TestEngine| test.engine.set_exclusions(id, rules.clone()).unwrap();
        if self.run(trouble, set).is_none() {
            self.run(Trouble::None, set);
        }
        self.items[at].expected.leave_out(rules);
    }
}
