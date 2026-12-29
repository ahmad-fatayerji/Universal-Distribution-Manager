//! For tests of the engine: an engine on temporary folders with an in-memory
//! key store and no network outside this computer, and folders to add to it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use udm_api::{AddFolder, Backend, ItemStatus, JobOutcome, JobState, LibraryItem};
use udm_core::testkit::Tree;
use udm_core::{CollectionId, JobId, Phase};
use udm_integrations::WatchConfig;
use udm_sharing::{KeyStore, MemoryKeyStore};

#[cfg(test)]
use crate::Inner;
use crate::{Engine, EngineConfig};

/// Long enough for a loaded machine; a test that hangs must still end.
const PATIENCE: Duration = Duration::from_secs(180);

pub struct TestEngine {
    pub engine: Arc<Engine>,
    pub config: EngineConfig,
    /// Holds the app's data beside the folders of the test.
    pub temp: TempDir,
}

/// Waits until `ready` gives something.
#[track_caller]
pub fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The folder holds exactly these files and empty folders.
#[track_caller]
pub fn assert_folder(folder: &Path, expected: &Tree) {
    let found = Tree::read_from(folder);
    let names = |tree: &Tree| tree.0.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&found), names(expected));
    for (path, bytes) in &expected.0 {
        assert!(found.0[path] == *bytes, "{path} has other content");
    }
}

impl Default for TestEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TestEngine {
    /// Without watching, comparing after start and networking.
    pub fn new() -> Self {
        Self::with(|config| config.background = false)
    }

    /// Watches folders, with a short settle period.
    pub fn watching() -> Self {
        Self::with(|config| {
            config.watch = WatchConfig { settle: Duration::from_millis(200), poll: Duration::from_millis(100) };
        })
    }

    pub fn with(change: impl FnOnce(&mut EngineConfig)) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let keys: Arc<dyn KeyStore> = Arc::new(MemoryKeyStore::default());
        let mut config = EngineConfig::new(temp.path().join("data"), temp.path().join("cache"), keys);
        config.network = Some(udm_network::Settings {
            relays: udm_network::Relays::Disabled,
            public_discovery: false,
            bind: Some("127.0.0.1:0".parse().unwrap()),
            ..udm_network::Settings::default()
        });
        // An empty Steam folder, so that the computer's games stay unread.
        config.steam_dir = Some(temp.path().join("steam"));
        change(&mut config);
        let engine = Engine::open(config.clone()).unwrap();
        // Small blocks, so that small files have several.
        let settings = udm_api::Settings { block_kib: 4, ..udm_api::Settings::default() };
        engine.inner.db.save_settings(&settings).unwrap();
        Self { engine, config, temp }
    }

    /// Closes the engine and opens it again on the same data.
    pub fn reopen(&mut self) {
        self.engine.close();
        self.engine = Engine::open(self.config.clone()).unwrap();
    }

    /// The next job that reports progress in this phase stops dead there: no
    /// more of its code runs, not even to clean up. Then [`TestEngine::reopen`]
    /// to see what a crash leaves. The job itself ends as failed.
    pub fn crash_in(&self, phase: Phase) {
        *self.engine.inner.jobs.crash_in.lock() = Some(phase);
    }

    #[cfg(test)]
    pub(crate) fn inner(&self) -> &Arc<Inner> {
        &self.engine.inner
    }

    /// What safety copies take to be free on the drive with the kept versions.
    pub fn limit_copy_space(&self, free: Option<u64>) {
        *self.engine.inner.keeping.copies.free_space.lock() = free;
    }

    /// A path for a folder of the test, not yet existing.
    pub fn path(&self, name: &str) -> PathBuf {
        self.temp.path().join("folders").join(name)
    }

    pub fn folder(&self, name: &str, tree: &Tree) -> PathBuf {
        let folder = self.path(name);
        std::fs::create_dir_all(&folder).unwrap();
        tree.write_to(&folder);
        folder
    }

    /// The versions of an item, once each has been compared with what is here. A
    /// slow computer does that in the background, and shows no version as
    /// available before. Not for versions without a file list here.
    #[track_caller]
    pub fn compared(&self, item: CollectionId) -> Vec<udm_api::VersionInfo> {
        wait_for("the versions to be compared", || {
            let versions = self.engine.versions(item).unwrap();
            versions.iter().all(|version| version.download_bytes.is_some()).then_some(versions)
        })
    }

    /// The final state of a job.
    #[track_caller]
    pub fn finish(&self, job: JobId) -> JobState {
        wait_for("a job to finish", || {
            let jobs = self.engine.jobs().unwrap();
            jobs.into_iter().find(|j| j.id == job && !j.state.is_active()).map(|j| j.state)
        })
    }

    /// The outcome of a job that must succeed.
    #[track_caller]
    pub fn done(&self, job: JobId) -> JobOutcome {
        match self.finish(job) {
            JobState::Completed(outcome) => outcome,
            other => panic!("the job did not succeed: {other:?}"),
        }
    }

    /// Adds a folder or file and waits for its first scan.
    #[track_caller]
    pub fn add(&self, path: &Path) -> CollectionId {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let request = AddFolder { path: path.to_owned(), name, exclude: Vec::new() };
        let (id, job) = self.engine.add_folder(request).unwrap();
        self.done(job);
        id
    }

    #[track_caller]
    pub fn item(&self, id: CollectionId) -> LibraryItem {
        self.engine.library().unwrap().into_iter().find(|item| item.id == id).expect("the item is in the library")
    }

    #[track_caller]
    pub fn wait_status(&self, id: CollectionId, wanted: &ItemStatus) {
        wait_for(&format!("the status {wanted:?}"), || (self.item(id).status == *wanted).then_some(()));
    }
}
