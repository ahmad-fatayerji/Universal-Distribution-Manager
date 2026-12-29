//! Add-ons are switched in a folder in which a game has written, and that is
//! stopped at any moment: every file is then what it was or what it was to
//! become, and what the game wrote is there.

mod updates_support;

use std::fs;

use udm_api::{Backend, ConflictChoice, ItemStatus, JobState, PackageSource, RecoveryAction, UpdateSource};
use udm_core::testkit::{Tree, random_bytes};
use udm_core::{CollectionId, Phase, ProfileId};
use udm_engine::testing::{TestEngine, assert_folder, wait_for};
use updates_support::*;

/// There is one more where originals are set aside.
const PHASES: [Phase; 4] = [Phase::Rebuilding, Phase::Installing, Phase::Verifying, Phase::CleaningUp];

/// The game as it was added.
fn game() -> Tree {
    version(1)
        .file("twin.dat", random_bytes(201, 12_000))
        .file("users/save.dat", b"level 1".to_vec())
        .file("users/settings.lua", b"volume=5".to_vec())
}

/// The same after a session: files are changed, gone and new. One of them had
/// the content of the program, which the add-ons replace.
fn played(mut tree: Tree) -> Tree {
    tree.0.remove("users/settings.lua");
    tree.file("users/save.dat", b"level 7".to_vec())
        .file("users/log.txt", b"played".to_vec())
        .file("twin.dat", b"written over".to_vec())
}

fn play(t: &TestEngine) {
    let folder = t.path("App");
    fs::write(folder.join("users/save.dat"), "level 7").unwrap();
    fs::write(folder.join("users/log.txt"), "played").unwrap();
    fs::write(folder.join("twin.dat"), "written over").unwrap();
    fs::remove_file(folder.join("users/settings.lua")).unwrap();
}

struct Mods {
    /// Replaces the program, brings a file and removes one.
    one: ProfileId,
    /// Replaces the program with another one and brings another file.
    two: ProfileId,
}

/// The game with the add-ons of a profile.
fn with(mods: &Mods, active: Option<ProfileId>, tree: Tree) -> Tree {
    match active {
        Some(id) if id == mods.one => {
            let tree = tree.file("app.exe", random_bytes(900, 12_000)).file("mods/one.dat", random_bytes(901, 9_000));
            tree.without("common.dat")
        }
        Some(_) => tree.file("app.exe", random_bytes(910, 12_000)).file("mods/two.dat", random_bytes(911, 9_000)),
        None => tree,
    }
}

fn set_up(t: &TestEngine) -> (CollectionId, Mods) {
    let id = item(t, &game());
    let shape = Mods { one: ProfileId::new(), two: ProfileId::new() };
    let profile = |name: &str, which: ProfileId| {
        let copy = t.folder(name, &with(&shape, Some(which), game()));
        let package = import(t, id, name, PackageSource::ModifiedCopy(copy));
        t.engine.create_profile(id, name, &[package]).unwrap()
    };
    let mods = Mods { one: profile("One", shape.one), two: profile("Two", shape.two) };
    (id, mods)
}

/// Starts a switch that stops dead in `phase`.
fn crash(t: &TestEngine, id: CollectionId, to: Option<ProfileId>, phase: Phase, conflicts: ConflictChoice) {
    let shown = preview(t, UpdateSource::Profile { item: id, profile: to });
    t.crash_in(phase);
    let job = t.engine.install(request(&shown, false, conflicts)).unwrap();
    assert!(matches!(t.finish(job), JobState::Failed(_)), "the crash did not happen in {phase:?}");
}

#[track_caller]
fn wait_idle(t: &TestEngine) {
    wait_for("the jobs to end", || t.engine.jobs().unwrap().iter().all(|job| !job.state.is_active()).then_some(()));
}

fn active(t: &TestEngine, id: CollectionId) -> Option<ProfileId> {
    t.engine.profiles(id).unwrap().into_iter().find(|profile| profile.is_active).map(|profile| profile.id)
}

/// Opens the app again and answers its question. Says whether there was one.
fn recover(t: &mut TestEngine, action: RecoveryAction) -> bool {
    t.reopen();
    wait_idle(t);
    let waiting = t.engine.interrupted_updates().unwrap();
    for update in &waiting {
        assert!(update.can_continue && update.can_restore);
        t.done(t.engine.resolve_interrupted(update.id, action).unwrap());
    }
    wait_idle(t);
    assert!(t.engine.interrupted_updates().unwrap().is_empty());
    !waiting.is_empty()
}

/// Each of the kinds of switch, interrupted in each phase, continued and undone.
fn interrupted(from: usize, to: usize) {
    let mut asked = 0;
    let more = (to != 0).then_some(Phase::KeepingHistory);
    for phase in PHASES.into_iter().chain(more) {
        for action in [RecoveryAction::Continue, RecoveryAction::Restore] {
            let mut t = TestEngine::new();
            let (id, mods) = set_up(&t);
            let sides = [None, Some(mods.one), Some(mods.two)];
            let (from, to) = (sides[from], sides[to]);
            if from.is_some() {
                switch(&t, id, from);
            }
            play(&t);
            crash(&t, id, to, phase, ConflictChoice::Stop);
            // The game goes on before anybody opens the app again.
            fs::write(t.path("App").join("users/save.dat"), "level 8").unwrap();
            let now = |active| with(&mods, active, played(game())).file("users/save.dat", b"level 8".to_vec());
            let was_asked = recover(&mut t, action);
            asked += usize::from(was_asked);

            preview(&t, UpdateSource::Restore { item: id });
            let side = active(&t, id);
            assert!([from, to].contains(&side));
            if was_asked {
                assert_eq!(side, if action == RecoveryAction::Continue { to } else { from }, "{phase:?} {action:?}");
            } else if phase == Phase::CleaningUp {
                assert_eq!(side, to, "all of it was done");
            }
            assert_folder(&t.path("App"), &now(side));
            t.wait_status(id, &ItemStatus::ChangedLocally);
            assert_eq!(current(&t, id), build(&game()), "the version is the same");

            // From there every other state can be reached, without anything lost.
            for next in [Some(mods.two), Some(mods.one), None] {
                let shown = preview(&t, UpdateSource::Profile { item: id, profile: next });
                assert_eq!((shown.unavailable_bytes, shown.not_restored.count, shown.conflicts.len()), (0, 0, 0));
                install(&t, &shown);
                assert_folder(&t.path("App"), &now(next));
            }
        }
    }
    assert!(asked >= 4, "only {asked} crashes left a question");
}

#[test]
fn switching_on_is_finished_or_undone_after_a_crash() {
    interrupted(0, 1);
}

#[test]
fn switching_off_is_finished_or_undone_after_a_crash() {
    interrupted(1, 0);
}

#[test]
fn switching_to_other_add_ons_is_finished_or_undone_after_a_crash() {
    interrupted(1, 2);
}

/// Most of the add-on's files are ones that cannot be put back: they stay on
/// either side and say nothing about how far it came.
#[test]
fn a_switch_without_the_originals_is_finished_or_undone_after_a_crash() {
    for phase in PHASES {
        for action in [RecoveryAction::Continue, RecoveryAction::Restore] {
            let mut t = TestEngine::new();
            let many = |tree: Tree, seed: u64| {
                (0..5).fold(tree, |tree, i| tree.file(&format!("data/{i}.pak"), random_bytes(seed + i, 5_000)))
            };
            let id = item(&t, &many(game(), 400));
            let overlay = many(Tree::new(), 500).file("mods/one.dat", "one");
            let package = import(&t, id, "One", PackageSource::Folder(t.folder("overlay", &overlay)));
            let on = t.engine.create_profile(id, "One", &[package]).unwrap();
            switch(&t, id, Some(on));
            damage(&t);
            let off = UpdateSource::Profile { item: id, profile: None };
            let first = preview(&t, off.clone());
            failure(t.finish(t.engine.install(request(&first, false, ConflictChoice::Stop)).unwrap()));
            play(&t);
            assert_eq!(preview(&t, off).not_restored.count, 5);
            crash(&t, id, None, phase, ConflictChoice::Stop);
            let was_asked = recover(&mut t, action);
            preview(&t, UpdateSource::Restore { item: id });
            let side = active(&t, id);
            if phase == Phase::CleaningUp && !was_asked {
                assert_eq!(side, None, "all of it was done");
            }
            let left = many(played(game()), 500);
            let expected = if side.is_some() { left.file("mods/one.dat", "one") } else { left };
            assert_folder(&t.path("App"), &expected);
            t.wait_status(id, &ItemStatus::ChangedLocally);
        }
    }
}

/// What the program has written into the add-on's files is saved beside them or
/// still there, wherever it stops.
#[test]
fn changed_files_of_an_add_on_outlive_a_crash_while_it_is_switched_off() {
    for phase in PHASES {
        for (action, is_recorded) in
            [(RecoveryAction::Continue, false), (RecoveryAction::Restore, false), (RecoveryAction::Continue, true)]
        {
            let mut t = TestEngine::new();
            let (id, mods) = set_up(&t);
            switch(&t, id, Some(mods.one));
            play(&t);
            let folder = t.path("App");
            fs::write(folder.join("mods/one.dat"), "my settings").unwrap();
            fs::write(folder.join("app.exe"), "patched since").unwrap();
            if is_recorded {
                t.done(t.engine.scan(id).unwrap());
            }
            crash(&t, id, None, phase, ConflictChoice::KeepCopies);
            recover(&mut t, action);
            preview(&t, UpdateSource::Restore { item: id });
            let expected = if active(&t, id).is_some() {
                with(&mods, Some(mods.one), played(game()))
                    .file("mods/one.dat", b"my settings".to_vec())
                    .file("app.exe", b"patched since".to_vec())
            } else {
                played(game())
                    .file("mods/one (your copy).dat", b"my settings".to_vec())
                    .file("app (your copy).exe", b"patched since".to_vec())
            };
            assert_folder(&folder, &expected);
            if active(&t, id).is_some() {
                let off = preview(&t, UpdateSource::Profile { item: id, profile: None });
                let asked: Vec<_> = off.conflicts.iter().map(|conflict| conflict.path.to_string()).collect();
                assert_eq!(asked, ["app.exe", "mods/one.dat"]);
            }
        }
    }
}
