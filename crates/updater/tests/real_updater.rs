//! Runs the real updater program against a real, running application.
//!
//! The updater accepts only releases signed by the key it was built with, so
//! these tests need a build that trusts the test key:
//!
//! ```text
//! UDM_RELEASE_PUBLIC_KEY=8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c \
//!     cargo test -p udm-updater --test real_updater -- --ignored
//! ```
//!
//! The application is a copy of this test program. Started as `udm.exe` it runs
//! the one test that is not ignored, [`acts_as_the_application`].

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ed25519_dalek::SigningKey;
use semver::Version;
use udm_updater::*;

/// In the folder of the application: its version, or `crash`.
const VERSION_FILE: &str = "version.txt";
/// Beside that folder: one line per start.
const STARTS: &str = "starts.txt";

#[test]
fn acts_as_the_application() {
    let program = std::env::current_exe().unwrap();
    if program.file_name().is_none_or(|name| name != APP_EXE) {
        return;
    }
    let install = program.parent().unwrap();
    let version = fs::read_to_string(install.join(VERSION_FILE)).unwrap();
    if version == "crash" {
        std::process::exit(3);
    }
    let startup = confirm_started(&Layout::new(install).unwrap(), &Version::parse(&version).unwrap()).unwrap();
    let mut log = OpenOptions::new().append(true).create(true).open(install.with_file_name(STARTS)).unwrap();
    writeln!(log, "{version} {startup:?} in {}", std::env::current_dir().unwrap().display()).unwrap();
    // Long enough for the updater to find the program still running.
    std::thread::sleep(Duration::from_secs(2));
}

struct Installation {
    base: tempfile::TempDir,
    install: PathBuf,
}

impl Installation {
    fn new() -> Self {
        let key = SigningKey::from_bytes(&[1; 32]);
        let public: String = key.verifying_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(option_env!("UDM_RELEASE_PUBLIC_KEY"), Some(public.as_str()), "see the top of this file");
        let base = tempfile::tempdir().unwrap();
        let install = base.path().join("UDM");
        write_release(&install, "0.1.0", b"");
        Self { base, install }
    }

    /// Stages a release the way [`Updater::download`] leaves it.
    fn stage(&self, version_file: &str) {
        let release = self.base.path().join("release");
        write_release(&release, version_file, b"new");
        let work = Layout::new(&self.install).unwrap().work().to_owned();
        let bundle = work.join("download/udm-0.2.0.udmapp");
        fs::create_dir_all(bundle.parent().unwrap()).unwrap();
        pack(&release, &bundle).unwrap();
        let version = Version::new(0, 2, 0);
        let manifest = ReleaseManifest::new(version, Channel::Stable, String::new(), digest_file(&bundle).unwrap());
        let (bytes, signature) = sign_manifest(&manifest, &SigningKey::from_bytes(&[1; 32])).unwrap();
        fs::write(work.join("release.json"), bytes).unwrap();
        fs::write(work.join("release.json.sig"), signature).unwrap();
    }

    /// Hands over exactly like the application does, while it is running.
    fn update(&self) -> bool {
        let mut running = std::process::Command::new(self.install.join(APP_EXE)).spawn().unwrap();
        self.wait_for_starts(1);
        let layout = Layout::new(&self.install).unwrap();
        let updater = Updater::new(ReleaseKeys::embedded(), UpdateSource::default(), layout, Version::new(0, 1, 0));
        let staged = StagedUpdate { version: Version::new(0, 2, 0), downgrade: false, artifact: PathBuf::new() };
        let succeeded = updater.handoff(&staged).unwrap().status().unwrap().success();
        running.wait().unwrap();
        succeeded
    }

    fn wait_for_starts(&self, count: usize) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let text = fs::read_to_string(self.base.path().join(STARTS)).unwrap_or_default();
            let lines: Vec<String> = text.lines().map(str::to_owned).collect();
            if lines.len() >= count {
                return lines;
            }
            assert!(Instant::now() < deadline, "only {lines:?}, updater: {}", self.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn log(&self) -> String {
        fs::read_to_string(self.base.path().join("UDM.update/updater.log")).unwrap_or_default()
    }

    /// Whether the installed programs are those of the new release.
    fn is_new(&self) -> bool {
        let new = |name: &str| fs::read(self.install.join(name)).unwrap().ends_with(b"new");
        assert_eq!(new(APP_EXE), new(UPDATER_EXE), "a mixture of two versions");
        new(APP_EXE)
    }
}

/// `mark` is appended to the programs, which run all the same.
fn write_release(folder: &Path, version_file: &str, mark: &[u8]) {
    fs::create_dir_all(folder).unwrap();
    let application = std::env::current_exe().unwrap();
    let updater = PathBuf::from(env!("CARGO_BIN_EXE_udm-updater"));
    for (source, name) in [(application, APP_EXE), (updater, UPDATER_EXE)] {
        let mut bytes = fs::read(source).unwrap();
        bytes.extend_from_slice(mark);
        fs::write(folder.join(name), bytes).unwrap();
    }
    fs::write(folder.join(VERSION_FILE), version_file).unwrap();
}

#[test]
#[ignore = "needs a build with UDM_RELEASE_PUBLIC_KEY set to the test key"]
fn a_running_application_is_updated_and_restarted() {
    let installation = Installation::new();
    installation.stage("0.2.0");
    assert!(installation.update(), "{}", installation.log());
    let starts = installation.wait_for_starts(2);
    // The updater starts it in its own folder; this test did not.
    assert!(starts[0].starts_with("0.1.0 Normal"), "{starts:?}");
    assert_eq!(starts[1], format!("0.2.0 Updated in {}", installation.install.display()));
    assert!(installation.is_new());
    assert!(installation.log().contains("Updated"), "{}", installation.log());
    assert!(!installation.base.path().join("UDM.update/journal.json").exists());
    assert!(!installation.base.path().join("UDM.update/backup").exists());
}

#[test]
#[ignore = "needs a build with UDM_RELEASE_PUBLIC_KEY set to the test key"]
fn a_version_that_crashes_is_undone_and_the_old_one_restarted() {
    let installation = Installation::new();
    installation.stage("crash");
    assert!(installation.update(), "{}", installation.log());
    let starts = installation.wait_for_starts(2);
    assert!(starts[1].starts_with("0.1.0 RolledBack"), "{starts:?}");
    assert!(!installation.is_new());
    assert!(installation.log().contains("Restored"), "{}", installation.log());
}
