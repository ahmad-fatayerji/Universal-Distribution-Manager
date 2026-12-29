//! The engine and what is expected of it, and how the two are compared.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use udm_api::{
    Availability, Backend, ConflictChoice, InstallRequest, ItemStatus, JobOutcome, JobState, RecoveryAction,
    RetentionPolicy, UpdatePreview, UpdateSource, VersionInfo,
};
use udm_core::testkit::Tree;
use udm_core::{BuildId, CollectionId, ErrorKind, JobId, Phase};
use udm_engine::testing::{TestEngine, wait_for};

use crate::dice::Dice;
use crate::expected::{Expected, Files, Goal, Kind, build_of};

pub struct Item {
    pub id: CollectionId,
    pub folder: PathBuf,
    pub expected: Expected,
    /// Every version that the item has had, by its build.
    pub known: BTreeMap<BuildId, Files>,
    /// Pinned and entirely here: these must not get lost.
    pub promised: Vec<BuildId>,
    /// What a finished safety copy held when the folder was changed.
    pub copied: Option<BuildId>,
}

pub struct World {
    pub test: TestEngine,
    pub items: Vec<Item>,
    pub dice: Dice,
    seed: u64,
    /// What was done, for whoever has to find out what went wrong.
    log: Vec<String>,
    /// Counts what needs a name of its own.
    pub names: u64,
}

impl Drop for World {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("seed {}\n  {}", self.seed, self.log.join("\n  "));
        }
    }
}

/// Files only: which empty folders are left is not part of a version.
pub fn files_in(folder: &std::path::Path) -> Files {
    Tree::read_from(folder).0.into_iter().filter(|(path, _)| !path.ends_with('/')).collect()
}

/// Says where two folders differ without printing their content.
#[track_caller]
pub fn assert_same(what: &str, found: &Files, expected: &Files) {
    let describe = |files: &Files, path: &String| files.get(path).map(|bytes| udm_core::ContentHash::of(bytes));
    let paths: std::collections::BTreeSet<&String> = found.keys().chain(expected.keys()).collect();
    let different: Vec<_> = paths
        .into_iter()
        .filter(|path| found.get(*path) != expected.get(*path))
        .map(|path| format!("{path}: is {:?}, should be {:?}", describe(found, path), describe(expected, path)))
        .collect();
    assert!(different.is_empty(), "{what}:\n{}", different.join("\n"));
}

/// How a job is disturbed.
#[derive(Debug, Clone, Copy)]
pub enum Trouble {
    None,
    /// It stops dead when it reports this phase.
    Crash(Phase),
    /// The app is closed this long after the job was started.
    Close(Duration),
}

impl World {
    pub fn new(seed: u64) -> Self {
        let test = TestEngine::new();
        let mut world = Self { test, items: Vec::new(), dice: Dice::new(seed), seed, log: Vec::new(), names: 0 };
        for name in ["One", "Two"] {
            let files = world.some_version(None);
            let folder = world.test.folder(name, &Tree(files.clone()));
            let id = world.test.add(&folder);
            let mut expected = Expected { disk: files.clone(), ..Expected::default() };
            expected.scan();
            world.items.push(Item {
                id,
                folder,
                known: BTreeMap::from([(build_of(&files), files)]),
                expected,
                promised: Vec::new(),
                copied: None,
            });
        }
        world.check();
        world
    }

    pub fn note(&mut self, text: impl Into<String>) {
        self.log.push(text.into());
    }

    pub fn name(&mut self) -> u64 {
        self.names += 1;
        self.names
    }

    pub fn trouble(&mut self) -> Trouble {
        const PHASES: [Phase; 8] = [
            Phase::Discovering,
            Phase::Scanning,
            Phase::Planning,
            Phase::Rebuilding,
            Phase::KeepingHistory,
            Phase::Installing,
            Phase::Verifying,
            Phase::CleaningUp,
        ];
        match self.dice.below(10) {
            0 | 1 => Trouble::Crash(PHASES[self.dice.below(PHASES.len())]),
            2 => Trouble::Close(Duration::from_micros(self.dice.next() % 40_000)),
            _ => Trouble::None,
        }
    }

    /// The folders hold what is expected, and the engine agrees.
    pub fn check(&mut self) {
        for item in &mut self.items {
            assert_same("the folder", &files_in(&item.folder), &item.expected.disk);
            let shown = self.test.item(item.id);
            assert_eq!(shown.version.map(|version| version.build), Some(build_of(&item.expected.base)), "the version");
            let size: usize = item.expected.applied.values().map(Vec::len).sum();
            assert_eq!(
                (shown.size, shown.file_count),
                (size as u64, item.expected.applied.len() as u64),
                "what is installed"
            );
            item.known.entry(build_of(&item.expected.base)).or_insert_with(|| item.expected.base.clone());
            let profiles = self.test.engine.profiles(item.id).unwrap();
            assert_eq!(profiles.len(), item.expected.profiles.len());
            for profile in profiles {
                let expected = item.expected.profile(profile.id);
                let members: Vec<_> = profile.packages.iter().map(|member| (member.package, member.enabled)).collect();
                assert_eq!(members, expected.members, "the add-ons of {}", expected.name);
                assert_eq!(profile.is_active, item.expected.active == Some(profile.id));
                let gives = item.expected.goal(Kind::Switch, &item.expected.base, Some(profile.id)).composed;
                assert_eq!(profile.needs_apply, profile.is_active && gives != item.expected.gave);
            }
        }
        assert!(self.test.engine.interrupted_updates().unwrap().is_empty());
    }

    /// The versions of an item once it is known what each needs. The engine has
    /// to have looked at the folder since it was changed.
    pub fn versions(&self, at: usize) -> Vec<VersionInfo> {
        wait_for("the sizes of the versions", || {
            let versions = self.test.engine.versions(self.items[at].id).unwrap();
            versions.iter().all(|version| version.download_bytes.is_some()).then_some(versions)
        })
    }

    pub fn offline(&self, at: usize) -> Vec<BuildId> {
        let versions = self.versions(at).into_iter();
        versions.filter(|version| version.availability == Availability::Offline).map(|version| version.build).collect()
    }

    /// Lets the engine look at the folder without recording anything.
    pub fn look(&self, at: usize) {
        self.preview(UpdateSource::Restore { item: self.items[at].id }).unwrap();
    }

    /// What was pinned and here before is still here.
    pub fn check_promises(&self, at: usize) {
        let here = self.offline(at);
        let item = &self.items[at];
        for build in item.promised.iter().filter(|build| **build != build_of(&item.expected.base)) {
            assert!(here.contains(build), "{build} was pinned and is not here any more");
        }
    }

    pub fn preview(&self, source: UpdateSource) -> Result<UpdatePreview, ErrorKind> {
        let job = self.test.engine.preview_update(source).unwrap();
        match self.test.finish(job) {
            JobState::Completed(JobOutcome::Preview(preview)) => Ok(*preview),
            JobState::Failed(failure) => Err(failure.kind),
            other => panic!("{other:?}"),
        }
    }

    /// Starts something under trouble. `None` if the app was closed or crashed
    /// before it ended; then it has been opened again, and what was interrupted
    /// was finished or undone.
    pub fn run(&mut self, trouble: Trouble, start: impl FnOnce(&TestEngine) -> JobId) -> Option<JobOutcome> {
        if let Trouble::Crash(phase) = trouble {
            self.test.crash_in(phase);
        }
        let job = start(&self.test);
        match trouble {
            Trouble::None => return Some(self.test.done(job)),
            Trouble::Crash(_) => {
                if let JobState::Completed(outcome) = self.test.finish(job) {
                    // It never came to that phase. The next job must not either.
                    self.reopen();
                    return Some(outcome);
                }
            }
            Trouble::Close(after) => std::thread::sleep(after),
        }
        self.reopen();
        None
    }

    pub fn wait_idle(&self) {
        wait_for("the jobs to end", || {
            self.test.engine.jobs().unwrap().iter().all(|job| !job.state.is_active()).then_some(())
        });
    }

    pub fn reopen(&mut self) {
        self.test.reopen();
        self.wait_idle();
        for waiting in self.test.engine.interrupted_updates().unwrap() {
            let at = self.items.iter().position(|item| Some(item.id) == waiting.item).expect("an item of the library");
            assert_eq!(waiting.path, self.items[at].folder);
            let action = if self.dice.once_in(2) { RecoveryAction::Continue } else { RecoveryAction::Restore };
            self.note(format!("  {action:?}"));
            assert!(waiting.can_restore);
            assert!(waiting.can_continue, "all of the data is on this computer");
            self.test.done(self.test.engine.resolve_interrupted(waiting.id, action).unwrap());
        }
        self.wait_idle();
    }

    /// Installs a preview. The model follows: to the end, or, after trouble, to
    /// whichever side the engine says.
    pub fn install(&mut self, at: usize, preview: &UpdatePreview, goal: &Goal) {
        let keep_previous = !self.dice.once_in(4);
        let policy = if self.dice.once_in(2) { ConflictChoice::KeepCopies } else { ConflictChoice::Overwrite };
        let trouble = self.trouble();
        let conflicts = if preview.conflicts.is_empty() { ConflictChoice::Stop } else { policy };
        self.note(format!("  install, keep {keep_previous}, {conflicts:?}, {trouble:?}"));
        let before = self.items[at].expected.clone();
        let mut after = before.clone();
        after.install(goal);
        let request = InstallRequest { preview: preview.id, keep_previous, conflicts };
        let done = self.run(trouble, |test| test.engine.install(request).unwrap());

        // Copies of the user's files have names that only the engine knows.
        let found = files_in(&self.items[at].folder);
        let mut saved: Vec<Vec<u8>> = before.conflicts(goal).iter().map(|path| before.disk[path].clone()).collect();
        if conflicts == ConflictChoice::KeepCopies {
            let new: Vec<_> = found.iter().filter(|(path, _)| !after.disk.contains_key(*path)).collect();
            for (path, bytes) in new.into_iter().filter(|(path, _)| path.contains("(your copy")) {
                if let Some(copy) = saved.iter().position(|saved| saved == bytes) {
                    saved.remove(copy);
                    after.disk.insert(path.clone(), bytes.clone());
                    after.own.insert(path.clone());
                }
            }
            if found == after.disk {
                assert!(saved.is_empty(), "a copy is missing");
            }
        }
        let finished = done.is_some() || {
            self.look(at);
            let shown = self.test.item(self.items[at].id);
            let profiles = self.test.engine.profiles(self.items[at].id).unwrap();
            let is_intact = shown.status != ItemStatus::ChangedLocally;
            let says = |state: &Expected| {
                let name = state.active.map(|active| state.profile(active).name.clone());
                // An update may have switched add-ons off.
                let same_members = profiles.iter().all(|profile| {
                    let members = profile.packages.iter().map(|member| (member.package, member.enabled));
                    members.eq(state.profile(profile.id).members.iter().copied())
                });
                shown.version.as_ref().map(|version| version.build) == Some(build_of(&state.base))
                    && shown.active_profile == name
                    && same_members
            };
            let known = (says(&before), says(&after), is_intact);
            self.log.push(format!("  it says before, after, intact: {known:?}"));
            match known {
                // The same version, profile and add-ons: only the files can tell, or, if
                // they are the same too, whether the user's own files are known.
                (true, true, _) => found == after.disk && is_intact == after.is_intact(),
                (_, says_after, _) => says_after,
            }
        };
        self.note(format!("  -> {}", if finished { "installed" } else { "nothing happened" }));
        let item = &mut self.items[at];
        let previous = build_of(&before.base);
        if finished {
            item.expected = after;
            item.known.insert(build_of(&goal.base), goal.base.clone());
        }
        assert_same("after an update", &found, &item.expected.disk);
        self.look(at);
        self.check_promises(at);
        if let Some(JobOutcome::Installed(summary)) = &done
            && previous != build_of(&goal.base)
        {
            let here = self.offline(at);
            if summary.kept_previous {
                assert!(here.contains(&previous), "it was said that the previous version is kept");
            }
            // With add-ons on, files behind them may have been lost before.
            if keep_previous && before.is_intact() && before.active.is_none() {
                assert!(summary.kept_previous, "it could have been kept");
            }
        }
    }

    /// Every version shown as available offline is brought back, byte for byte,
    /// and the folder as it was in the end.
    pub fn restore_everything(&mut self) {
        for at in 0..self.items.len() {
            self.note(format!("everything of item {at}"));
            let id = self.items[at].id;
            // First the folder as it is becomes a version without add-ons.
            self.items[at].expected.scan();
            self.test.done(self.test.engine.scan(id).unwrap());
            self.check();
            self.test.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
            for build in self.offline(at) {
                let files = self.items[at].known[&build].clone();
                let preview = self.preview(UpdateSource::Version { item: id, build }).unwrap();
                assert_eq!((preview.unavailable_bytes, preview.download_bytes), (0, 0), "{build} is here");
                let expected = &self.items[at].expected;
                let goal = expected.goal(Kind::Version, &files, expected.active);
                self.note(format!("  back to {build}"));
                self.items[at].expected.install(&goal);
                let request =
                    InstallRequest { preview: preview.id, keep_previous: true, conflicts: ConflictChoice::Overwrite };
                self.test.done(self.test.engine.install(request).unwrap());
                self.check();
            }
        }
    }
}
