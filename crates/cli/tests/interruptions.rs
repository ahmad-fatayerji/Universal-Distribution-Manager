//! The built program when it is interrupted, and after an update was.

mod support;

use std::fs;
use std::os::windows::process::CommandExt;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::Value;
use udm_api::{Backend, ConflictChoice, InstallRequest, JobOutcome, JobState, Phase, UpdateSource};
use udm_core::testkit::{Tree, random_bytes};
use udm_engine::testing::TestEngine;

use support::{Computer, assert_folder, folder, new_version, old_version, text};

const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
const CTRL_BREAK_EVENT: u32 = 1;

unsafe extern "system" {
    fn GenerateConsoleCtrlEvent(event: u32, process_group: u32) -> i32;
}

#[test]
fn ctrl_c_stops_at_a_safe_point() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let game = temp.path().join("Game");
    let tree = (0..600)
        .fold(Tree::new(), |tree, number| tree.file(&format!("part {number:03}.bin"), random_bytes(number, 100_000)));
    folder(&game, &tree);

    let mut command = computer.command();
    // Its own group, so that the test itself does not get the event. Ctrl+C
    // cannot be sent to one group; Ctrl+Break takes the same way.
    command.args(["--json", "add", text(&game), "--name", "Game"]).creation_flags(CREATE_NEW_PROCESS_GROUP);
    let child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    // The program listens before it opens its data.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !computer.data.join("udm.db").exists() {
        assert!(Instant::now() < deadline, "it did not start");
        std::thread::sleep(Duration::from_millis(2));
    }
    // SAFETY: a plain call into Windows without pointers.
    let sent = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) };
    assert_ne!(sent, 0, "{}", std::io::Error::last_os_error());
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(7), "{stderr}");
    assert!(output.stdout.is_empty(), "{}", String::from_utf8_lossy(&output.stdout));
    let error: Value = serde_json::from_str(stderr.lines().last().unwrap()).unwrap();
    assert_eq!(error["error"]["kind"], "Cancelled");

    // Nothing is locked or half done.
    assert_folder(&game, &tree);
    let items = computer.ok(&["list"]);
    if items["items"].as_array().unwrap().is_empty() {
        computer.ok(&["add", text(&game), "--name", "Game"]);
    } else {
        computer.ok(&["scan", "Game"]);
    }
    assert_eq!(computer.ok(&["check", "Game"])["files"], 600);
}

/// Stops an update of `game` by `patch` in the middle, as a crash would.
fn crash(computer: &Computer, patch: &std::path::Path, game: &std::path::Path) {
    let t = TestEngine::with(|config| {
        config.data_dir = computer.data.clone();
        config.cache_dir = computer.data.join("cache");
        config.background = false;
    });
    let source = UpdateSource::Patch { file: patch.to_owned(), folder: game.to_owned() };
    let JobOutcome::Preview(preview) = t.done(t.engine.preview_update(source).unwrap()) else { panic!("no preview") };
    t.crash_in(Phase::Installing);
    let request = InstallRequest { preview: preview.id, keep_previous: true, conflicts: ConflictChoice::Stop };
    let state = t.finish(t.engine.install(request).unwrap());
    assert!(matches!(state, JobState::Failed(_)), "{state:?}");
    t.engine.close();
}

#[test]
fn an_interrupted_update_is_finished_or_undone() {
    let temp = tempfile::tempdir().unwrap();
    let computer = Computer::new(temp.path().join("data"));
    let (game, next) = (temp.path().join("Game"), temp.path().join("Next"));
    folder(&game, &old_version());
    folder(&next, &new_version());
    computer.ok(&["add", text(&game), "--name", "Game"]);
    let patch = temp.path().join("next.udmpatch");
    computer.ok(&["patch", "create", "--new", text(&next), "--old", text(&game), "-o", text(&patch)]);

    for (choice, expected) in [("--restore", old_version()), ("--continue", new_version())] {
        crash(&computer, &patch, &game);
        let state = computer.ok(&["list"]);
        assert_eq!(state["items"][0]["status"], "needsRecovery");
        computer.expect(8, &["scan", "Game"]);
        let waiting = computer.ok(&["recover"]);
        let update = &waiting["interrupted"][0];
        assert_eq!((&update["item"], &update["canRestore"]), (&Value::from("Game"), &Value::Bool(true)));
        let id = update["id"].as_str().unwrap();
        computer.expect(6, &["recover", id]);
        computer.expect(3, &["recover", "00000000-0000-0000-0000-000000000000", choice]);
        computer.ok(&["recover", id, choice]);
        assert_folder(&game, &expected);
        assert_eq!(computer.ok(&["list"])["items"][0]["status"], "ready");
        assert_eq!(computer.ok(&["recover"])["interrupted"].as_array().unwrap().len(), 0);
    }
    assert_eq!(fs::read_dir(game.join(".udm").join("tx")).unwrap().count(), 0, "nothing is left of the updates");
}
