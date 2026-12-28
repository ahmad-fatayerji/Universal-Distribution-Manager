//! The built program, end to end: the way of a version from one computer to
//! another and back, changed files, add-ons, settings.

mod support;

use std::fs;

use serde_json::Value;
use udm_core::testkit::{Tree, random_bytes};

use support::{Computer, assert_folder, folder, new_version, old_version, text};

#[test]
fn a_version_travels_by_patch_to_another_computer_and_back() {
    let temp = tempfile::tempdir().unwrap();
    let publisher = Computer::new(temp.path().join("publisher"));
    let friend = Computer::new(temp.path().join("friend"));
    let theirs = temp.path().join("Publisher's Game");
    let mine = temp.path().join("My Copy");
    let (one, two) = (old_version(), new_version());
    folder(&theirs, &one);
    folder(&mine, &one);

    let added = publisher.ok(&["add", text(&theirs), "--name", "Game"]);
    let build_one = added["item"]["version"]["build"].as_str().unwrap().to_owned();
    assert_eq!(publisher.ok(&["list"])["items"][0]["name"], "Game");
    assert_eq!(publisher.ok(&["check", "game"])["healthy"], true);

    fs::remove_dir_all(&theirs).unwrap();
    folder(&theirs, &two);
    let checked = publisher.expect(9, &["check", "Game"]);
    assert_eq!((&checked["healthy"], &checked["missing"][0]), (&Value::Bool(false), &Value::from("data/old.cfg")));
    let scanned = publisher.ok(&["scan", "Game"]);
    assert_eq!(scanned["changed"], true);
    let build_two = scanned["version"]["build"].as_str().unwrap().to_owned();
    assert_ne!(build_one, build_two);
    assert_eq!(publisher.ok(&["scan", "Game"])["changed"], false);

    publisher.ok(&["version", "set", "Game", &build_one[..8], "--number", "1.0"]);
    publisher.ok(&["version", "set", "Game", "current", "--number", "2.0", "--released", "2026-12-28"]);
    publisher.ok(&["version", "relate", "Game", "2.0", "newer", "1.0"]);
    let versions = publisher.ok(&["versions", "Game"]);
    assert_eq!(versions["versions"].as_array().unwrap().len(), 2);
    assert_eq!(versions["versions"][0]["number"], "2.0");
    assert_eq!(versions["versions"][0]["released"], "2026-12-28");

    // The friend sends a description of what they have; no old files needed.
    friend.ok(&["add", text(&mine), "--name", "Game"]);
    let list = temp.path().join("mine.udmlist");
    friend.ok(&["export-list", "Game", text(&list)]);
    let patch = temp.path().join("update.udmpatch");
    let created = publisher.ok(&[
        "patch",
        "create",
        "--new",
        text(&theirs),
        "--list",
        text(&list),
        "-o",
        text(&patch),
        "--label",
        "2.0",
    ]);
    let patch_bytes = created["patchBytes"].as_u64().unwrap();
    // Without the old files whole blocks travel, but not the unchanged ones.
    assert!(patch_bytes < created["fullSize"].as_u64().unwrap() * 2 / 3, "{created:#}");

    let inspected = friend.ok(&["patch", "inspect", text(&patch)]);
    assert_eq!((&inspected["from"], &inspected["to"]), (&Value::from(build_one.clone()), &Value::from(build_two)));
    assert_eq!(inspected["matches"][0], "Game");

    // Without --yes the direction is told and nothing changes.
    let run = friend.run(&["patch", "apply", text(&patch), "--to", text(&mine)]);
    assert_eq!(run.code, 5, "{}", run.stderr);
    assert!(run.stderr.contains("from:") && run.stderr.contains("to:"), "{}", run.stderr);
    assert_eq!(run.json["installed"], false);
    assert_eq!(run.json["preview"]["from"]["build"], build_one.as_str());
    assert_folder(&mine, &one);

    let applied = friend.ok(&["patch", "apply", text(&patch), "--to", text(&mine), "--yes", "--keep-previous"]);
    assert_eq!((&applied["installed"], &applied["result"]["keptPrevious"]), (&Value::Bool(true), &Value::Bool(true)));
    assert_folder(&mine, &two);

    // Back again, offline, from what was kept.
    let switched = friend.ok(&["switch", "Game", &build_one[..8], "--yes", "--keep-previous"]);
    assert_eq!(switched["preview"]["downloadBytes"], 0);
    assert_folder(&mine, &one);

    let storage = friend.ok(&["storage"]);
    assert_eq!(storage["items"][0]["keptVersions"], 1);
    assert!(storage["items"][0]["keptBytes"].as_u64().unwrap() > 0);
    // The setting is "latest only", so freeing space takes the kept one.
    let preview = friend.expect(5, &["clean-up"]);
    assert_eq!(preview["removed"].as_array().unwrap().len(), 1);
    assert_eq!(friend.ok(&["storage"])["items"][0]["keptVersions"], 1);
    assert_eq!(friend.ok(&["clean-up", "Game", "--yes"])["cleaned"], true);
    assert_eq!(friend.ok(&["storage"])["items"][0]["keptVersions"], 0);
    assert_folder(&mine, &one);
}

#[test]
fn changed_files_are_protected_and_restored_and_add_ons_switch() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let game = temp.path().join("Game");
    // A second copy of the settings: restoring needs the old bytes somewhere.
    let original = old_version().file("data/default.cfg", "quality=low");
    folder(&game, &original);
    computer.ok(&["add", text(&game), "--name", "Game"]);

    fs::write(game.join("data").join("old.cfg"), "mine").unwrap();
    let refused = computer.expect(6, &["restore", "Game", "--yes"]);
    assert_eq!(refused["preview"]["conflicts"][0]["path"], "data/old.cfg");
    assert_eq!(fs::read(game.join("data").join("old.cfg")).unwrap(), b"mine");
    computer.ok(&["restore", "Game", "--yes", "--conflicts", "overwrite"]);
    assert_folder(&game, &original);

    let overlay = temp.path().join("overlay");
    let modded_exe = random_bytes(9, 41_000);
    folder(&overlay, &Tree::new().file("app.exe", modded_exe.clone()));
    computer.ok(&["addon", "import", "Game", "--name", "Mod", "--folder", text(&overlay)]);
    assert_folder(&game, &original);
    computer.ok(&["profile", "create", "Game", "Modded", "--addon", "Mod"]);
    computer.ok(&["profile", "switch", "Game", "Modded", "--yes"]);
    assert_eq!(fs::read(game.join("app.exe")).unwrap(), modded_exe);
    assert_eq!(computer.ok(&["profile", "list", "Game"])["profiles"][0]["active"], true);
    computer.ok(&["profile", "switch", "Game", "original", "--yes"]);
    assert_folder(&game, &original);
}

#[test]
fn errors_settings_and_reports_have_stable_answers() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    assert_eq!(computer.ok(&["list"])["items"].as_array().unwrap().len(), 0);
    let missing = computer.run(&["scan", "nothing"]);
    assert_eq!(missing.code, 3);
    let error: Value = serde_json::from_str(missing.stderr.trim()).unwrap();
    assert_eq!(error["error"]["kind"], "NotFound");
    assert_eq!(computer.run(&["no-such-command"]).code, 2);
    computer.expect(6, &["add", "C:\\"]);
    assert_eq!(computer.ok(&["recover"])["interrupted"].as_array().unwrap().len(), 0);

    let settings = computer.ok(&["settings", "set", "block-kib", "128"]);
    assert_eq!(settings["settings"]["block_kib"], 128);
    computer.ok(&["settings", "set", "upload-limit", "500"]);
    assert_eq!(computer.ok(&["settings", "show"])["settings"]["upload_limit"], 512_000);
    computer.expect(6, &["settings", "set", "block-kib", "100"]);
    computer.expect(3, &["settings", "set", "nothing", "1"]);
    let history = temp.path().join("kept versions");
    let moved = computer.ok(&["settings", "set", "history-folder", text(&history)]);
    assert_eq!(moved["settings"]["history_folder"], text(&history), "it waited for the move");
    // A folder with the kept versions of another installation is refused, and
    // the command says so although the task has ended before it could look.
    let other = Computer::new(temp.path().join("other"));
    let theirs = temp.path().join("their versions");
    other.ok(&["settings", "set", "history-folder", text(&theirs)]);
    let kept = random_bytes(1, 1000);
    fs::write(theirs.join("00000001.udmpack"), [b"UDMPACK1".as_slice(), &kept].concat()).unwrap();
    computer.expect(6, &["settings", "set", "history-folder", text(&theirs)]);
    assert_eq!(computer.ok(&["settings", "show"])["settings"]["history_folder"], text(&history));

    let report = temp.path().join("report.txt");
    computer.ok(&["diagnostics", text(&report)]);
    assert!(fs::read_to_string(&report).unwrap().contains("== Settings =="));

    // As while the app is open.
    let lock = fs::File::options().write(true).open(temp.path().join("data").join("udm.lock")).unwrap();
    lock.try_lock().unwrap();
    let busy = computer.run(&["list"]);
    assert_eq!(busy.code, 4, "{}", busy.stderr);
    assert!(busy.stderr.contains("UDM is open"), "{}", busy.stderr);
    drop(lock);
    let words = computer.command().arg("list").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&words.stdout).trim(), "The library is empty.");
}
