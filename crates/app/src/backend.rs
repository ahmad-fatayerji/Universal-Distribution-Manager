//! The one place that decides which engine the app talks to, and where it keeps
//! its data.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError};

use udm_api::{Backend, Error, ErrorKind, Result};
use udm_engine::{AppStart, EngineConfig};

use crate::cli::{Cli, DATA_VARIABLE, DemoState};
use crate::demo::DemoBackend;

/// What the app works with once it has started.
pub struct Data {
    pub backend: Arc<dyn Backend>,
    /// An invented world. The title bar says so, or people would take it for
    /// their own folders.
    pub is_sample: bool,
    /// The real engine's start and end; `None` for sample data.
    pub lifecycle: Option<Arc<Lifecycle>>,
}

/// What an attempt to start led to.
pub enum Opened {
    Ready(Data),
    /// Another instance took the file over; this one can end.
    HandedOver,
}

/// Tries to open the app's data, as often as it is asked. Runs in the background.
pub type Opener = Arc<dyn Fn() -> Result<Opened> + Send + Sync>;

/// What the app owes the engine at its start and end, which is more than the
/// [`Backend`] the views see. Every call may take a while.
pub struct Lifecycle {
    engine: Arc<udm_engine::Engine>,
    /// The folder given with `--data`.
    data: Option<PathBuf>,
    closing: Once,
    /// Finishes an update of the app that was cut short.
    repair: Mutex<Option<Command>>,
}

impl Lifecycle {
    pub fn new(engine: Arc<udm_engine::Engine>, data: Option<PathBuf>) -> Self {
        Self { engine, data, closing: Once::new(), repair: Mutex::default() }
    }

    /// Ends every task at a safe point. Whoever calls while another call is
    /// closing waits for it, so that nobody goes on before it is done.
    pub fn close(&self) {
        self.closing.call_once(|| self.engine.close());
    }

    /// Tells the updater that this version works; see [`AppStart`].
    pub fn confirm_started(&self) -> Result<AppStart> {
        self.engine.confirm_started()
    }

    /// `updater` runs as soon as this program has ended.
    pub fn repair_at_end(&self, updater: Command) {
        *self.repair.lock().unwrap_or_else(PoisonError::into_inner) = Some(updater);
    }

    /// After [`Self::close`]: what takes over once this program has ended. One at
    /// most, as two updaters would work on the same files: an update that was cut
    /// short is finished before another one is installed.
    pub fn successor(&self) -> Option<Command> {
        let repair = self.repair.lock().unwrap_or_else(PoisonError::into_inner).take();
        let mut updater = repair.or_else(|| self.engine.app_handoff())?;
        // It starts the app again without arguments, and that has to open the same
        // data as before.
        if let Some(folder) = &self.data {
            updater.env(DATA_VARIABLE, folder);
        }
        Some(updater)
    }
}

/// The folder of one's own choice, or where this user's data of the app lives.
/// One instance runs per data folder.
pub fn data_folder(cli: &Cli) -> Result<PathBuf> {
    if let Some(folder) = &cli.data {
        return Ok(folder.clone());
    }
    let missing = || Error::new(ErrorKind::NotFound, "Windows does not say where apps keep their data (APPDATA)");
    std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("UDM")).ok_or_else(missing)
}

fn config(cli: &Cli) -> Result<EngineConfig> {
    match &cli.data {
        Some(folder) => EngineConfig::in_folder(folder),
        None => EngineConfig::standard(),
    }
}

/// Opens what was asked for. May take a while.
pub fn create(cli: &Cli) -> Result<Data> {
    if cli.demo {
        return sample(cli);
    }
    let config = config(cli)?;
    // The app works without a log; what keeps it from having one is usually
    // what keeps the engine from opening, and that is reported.
    if let Err(error) = udm_engine::start_logging(&config) {
        eprintln!("no log: {error}");
    }
    open(config, cli.data.clone())
}

/// `data` is the folder given with `--data`.
pub(crate) fn open(config: EngineConfig, data: Option<PathBuf>) -> Result<Data> {
    let engine = udm_engine::Engine::open(config).inspect_err(|error| tracing::error!(%error, "could not start"))?;
    let lifecycle = Arc::new(Lifecycle::new(engine.clone(), data));
    Ok(Data { backend: engine, is_sample: false, lifecycle: Some(lifecycle) })
}

fn sample(cli: &Cli) -> Result<Data> {
    // `--demo-state unopened`: refused once, so that the start-up screen and its
    // retry can be seen.
    static REFUSED: AtomicBool = AtomicBool::new(false);
    if cli.demo_state == DemoState::Unopened && !REFUSED.swap(true, Ordering::Relaxed) {
        return Err(Error::new(ErrorKind::Database, "sample failure asked for with --demo-state unopened"));
    }
    Ok(Data { backend: Arc::new(DemoBackend::live(cli.demo_state)), is_sample: true, lifecycle: None })
}

/// Where `--item`, `--tab` and `--dialog` look things up when the app's own
/// backend cannot answer, because it was asked to show loading or errors. The
/// sample world has the same ids every time.
pub fn directory(cli: &Cli) -> Option<Arc<dyn Backend>> {
    (cli.demo && matches!(cli.demo_state, DemoState::Loading | DemoState::Error))
        .then(|| Arc::new(DemoBackend::manual(DemoState::Full)) as Arc<dyn Backend>)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use udm_api::{Backend as _, Channel, Settings};
    use udm_engine::testing::TestEngine;

    use super::Lifecycle;
    use crate::cli::DATA_VARIABLE;

    /// An installation with an update that waits for the app to close.
    fn with_waiting_update() -> TestEngine {
        let t = TestEngine::with(|config| {
            config.background = false;
            let install = config.data_dir.with_file_name("Programs").join("UDM");
            std::fs::create_dir_all(&install).expect("created");
            std::fs::write(install.join("udm-updater.exe"), "updater").expect("written");
            config.app_update.install_dir = Some(install);
            // A point on the curve; nothing is verified with it here.
            config.app_update.release_keys = Some(format!("58{}", "66".repeat(31)));
        });
        // What an early version looks for by itself is another channel.
        let finished = Settings { app_channel: Some(Channel::Stable), ..t.engine.settings().expect("settings") };
        t.engine.save_settings(finished).expect("saved");
        let artifact = t.temp.path().join("next.udmapp");
        std::fs::write(&artifact, "bundle").expect("written");
        let release = r#"{"version": "99.0.0", "notes": "", "bytes": 6, "channel": "Stable"}"#;
        let record = format!(
            r#"{{"last_checked": null, "offered": null, "staged":
                {{"release": {release}, "downgrade": false, "artifact": {artifact:?}, "requested": true}}}}"#
        );
        std::fs::write(t.config.data_dir.join("app-update.json"), record).expect("written");
        t
    }

    fn data_of(command: &Command) -> Option<&Path> {
        command.get_envs().find(|(name, _)| *name == DATA_VARIABLE)?.1.map(Path::new)
    }

    #[test]
    fn the_app_comes_back_with_the_data_it_was_started_with() {
        let t = with_waiting_update();
        let folder = t.config.data_dir.clone();
        let lifecycle = Lifecycle::new(t.engine.clone(), Some(folder.clone()));
        lifecycle.close();
        let updater = lifecycle.successor().expect("an update is waiting");
        assert_eq!(updater.get_args().next().expect("an action"), "apply");
        assert_eq!(data_of(&updater), Some(folder.as_path()));
        // This user's own data needs no word.
        let updater = Lifecycle::new(t.engine.clone(), None).successor().expect("an update is waiting");
        assert_eq!(data_of(&updater), None);
    }

    #[test]
    fn a_repair_of_the_app_goes_before_the_next_update_and_never_beside_it() {
        let t = with_waiting_update();
        let lifecycle = Lifecycle::new(t.engine.clone(), None);
        lifecycle.repair_at_end(Command::new("repair"));
        lifecycle.close();
        let updater = lifecycle.successor().expect("the repair");
        assert_eq!(updater.get_program(), "repair");
    }
}
