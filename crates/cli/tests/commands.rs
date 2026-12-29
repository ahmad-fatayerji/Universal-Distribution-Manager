//! The built program: every command that `cli.rs` does not come across.

mod support;

use std::fs;
use std::os::windows::fs::OpenOptionsExt as _;
use std::process::Stdio;

use serde_json::Value;
use udm_core::testkit::{Tree, random_bytes};

use support::{Computer, assert_folder, folder, new_version, old_version, text};

#[test]
fn items_are_found_shown_renamed_and_forgotten() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let game = temp.path().join("Game");
    folder(&game, &old_version());
    // By the folder's own name, and without its files that nobody wants.
    fs::write(game.join("notes.log"), "x").unwrap();
    let added = computer.ok(&["add", text(&game), "--name", "Game", "--exclude", "*.log"]);
    assert_eq!(added["item"]["files"], 3);
    // Whatever games this computer has: the answer has its shape.
    assert!(computer.ok(&["discover"])["games"].is_array());

    fs::write(game.join("settings.ini"), b"volume=5").unwrap();
    computer.ok(&["check", "Game"]);
    let differs = &computer.ok(&["show", "Game"])["changes"];
    assert_eq!((differs["files"].as_u64(), differs["leaveOut"][0].as_str()), (Some(1), Some("settings.ini")));
    assert!(differs["updatedBy"].is_null());
    fs::remove_file(game.join("settings.ini")).unwrap();

    computer.ok(&["rename", "Game", "  Other Game "]);
    computer.expect(3, &["show", "Game"]);
    for typed in ["other game", text(&game), added["item"]["id"].as_str().unwrap()] {
        let shown = computer.ok(&["show", typed]);
        assert_eq!(shown["item"]["name"], "Other Game");
        assert_eq!(shown["versions"].as_array().unwrap().len(), 1);
        assert_eq!(shown["versions"][0]["current"], true);
    }
    assert_eq!(computer.expect(5, &["remove", "other game"])["removed"], false);
    assert_eq!(computer.ok(&["list"])["items"].as_array().unwrap().len(), 1);
    assert_eq!(computer.ok(&["remove", "other game", "--yes"])["removed"], true);
    assert_eq!(computer.ok(&["list"])["items"].as_array().unwrap().len(), 0);
    assert_eq!(fs::read(game.join("notes.log")).unwrap(), b"x");
}

#[test]
fn versions_are_ordered_only_as_the_user_says_and_kept_as_asked() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let game = temp.path().join("Game");
    folder(&game, &old_version());
    computer.ok(&["add", text(&game), "--name", "Game"]);
    computer.ok(&["version", "set", "Game", "current", "--number", "1.0"]);
    for (number, name) in [(2u8, "2.0"), (3, "3.0")] {
        fs::write(game.join("app.exe"), random_bytes(u64::from(number) + 10, 40_000)).unwrap();
        computer.ok(&["scan", "Game"]);
        // Nothing says yet which is newer, whatever the dates are.
        assert_eq!(relationship(&computer, "1.0"), "unknown");
        computer.ok(&["version", "set", "Game", "current", "--number", name, "--name", "Winter", "--notes", "n"]);
    }
    let twice = computer.expect(6, &["switch", "Game", "winter"]);
    assert_eq!(twice, Value::Null, "two versions have this name");

    computer.ok(&["version", "relate", "Game", "2.0", "newer", "1.0"]);
    computer.ok(&["version", "relate", "Game", "3.0", "newer", "2.0"]);
    assert_eq!(relationship(&computer, "1.0"), "older");
    // Round in a circle.
    computer.expect(6, &["version", "relate", "Game", "1.0", "newer", "3.0"]);
    assert_eq!(relationship(&computer, "1.0"), "older");
    // Of two versions one's own later word counts.
    computer.ok(&["version", "relate", "Game", "3.0", "alternative", "2.0"]);
    assert_eq!(relationship(&computer, "2.0"), "alternative");
    computer.ok(&["version", "relate", "Game", "3.0", "clear", "2.0"]);
    assert_eq!(relationship(&computer, "2.0"), "unknown");

    computer.expect(6, &["version", "set", "Game", "current", "--released", "28.12.2026"]);
    computer.ok(&["version", "pin", "Game", "3.0"]);
    let pinned = |number: &str| find(&computer, number)["pinned"].clone();
    assert_eq!((pinned("3.0"), pinned("2.0")), (Value::Bool(true), Value::Bool(false)));
    computer.ok(&["version", "unpin", "Game", "3.0"]);
    assert_eq!(pinned("3.0"), false);
    computer.expect(6, &["version", "pin", "Game", "1.0"]);
    computer.ok(&["keep", "Game", "last:2"]);
    computer.expect(6, &["keep", "Game", "sometimes"]);
}

#[test]
fn a_copy_lets_one_go_back_after_another_program_changed_the_files() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let game = temp.path().join("Game");
    folder(&game, &old_version());
    computer.ok(&["add", text(&game), "--name", "Game"]);
    computer.ok(&["version", "set", "Game", "current", "--number", "1.0"]);
    assert_eq!(computer.ok(&["keep", "Game"])["copy"]["state"], "off");
    assert_eq!(computer.ok(&["keep", "Game", "--copy", "on"])["copy"]["state"], "complete");

    fs::write(game.join("app.exe"), random_bytes(20, 40_000)).unwrap();
    // The scan takes its copy along before the program ends.
    computer.ok(&["scan", "Game"]);
    assert_eq!(computer.ok(&["keep", "Game"])["copy"]["state"], "complete");
    computer.ok(&["switch", "Game", "1.0", "--yes"]);
    assert_folder(&game, &old_version());

    computer.ok(&["keep", "Game", "--copy", "off"]);
    let shown = computer.expect(5, &["clean-up", "Game"]);
    assert_eq!(shown["removedCopies"].as_array().unwrap().len(), 1);
}

#[test]
fn no_command_waits_for_a_copy_that_waits_for_another_program() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let game = temp.path().join("Game");
    folder(&game, &old_version());
    computer.ok(&["add", text(&game), "--name", "Game"]);
    let running = fs::OpenOptions::new().read(true).share_mode(0).open(game.join("app.exe")).unwrap();
    assert_eq!(computer.ok(&["keep", "Game", "--copy", "on"])["copy"]["state"], "behind");
    computer.ok(&["versions", "Game"]);
    computer.ok(&["version", "pin", "Game", "current"]);
    drop(running);
    assert_eq!(computer.ok(&["keep", "Game", "--copy", "on"])["copy"]["state"], "complete");
}

fn find(computer: &Computer, number: &str) -> Value {
    let versions = computer.ok(&["versions", "Game"]);
    let versions = versions["versions"].as_array().unwrap().clone();
    versions.into_iter().find(|version| version["number"] == number).expect("the version is listed")
}

fn relationship(computer: &Computer, number: &str) -> String {
    find(computer, number)["relationship"].as_str().unwrap().to_owned()
}

#[test]
fn add_ons_travel_as_files_and_profiles_are_edited() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let game = temp.path().join("Game");
    folder(&game, &old_version());
    computer.ok(&["add", text(&game), "--name", "Game"]);
    for (name, file) in [("Sound", "sound.pak"), ("Maps", "maps.pak")] {
        let source = temp.path().join(name);
        folder(&source, &Tree::new().file(file, random_bytes(20, 9_000)));
        let imported = computer.ok(&["addon", "import", "Game", "--name", name, "--folder", text(&source)]);
        assert_eq!((&imported["added"], &imported["fit"]), (&Value::from(1), &Value::from("fits")));
    }
    computer.expect(6, &["addon", "import", "Game", "--name", "From nowhere"]);

    computer.ok(&["profile", "create", "Game", "Mine", "--addon", "Sound"]);
    computer.ok(&["profile", "set", "Game", "Mine", "--addon", "Maps", "--addon", "Sound:off"]);
    computer.ok(&["profile", "duplicate", "Game", "Mine", "Copy"]);
    computer.ok(&["profile", "rename", "Game", "Copy", "Second"]);
    let profiles = computer.ok(&["profile", "list", "Game"]);
    let second = profiles["profiles"].as_array().unwrap().iter().find(|p| p["name"] == "Second").unwrap();
    let enabled: Vec<&Value> = second["addons"].as_array().unwrap().iter().map(|addon| &addon["enabled"]).collect();
    assert_eq!(enabled, [&Value::Bool(true), &Value::Bool(false)]);

    computer.ok(&["profile", "switch", "Game", "Second", "--yes"]);
    assert_folder(&game, &old_version().file("maps.pak", random_bytes(20, 9_000)));
    computer.expect(4, &["addon", "delete", "Game", "Maps"]);
    computer.ok(&["profile", "switch", "Game", "original", "--yes"]);
    assert_folder(&game, &old_version());

    let file = temp.path().join("maps.udmaddon");
    computer.ok(&["addon", "export", "Game", "Maps", text(&file)]);
    for profile in ["Mine", "Second"] {
        computer.ok(&["profile", "delete", "Game", profile]);
    }
    computer.ok(&["addon", "delete", "Game", "Maps"]);
    assert_eq!(computer.ok(&["addon", "list", "Game"])["addons"].as_array().unwrap().len(), 1);
    computer.ok(&["addon", "import", "Game", "--name", "Maps again", "--file", text(&file)]);
    assert_eq!(computer.ok(&["addon", "list", "Game"])["addons"].as_array().unwrap().len(), 2);
}

#[test]
fn a_known_version_makes_a_patch_and_the_direction_is_said_in_words() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let (game, next) = (temp.path().join("Game"), temp.path().join("Next"));
    folder(&game, &old_version());
    folder(&next, &new_version());
    computer.ok(&["add", text(&game), "--name", "Game"]);
    computer.ok(&["version", "set", "Game", "current", "--number", "1.0"]);
    let patch = temp.path().join("next.udmpatch");
    let create = ["patch", "create", "--new", text(&next), "--item", "Game", "--version", "1.0"];
    let options = ["-o", text(&patch), "--preset", "fast", "--label", "Next"];
    computer.ok(&[&create[..], &options[..]].concat());

    // Without --json: on a terminal, or for somebody who reads it.
    let apply = ["patch", "apply", text(&patch), "--to", text(&game)];
    let shown = computer.command().args(apply).output().unwrap();
    assert_eq!(shown.status.code(), Some(5));
    let shown = String::from_utf8(shown.stdout).unwrap();
    let (from, to) = (shown.find("from: V1.0").expect(&shown), shown.find("to:   ").expect(&shown));
    assert!(from < to && to < shown.find("Nothing was changed.").unwrap(), "{shown}");
    assert!(shown.contains("in an unknown order"), "nobody said that it is newer: {shown}");
    assert_folder(&game, &old_version());

    let done = computer.command().args(apply).arg("--yes").output().unwrap();
    assert_eq!(done.status.code(), Some(0));
    let done = String::from_utf8(done.stdout).unwrap();
    assert!(done.find("from:").unwrap() < done.find("Installed ").unwrap(), "{done}");
    assert!(!done.contains('\r'), "no progress where nobody watches");
    assert_folder(&game, &new_version());
}

#[test]
fn a_patch_is_made_between_versions_the_app_knows_in_both_directions() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let (game, next) = (temp.path().join("Game"), temp.path().join("Next"));
    folder(&game, &old_version());
    folder(&next, &new_version());
    computer.ok(&["add", text(&game), "--name", "Game"]);
    computer.ok(&["version", "set", "Game", "current", "--number", "1.0"]);
    computer.ok(&["keep", "Game", "all"]);
    let first = temp.path().join("first.udmpatch");
    computer.ok(&["patch", "create", "--new", text(&next), "--item", "Game", "--version", "1.0", "-o", text(&first)]);
    computer.ok(&["patch", "apply", text(&first), "--to", text(&game), "--yes", "--keep-previous"]);
    computer.ok(&["version", "set", "Game", "current", "--number", "2.0"]);

    // Both sides are versions the app knows: the installed and the kept one.
    for (name, new, old, expected, held) in
        [("forward", "2.0", "1.0", new_version(), old_version()), ("back", "1.0", "2.0", old_version(), new_version())]
    {
        let patch = temp.path().join(format!("{name}.udmpatch"));
        let create = ["patch", "create", "--item", "Game", "--new-version", new, "--version", old, "-o", text(&patch)];
        let made = computer.ok(&create);
        assert!(made["patchBytes"].as_u64().unwrap() > 0, "{made:#}");
        let elsewhere = temp.path().join(name);
        folder(&elsewhere, &held);
        computer.ok(&["patch", "apply", text(&patch), "--to", text(&elsewhere), "--yes"]);
        assert_folder(&elsewhere, &expected);
    }

    let none = temp.path().join("none.udmpatch");
    let create = ["patch", "create", "--new-item", "Game", "--new-version", "current", "--old", text(&game)];
    let same = computer.ok(&[&create[..], &["-o", text(&none)]].concat());
    assert_eq!(same["nothingToPatch"], true);
    assert!(!none.exists());
}

/// A game writes into its folder while add-ons are on. Switching them off is
/// said in plain words and touches nothing of that.
#[test]
fn add_ons_are_switched_off_in_a_folder_that_was_played_in() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let (game, source) = (temp.path().join("Game"), temp.path().join("Mod"));
    let played = |tree: Tree| tree.file("users/save.dat", "level 7").file("users/log.txt", "played");
    folder(&game, &old_version().file("users/save.dat", "level 1"));
    folder(&source, &Tree::new().file("mods/settings.ini", "fov=90"));
    computer.ok(&["add", text(&game), "--name", "Game"]);
    computer.ok(&["addon", "import", "Game", "--name", "Mod", "--folder", text(&source)]);
    computer.ok(&["profile", "create", "Game", "Modded", "--addon", "Mod"]);
    computer.ok(&["profile", "switch", "Game", "Modded", "--yes"]);
    folder(&game, &played(Tree::new()));

    let off = computer.command().args(["profile", "switch", "Game", "original", "--yes"]).output().unwrap();
    let words = String::from_utf8(off.stdout).unwrap();
    assert_eq!(off.status.code(), Some(0), "{words}");
    assert!(words.contains("To download: nothing") && words.contains("Nothing had to be downloaded."), "{words}");
    assert!(!words.contains("Conflict") && !words.contains(" 0 B"), "{words}");
    assert_folder(&game, &played(old_version()));
    let differs = computer.expect(9, &["check", "Game"]);
    assert_eq!(differs["changed"], serde_json::json!(["users/save.dat"]), "{differs:#}");
}

#[test]
fn sharing_status_works_without_sharing() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let status = computer.ok(&["share", "status"]);
    assert_eq!(status["device"]["connection"], "off");
    for list in ["friends", "groups", "shared", "offered", "offers", "incomingOffers"] {
        assert_eq!(status[list].as_array().map(Vec::len), Some(0), "{list}: {status:#}");
    }
    let words = computer.command().args(["share", "status"]).output().unwrap();
    assert!(String::from_utf8_lossy(&words.stdout).contains("(sharing is off)"));
}

#[test]
fn a_reader_that_goes_away_is_not_an_error() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let mut command = computer.command();
    let mut child = command.args(["settings", "show"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    drop(child.stdout.take());
    let output = child.wait_with_output().unwrap();
    assert_eq!((output.status.code(), String::from_utf8_lossy(&output.stderr).as_ref()), (Some(0), ""));
}
