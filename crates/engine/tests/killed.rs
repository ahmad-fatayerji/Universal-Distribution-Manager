//! The app is killed for real, at any moment of its work: no unwinding, no
//! destructors, no last write. Unlike a loss of power this keeps what was
//! handed to Windows, so it tests the order of steps and not the flushing.

mod updates_support;

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use udm_api::{Availability, Backend, PackageSource, RecoveryAction, RetentionPolicy, UpdateSource};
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

/// Goes from version to version and switches the add-on on and off, until it is
/// killed.
#[test]
#[ignore = "started by the other test, which kills it"]
fn the_app_that_is_killed() {
    let Some(folder) = std::env::var_os(FOLDER).map(PathBuf::from) else { return };
    let t = TestEngine::with(|config| {
        config.background = false;
        config.data_dir = folder.join("data");
        config.cache_dir = folder.join("cache");
    });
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
        let mut app = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "the_app_that_is_killed", "--nocapture"])
            .env(FOLDER, t.temp.path())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(app.stdout.take().unwrap());
        assert!(output.lines().map_while(Result::ok).any(|line| line.contains(STARTED)), "it did not start");
        std::thread::sleep(Duration::from_micros(chance(400_000).into()));
        app.kill().unwrap();
        app.wait().unwrap();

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
        let versions = wait_for("the sizes of the versions", || {
            let versions = t.engine.versions(id).unwrap();
            versions.iter().all(|version| version.download_bytes.is_some()).then_some(versions)
        });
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
