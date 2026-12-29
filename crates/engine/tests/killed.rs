//! The app is killed for real, at any moment of its work: no unwinding, no
//! destructors, no last write. Unlike a loss of power this keeps what was
//! handed to Windows, so it tests the order of steps and not the flushing.

mod updates_support;

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use udm_api::{Availability, Backend, CopyState, PackageSource, RecoveryAction, RetentionPolicy, UpdateSource};
use udm_core::CollectionId;
use udm_core::testkit::{Tree, random_bytes};
use udm_engine::testing::{TestEngine, assert_folder, wait_for};
use updates_support::*;

const FOLDER: &str = "UDM_TEST_KILLED";
const STARTED: &str = "at work";
const VERSIONS: u64 = 4;

/// Any number below `limit`. The moment of a kill cannot be repeated anyway.
fn chance(limit: u32) -> u32 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    // The clock moves in steps of 100 ns.
    now.subsec_nanos() / 100 % limit
}

/// The versions differ in many files, so that every phase takes a while.
fn large(number: u64) -> Tree {
    (0..40).fold(version(number), |tree, i| {
        tree.file(&format!("many/{i}.bin"), random_bytes(1000 + i * 10 + number % (i % 3 + 1), 9_000))
    })
}

/// Fits every version: it replaces a file that all of them have.
fn add_on() -> Tree {
    Tree::new().file("common.dat", random_bytes(900, 25_000)).file("mods/more.dat", random_bytes(901, 9_000))
}

/// What the engine says that the folder holds.
fn recorded(t: &TestEngine, id: CollectionId) -> Tree {
    let build = current(t, id);
    let mut tree = (1..=VERSIONS).map(large).find(|tree| self::build(tree) == build).expect("a known version");
    if t.item(id).active_profile.is_some() {
        tree.0.extend(add_on().0);
    }
    tree
}

/// The app on the data of the other test, in the process that will be killed.
fn at_work() -> Option<(TestEngine, PathBuf)> {
    let folder = std::env::var_os(FOLDER).map(PathBuf::from)?;
    let t = TestEngine::with(|config| {
        config.background = false;
        config.data_dir = folder.join("data");
        config.cache_dir = folder.join("cache");
    });
    Some((t, folder))
}

/// Starts a test in a process of its own, kills it soon after it has said
/// `until`, and gives everything that it said.
fn kill(test: &str, data: &Path, until: &str, within: u32) -> Vec<String> {
    let mut app = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", test, "--nocapture"])
        .env(FOLDER, data)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(app.stdout.take().unwrap()).lines().map_while(Result::ok);
    let mut said = Vec::new();
    while !said.last().is_some_and(|line: &String| line.contains(until)) {
        said.push(lines.next().expect("it goes on until it is killed"));
    }
    std::thread::sleep(Duration::from_micros(chance(within).into()));
    app.kill().unwrap();
    app.wait().unwrap();
    said.extend(lines);
    said
}

/// Goes from version to version and switches the add-on on and off, until it is
/// killed.
#[test]
#[ignore = "started by the other test, which kills it"]
fn the_app_that_is_killed() {
    let Some((t, _)) = at_work() else { return };
    let id = t.engine.library().unwrap()[0].id;
    let profile = t.engine.profiles(id).unwrap()[0].id;
    println!("{STARTED}");
    for number in (1..=VERSIONS).cycle().skip(chance(VERSIONS as u32) as usize) {
        let shown = preview(&t, UpdateSource::Version { item: id, build: build(&large(number)) });
        if !shown.is_same_version() {
            install(&t, &shown);
        }
        if chance(3) == 0 {
            let is_on = t.item(id).active_profile.is_some();
            switch(&t, id, (!is_on).then_some(profile));
        }
    }
}

#[test]
fn killing_the_app_leaves_one_version_whole_and_all_others_within_reach() {
    let mut t = TestEngine::new();
    let id = t.add(&t.folder("App", &large(1)));
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    for number in 2..=VERSIONS {
        let source = from_patch(&t, &format!("to {number}"), &large(number - 1), &large(number));
        install(&t, &preview(&t, source));
    }
    let package = import(&t, id, "More", PackageSource::Folder(t.folder("overlay", &add_on())));
    t.engine.create_profile(id, "With more", &[package]).unwrap();
    let mut interrupted = 0;
    for round in 0..12 {
        t.engine.close();
        kill("the_app_that_is_killed", t.temp.path(), STARTED, 400_000);
        t.reopen();
        wait_for("what the start found to do", || {
            t.engine.jobs().unwrap().iter().all(|job| !job.state.is_active()).then_some(())
        });
        for waiting in t.engine.interrupted_updates().unwrap() {
            let action = if round % 2 == 0 { RecoveryAction::Continue } else { RecoveryAction::Restore };
            t.done(t.engine.resolve_interrupted(waiting.id, action).unwrap());
            interrupted += 1;
        }
        // Whatever was not written down yet is, before the item is used again.
        preview(&t, UpdateSource::Restore { item: id });
        assert_folder(&t.path("App"), &recorded(&t, id));
        let versions = t.compared(id);
        assert_eq!(versions.len() as u64, VERSIONS);
        for version in versions.iter().filter(|version| !version.is_current) {
            assert_eq!(version.availability, Availability::Offline, "{}", version.build);
        }
    }
    println!("{interrupted} of 12 left an update for the user to decide");
    switch(&t, id, None);
    for number in 1..=VERSIONS {
        let shown = preview(&t, UpdateSource::Version { item: id, build: build(&large(number)) });
        if !shown.is_same_version() {
            install(&t, &shown);
        }
        assert_folder(&t.path("App"), &large(number));
    }
}

/// What a launcher does. What is being read at that moment goes a little later.
fn replace(folder: &Path, new: &Tree) {
    wait_for("the folder to be empty", || {
        let removed = std::fs::remove_dir_all(folder);
        (removed.is_ok() || !folder.exists()).then_some(())
    });
    std::fs::create_dir_all(folder).unwrap();
    new.write_to(folder);
}

const SAFE: &str = "safe: ";
const GIVEN_UP: &str = "given up";

/// Another program brings one version after the other, and each is copied, until
/// all of this is killed. Now and then the copy is given up and made again.
#[test]
#[ignore = "started by the other test, which kills it"]
fn the_app_that_is_killed_while_it_copies() {
    let Some((t, folder)) = at_work() else { return };
    let id = t.engine.library().unwrap()[0].id;
    let folder = folder.join("folders/App");
    println!("{STARTED}");
    for number in (1..=VERSIONS).cycle().skip(chance(VERSIONS as u32) as usize) {
        replace(&folder, &large(number));
        t.done(t.engine.scan(id).unwrap());
        // Not always to the end.
        if chance(4) == 0 {
            continue;
        }
        wait_for("the copy", || {
            let CopyState::Complete(version) = t.engine.item(id).unwrap().copy else { return None };
            (version.build == build(&large(number))).then_some(())
        });
        println!("{SAFE}{number}");
        if chance(4) == 0 {
            println!("{GIVEN_UP}");
            t.engine.set_keep_copy(id, false).unwrap();
            t.engine.preview_cleanup(Some(id)).unwrap();
            t.done(t.engine.clean_up(Some(id)).unwrap());
            t.engine.set_keep_copy(id, true).unwrap();
        }
    }
}

#[test]
fn killing_the_app_costs_no_version_that_a_safety_copy_had_in_full() {
    let mut t = TestEngine::new();
    let folder = t.folder("App", &large(1));
    let id = t.add(&folder);
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    t.engine.set_keep_copy(id, true).unwrap();
    let (mut safe, mut finished) = (BTreeSet::new(), 0);
    for round in 0..12 {
        t.engine.close();
        // Now and then a copy has to be finished first, however long that takes.
        let until = if round % 4 == 0 { SAFE } else { STARTED };
        for line in kill("the_app_that_is_killed_while_it_copies", t.temp.path(), until, 1_500_000) {
            if let Some(number) = line.strip_prefix(SAFE) {
                safe.insert(number.parse::<u64>().unwrap());
                finished += 1;
            } else if line == GIVEN_UP {
                // From then on the others rely on the folder again.
                safe.clear();
            }
        }
        t.reopen();
        // It may have been off at that moment.
        t.engine.set_keep_copy(id, true).unwrap();
        // Another program does the worst before anybody looks.
        let other = Tree::new().file("app.exe", random_bytes(5_000 + round, 9_000));
        replace(&folder, &other);
        t.done(t.engine.scan(id).unwrap());
        wait_for("the copy", || {
            let CopyState::Complete(version) = t.engine.item(id).unwrap().copy else { return None };
            (version.build == build(&other)).then_some(())
        });
        let versions = t.compared(id);
        for number in &safe {
            let shown = versions.iter().find(|version| version.build == build(&large(*number))).unwrap();
            assert_eq!(shown.availability, Availability::Offline, "round {round}: version {number} of {safe:?}");
        }
    }
    println!("{finished} copies were finished in 12 rounds");
    assert!(finished >= 3);
    for number in safe {
        install(&t, &preview(&t, UpdateSource::Version { item: id, build: build(&large(number)) }));
        assert_folder(&folder, &large(number));
    }
}
