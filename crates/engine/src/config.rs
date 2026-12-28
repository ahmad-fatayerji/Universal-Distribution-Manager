//! Where the engine keeps its things, the single-instance lock, and opening the
//! database, the scan cache and the chunk store.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use udm_core::{Error, ErrorKind, Result};
use udm_integrations::WatchConfig;
use udm_manifest::SqliteScanCache;
use udm_sharing::{CredentialStore, KeyStore};
use udm_storage::{ChunkStore, Database};

/// Everything that differs between the installed app, the command line and a
/// test.
#[derive(Clone)]
pub struct EngineConfig {
    /// The database and what cannot be recreated.
    pub data_dir: PathBuf,
    /// The scan cache, kept versions (unless the settings name another
    /// folder), logs and downloaded app updates.
    pub cache_dir: PathBuf,
    /// Where this device's secret key is kept.
    pub keys: Arc<dyn KeyStore>,
    /// Replaces the network settings derived from the app's settings. Tests
    /// use this to stay on loopback without relays or discovery.
    pub network: Option<udm_network::Settings>,
    pub watch: WatchConfig,
    /// Watch folders, compare them after start and stay in contact with others.
    /// The command line turns this off for commands that end by themselves;
    /// networking then starts only when a command needs it.
    pub background: bool,
    /// Behaves like a version of the app from before offers: it neither says nor
    /// understands anything about them. For tests.
    pub without_offers: bool,
    /// Look for games in this Steam folder instead of the installed Steam.
    pub steam_dir: Option<PathBuf>,
    pub app_update: AppUpdateConfig,
}

/// Overrides for the self-updater; `None` means what this build was made with.
#[derive(Debug, Clone, Default)]
pub struct AppUpdateConfig {
    pub install_dir: Option<PathBuf>,
    /// Release public keys in the form `ReleaseKeys::parse` reads.
    pub release_keys: Option<String>,
    pub source: Option<String>,
}

impl EngineConfig {
    pub fn new(data_dir: PathBuf, cache_dir: PathBuf, keys: Arc<dyn KeyStore>) -> Self {
        Self {
            data_dir,
            cache_dir,
            keys,
            network: None,
            watch: WatchConfig::default(),
            background: true,
            without_offers: false,
            steam_dir: None,
            app_update: AppUpdateConfig::default(),
        }
    }

    /// `%APPDATA%\UDM`, `%LOCALAPPDATA%\UDM` and the Windows credential store.
    pub fn standard() -> Result<Self> {
        let base = directories::BaseDirs::new()
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "Windows did not say where app data belongs"))?;
        let keys = Arc::new(CredentialStore::new("UDM", "device identity"));
        Ok(Self::new(base.data_dir().join("UDM"), base.data_local_dir().join("UDM"), keys))
    }

    /// Everything in one folder of the user's choice, apart from the installed
    /// app. The device key stays in the Windows credential store, under a name
    /// made of the folder's path: two folders never share an identity, because
    /// others could not tell their owners apart.
    pub fn in_folder(folder: &Path) -> Result<Self> {
        let folder = std::path::absolute(folder).map_err(Error::io("could not find", folder))?;
        let name = format!("device identity of {}", folder.display().to_string().to_lowercase());
        let keys = Arc::new(CredentialStore::new("UDM", name));
        Ok(Self::new(folder.clone(), folder.join("cache"), keys))
    }

    pub(crate) fn database_path(&self) -> PathBuf {
        self.data_dir.join("udm.db")
    }

    /// What is remembered about each folder, see `items::notes`.
    pub(crate) fn notes_dir(&self) -> PathBuf {
        self.data_dir.join("folders")
    }

    pub(crate) fn log_dir(&self) -> PathBuf {
        self.cache_dir.join("logs")
    }

    pub(crate) fn cache_path(&self) -> PathBuf {
        self.cache_dir.join("scan-cache.db")
    }

    pub(crate) fn default_history_dir(&self) -> PathBuf {
        self.cache_dir.join("history")
    }
}

/// Held for as long as the engine is open: two of them would overwrite each
/// other's state and, on first use, create two device identities.
pub(crate) fn lock_instance(data_dir: &Path) -> Result<File> {
    fs::create_dir_all(data_dir).map_err(Error::io("could not create folder", data_dir))?;
    let path = data_dir.join("udm.lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(Error::io("could not open", &path))?;
    file.try_lock().map_err(|_| Error::new(ErrorKind::Busy, "the app is already running"))?;
    Ok(file)
}

/// A missing or damaged cache only costs time, so it never stops the app.
pub(crate) fn open_cache(config: &EngineConfig) -> Option<SqliteScanCache> {
    let opened = fs::create_dir_all(&config.cache_dir)
        .map_err(Error::io("could not create folder", &config.cache_dir))
        .and_then(|()| SqliteScanCache::open(&config.cache_path()));
    opened.map_err(|error| tracing::warn!(%error, "working without the scan cache")).ok()
}

/// The chunk store, opened when first needed and again after a failure, so
/// that an unplugged drive with the kept versions does not stop anything else.
#[derive(Default)]
pub(crate) struct Store(Mutex<StoreState>);

#[derive(Default)]
enum StoreState {
    #[default]
    Unopened,
    Open(Arc<ChunkStore>),
    Closed,
}

impl Store {
    /// The lock is held while the folder is opened, which happens once: two
    /// openers would fight over the folder's own lock.
    pub(crate) fn get(&self, folder: &Path, database: &Database) -> Result<Arc<ChunkStore>> {
        let mut state = self.0.lock();
        match &*state {
            StoreState::Open(store) => Ok(store.clone()),
            StoreState::Closed => Err(Error::Cancelled),
            StoreState::Unopened => {
                let store = Arc::new(ChunkStore::open(folder, database)?);
                *state = StoreState::Open(store.clone());
                Ok(store)
            }
        }
    }

    /// Replaces a store whose folder is gone for good by an empty one, see
    /// [`ChunkStore::start_over`]. Emit `StorageChanged` afterwards.
    pub(crate) fn start_over(&self, folder: &Path, database: &Database) -> Result<()> {
        let mut state = self.0.lock();
        if matches!(*state, StoreState::Closed) {
            return Err(Error::Cancelled);
        }
        *state = StoreState::Open(Arc::new(ChunkStore::start_over(folder, database)?));
        Ok(())
    }

    /// Releases the folder, so that another engine can open it.
    pub(crate) fn close(&self) {
        *self.0.lock() = StoreState::Closed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_of_its_own_holds_everything() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Portable");
        // Does not look at the credential store: nothing needs a key yet.
        let mut config = EngineConfig::in_folder(&folder).unwrap();
        config.background = false;
        let engine = crate::Engine::open(config).unwrap();
        assert!(folder.join("udm.db").is_file() && folder.join("cache").is_dir());
        let Err(error) = lock_instance(&folder) else { panic!("it is in use") };
        assert_eq!(error.kind(), ErrorKind::Busy);
        engine.close();
        lock_instance(&folder).unwrap();
    }
}
