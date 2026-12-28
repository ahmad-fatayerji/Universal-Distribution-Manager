//! The one place that decides which engine the app talks to, and where it keeps
//! its data.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use udm_api::{Backend, Error, ErrorKind, Result};

use crate::cli::{Cli, DemoState};
use crate::demo::DemoBackend;

pub struct Engine {
    pub backend: Arc<dyn Backend>,
    /// An invented world. The title bar says so, or people would take it for
    /// their own folders.
    pub is_sample: bool,
}

/// What an attempt to start led to.
pub enum Opened {
    Ready(Engine),
    /// Another instance took the file over; this one can end.
    HandedOver,
}

/// Tries to open the app's data, as often as it is asked. Runs in the background.
pub type Opener = Arc<dyn Fn() -> Result<Opened> + Send + Sync>;

/// Where this user's data of the app lives, the engine's `data_dir`. One instance
/// runs per data folder.
pub fn data_folder() -> Result<PathBuf> {
    let missing = || Error::new(ErrorKind::NotFound, "Windows does not say where apps keep their data (APPDATA)");
    std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("UDM")).ok_or_else(missing)
}

/// The real engine is not wired up yet, so a normal start uses sample data like
/// `--demo`. Whoever adds it returns it here unless `cli.demo` is set; it opens
/// [`data_folder`] and reports why it cannot.
pub fn create(cli: &Cli) -> Result<Engine> {
    // `--demo-state unopened`: refused once, so that the start-up screen and its
    // retry can be seen.
    static REFUSED: AtomicBool = AtomicBool::new(false);
    if cli.demo_state == DemoState::Unopened && !REFUSED.swap(true, Ordering::Relaxed) {
        return Err(Error::new(ErrorKind::Database, "sample failure asked for with --demo-state unopened"));
    }
    Ok(Engine { backend: Arc::new(DemoBackend::live(cli.demo_state)), is_sample: true })
}

/// Where `--item`, `--tab` and `--dialog` look things up when the app's own
/// backend cannot answer, because it was asked to show loading or errors. The
/// sample world has the same ids every time.
pub fn directory(cli: &Cli) -> Option<Arc<dyn Backend>> {
    matches!(cli.demo_state, DemoState::Loading | DemoState::Error)
        .then(|| Arc::new(DemoBackend::manual(DemoState::Full)) as Arc<dyn Backend>)
}
