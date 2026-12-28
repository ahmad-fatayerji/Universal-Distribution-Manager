//! Setup and uninstall without a window, and what their exit codes mean.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use semver::Version;
use udm_core::{Error, ErrorKind, OpContext, Result};

use crate::entries::{current_choices, detect};
use crate::install::{Order, install};
use crate::places::Places;
use crate::remove::uninstall;
use crate::{APP, package};

const POLL: Duration = Duration::from_millis(300);

/// The exit code of a silent run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Done = 0,
    /// It did not work.
    Failed = 1,
    /// UDM, its updater or another setup was at work and did not end in time.
    StillOpen = 2,
    /// A newer version is installed; it was left alone.
    Newer = 3,
    /// The setup file is damaged.
    Damaged = 4,
    /// The folder cannot take UDM, or holds no installation to remove.
    BadFolder = 5,
    /// It did not work, and not everything could be put back.
    Incomplete = 6,
}

impl Exit {
    pub fn of(error: &Error) -> Self {
        match error.kind() {
            ErrorKind::Busy => Self::StillOpen,
            ErrorKind::Conflict => Self::Newer,
            ErrorKind::Corrupted | ErrorKind::Unsupported | ErrorKind::LimitExceeded => Self::Damaged,
            ErrorKind::NotPossible | ErrorKind::NotFound => Self::BadFolder,
            ErrorKind::RecoveryRequired => Self::Incomplete,
            _ => Self::Failed,
        }
    }
}

/// Does the work as soon as nothing stands in its way any more, for which it
/// waits at most `patience`. Nothing is ended by force.
fn once_free(patience: Duration, work: impl Fn() -> Result<()>) -> Exit {
    let until = Instant::now() + patience;
    loop {
        match work() {
            Ok(()) => return Exit::Done,
            Err(error) if error.kind() == ErrorKind::Busy && Instant::now() < until => thread::sleep(POLL),
            Err(error) => {
                eprintln!("{error}");
                return Exit::of(&error);
            }
        }
    }
}

/// Installs or updates from the setup file `file`, keeping what was chosen
/// before. A newer installation is not replaced.
pub fn silent_install(places: &Places, file: &Path, version: &Version, patience: Duration, ctx: &OpContext) -> Exit {
    let package = match package::inspect(file) {
        Ok(Some(package)) => package,
        Ok(None) => return Exit::Damaged,
        Err(error) => {
            eprintln!("{error}");
            return Exit::of(&error);
        }
    };
    once_free(patience, || {
        let choices = current_choices(places, &detect(places, version).folder);
        install(&Order { places, package: &package, version, choices: &choices, not_before: None }, ctx)
    })
}

/// Removes the installation in `folder`, and UDM's own data only when `data`
/// says so.
pub fn silent_uninstall(places: &Places, folder: &Path, data: bool, patience: Duration, ctx: &OpContext) -> Exit {
    once_free(patience, || uninstall(places, folder, data, ctx))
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
