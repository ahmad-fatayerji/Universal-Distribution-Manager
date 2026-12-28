//! The built program on data folders of its own. Nothing here touches the real
//! app data, the credential store or the network.
#![allow(dead_code)] // Each test program uses a part of it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use udm_core::testkit::{Tree, random_bytes};

pub struct Run {
    pub code: i32,
    /// What `--json` printed, `null` if nothing.
    pub json: Value,
    pub stderr: String,
}

/// One installation of the app: its own data folder.
pub struct Computer {
    pub data: PathBuf,
}

impl Computer {
    pub fn new(data: PathBuf) -> Self {
        Self { data }
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_udm-cli"));
        // A device identity in memory: tests never touch the credential store.
        command.arg("--ephemeral-identity").arg("--data").arg(&self.data);
        command
    }

    pub fn run(&self, args: &[&str]) -> Run {
        let output = self.command().arg("--json").args(args).output().unwrap();
        Run {
            code: output.status.code().expect("it ended by itself"),
            json: serde_json::from_slice(&output.stdout).unwrap_or(Value::Null),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    #[track_caller]
    pub fn expect(&self, code: i32, args: &[&str]) -> Value {
        let run = self.run(args);
        assert_eq!(run.code, code, "{args:?}: {}\n{:#}", run.stderr, run.json);
        run.json
    }

    #[track_caller]
    pub fn ok(&self, args: &[&str]) -> Value {
        self.expect(0, args)
    }
}

pub fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[track_caller]
pub fn assert_folder(folder: &Path, expected: &Tree) {
    let found = Tree::read_from(folder);
    assert_eq!(found.0.keys().collect::<Vec<_>>(), expected.0.keys().collect::<Vec<_>>());
    for (path, bytes) in &expected.0 {
        assert!(found.0[path] == *bytes, "{path} has other content");
    }
}

pub fn old_version() -> Tree {
    Tree::new()
        .file("app.exe", random_bytes(1, 40_000))
        .file("data/level1.pak", random_bytes(2, 200_000))
        .file("data/old.cfg", "quality=low")
}

pub fn new_version() -> Tree {
    let mut level = random_bytes(2, 200_000);
    level[1000..1200].copy_from_slice(&random_bytes(3, 200));
    Tree::new()
        .file("app.exe", random_bytes(4, 40_000))
        .file("data/level1.pak", level)
        .file("data/level2.pak", random_bytes(5, 50_000))
}

pub fn folder(path: &Path, tree: &Tree) {
    fs::create_dir_all(path).unwrap();
    tree.write_to(path);
}
