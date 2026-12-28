//! Setup and uninstall without a window, and what their exit codes mean.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use semver::Version;
use udm_core::{Error, ErrorKind, OpContext, Result};

use crate::entries::{State, current_choices, detect};
use crate::install::{install, programs_in_use, still_open};
use crate::places::Places;
use crate::remove::{is_installed_at, uninstall};
use crate::{APP, package};

const POLL: Duration = Duration::from_millis(300);

/// The exit code of a silent run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Done = 0,
    /// It did not work; nothing was changed.
    Failed = 1,
    /// UDM was open and did not close in time.
    StillOpen = 2,
    /// A newer version is installed; it was left alone.
    Newer = 3,
    /// The setup file is damaged.
    Damaged = 4,
    /// The folder cannot take UDM, or holds no installation to remove.
    BadFolder = 5,
}

impl Exit {
    fn of(error: &Error) -> Self {
        tracing::error!(%error, "setup did not finish");
        eprintln!("{error}");
        match error.kind() {
            ErrorKind::FileInUse => Self::StillOpen,
            ErrorKind::Corrupted | ErrorKind::Unsupported | ErrorKind::LimitExceeded => Self::Damaged,
            ErrorKind::NotPossible | ErrorKind::NotFound => Self::BadFolder,
            _ => Self::Failed,
        }
    }

    fn from(result: Result<()>) -> Self {
        match result {
            Ok(()) => Self::Done,
            Err(error) => Self::of(&error),
        }
    }
}

/// Waits, for at most `patience`, until no program of the installation is open.
/// Nothing is ended by force.
fn wait_until_free(folder: &Path, patience: Duration, ctx: &OpContext) -> Result<()> {
    let until = Instant::now() + patience;
    loop {
        ctx.check()?;
        if !programs_in_use(folder) {
            return Ok(());
        }
        if Instant::now() >= until {
            return Err(still_open());
        }
        thread::sleep(POLL.min(patience));
    }
}

/// Installs or updates from the setup file `file`, keeping what was chosen
/// before. A newer installation is not replaced.
pub fn silent_install(places: &Places, file: &Path, version: &Version, patience: Duration, ctx: &OpContext) -> Exit {
    let package = match package::inspect(file) {
        Ok(Some(package)) => package,
        Ok(None) => return Exit::Damaged,
        Err(error) => return Exit::of(&error),
    };
    let found = detect(places, version);
    if found.state == State::Newer {
        return Exit::Newer;
    }
    let choices = current_choices(places, &found.folder);
    let done =
        wait_until_free(&found.folder, patience, ctx).and_then(|()| install(places, &package, version, &choices, ctx));
    Exit::from(done)
}

/// Removes the installation in `folder` and keeps the data.
pub fn silent_uninstall(places: &Places, folder: &Path, patience: Duration, ctx: &OpContext) -> Exit {
    if !is_installed_at(places, folder) && !folder.join(APP).is_file() {
        return Exit::BadFolder;
    }
    Exit::from(wait_until_free(folder, patience, ctx).and_then(|()| uninstall(places, folder, false, ctx)))
}

/// Starts the installed app. A build for tests starts nothing: the app would use
/// this computer's data.
pub fn launch(folder: &Path) -> Result<()> {
    let app = folder.join(APP);
    if cfg!(any(test, feature = "test-places")) {
        tracing::info!(app = %app.display(), "a build for tests does not start the app");
        return Ok(());
    }
    std::process::Command::new(&app).current_dir(folder).spawn().map_err(Error::io("could not start", &app))?;
    Ok(())
}
