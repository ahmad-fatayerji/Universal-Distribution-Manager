//! Moving the folder for kept versions when the setting changes.
//!
//! The chunk store records its own folder in the database, in one transaction
//! at the end of a move. That record is what counts. The setting follows it: it
//! changes only after success, and if the app dies in between, [`follow_store`]
//! corrects it at the next start.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use udm_api::{Event, JobKind, JobOutcome, Settings};
use udm_core::{Error, ErrorKind, JobId, Phase, Result};
use udm_storage::ChunkStore;

use crate::Inner;
use crate::items::{self, paths};
use crate::jobs::{self, JobSpec, Step};

/// The folder that the kept versions are on their way to.
#[derive(Default)]
pub(super) struct Destination(Arc<Mutex<Option<PathBuf>>>);

/// Clears the destination when the move has ended, however it ended.
struct Moving(Arc<Mutex<Option<PathBuf>>>);

impl Drop for Moving {
    fn drop(&mut self) {
        *self.0.lock() = None;
    }
}

/// The folders that hold kept versions, or are about to: none of them can be
/// tracked.
pub(crate) fn history_folders(engine: &Inner) -> Result<Vec<PathBuf>> {
    let chosen = engine.settings()?.history_folder;
    Ok(chosen.into_iter().chain(engine.keeping.destination.0.lock().clone()).collect())
}

fn folder_of(engine: &Inner, setting: Option<&PathBuf>) -> PathBuf {
    setting.cloned().unwrap_or_else(|| engine.config.default_history_dir())
}

/// Whether a running move already goes to where this setting says.
pub(crate) fn is_moving_to(engine: &Inner, setting: Option<&PathBuf>) -> bool {
    engine.keeping.destination.0.lock().as_ref() == Some(&folder_of(engine, setting))
}

/// [`ErrorKind::NotPossible`] for a folder that cannot hold kept versions.
fn check_folder(engine: &Inner, folder: &Path) -> Result<()> {
    let refuse = |why: &str| Err(Error::new(ErrorKind::NotPossible, format!("{}: {why}", folder.display())));
    if !folder.is_absolute() {
        return refuse("choose a full folder path");
    }
    if folder.is_file() {
        return refuse("this is a file");
    }
    let wanted = paths::key(folder);
    // The app's other data is deleted, replaced and listed by other rules.
    let own = [engine.config.data_dir.clone(), engine.config.cache_dir.clone()];
    let own = if wanted == paths::key(&engine.config.default_history_dir()) { &[][..] } else { &own };
    paths::check_allowed(folder, false, own)?;
    for item in items::records(engine)? {
        if paths::key(&item.path()).overlaps(&wanted) {
            return refuse("this overlaps a folder of the library");
        }
    }
    Ok(())
}

fn save_folder(engine: &Inner, folder: Option<PathBuf>) -> Result<()> {
    engine.db.batch(|| {
        let mut settings: Settings = engine.settings()?;
        settings.history_folder = folder;
        engine.db.save_settings(&settings)
    })?;
    engine.emit(Event::SettingsChanged);
    Ok(())
}

/// The folder of the store if it was deleted, as opposed to lying on a drive
/// that is not connected.
fn deleted_folder(engine: &Inner) -> Result<Option<PathBuf>> {
    let folder = ChunkStore::remembered_folder(&engine.db)?;
    Ok(folder.filter(|folder| !folder.exists() && folder.parent().is_some_and(Path::is_dir)))
}

/// Starts the job that moves everything kept to `wanted` (`None`: the default
/// place) and then records it in the settings. If the folder was deleted, there
/// is nothing to move, and an empty store is begun in the new place instead.
pub(crate) fn move_history(engine: &Arc<Inner>, wanted: Option<PathBuf>) -> Result<JobId> {
    let target = folder_of(engine, wanted.as_ref());
    let moving = {
        let mut destination = engine.keeping.destination.0.lock();
        if destination.is_some() {
            return Err(Error::new(ErrorKind::Busy, "the kept versions are being moved already"));
        }
        *destination = Some(target.clone());
        Moving(engine.keeping.destination.0.clone())
    };
    // From now on nobody can add that folder to the library.
    if let Some(folder) = &wanted {
        check_folder(engine, folder)?;
    }
    let spec = JobSpec::new(JobKind::CleanUp, "Moving kept versions").folder(&target);
    let spec = spec.retry({
        let wanted = wanted.clone();
        move |engine| move_history(engine, wanted.clone())
    });
    Ok(jobs::start(engine, spec, move |engine, job| {
        let _moving = moving;
        let _disk = job.disk()?;
        job.plan(vec![Step::one(1.0, Phase::Verifying)]);
        match engine.store() {
            Ok(store) => store.move_to(&target, &job.ctx)?,
            Err(error) => match deleted_folder(engine)? {
                Some(_) => engine.start_store_over(&target)?,
                None => return Err(error),
            },
        }
        save_folder(engine, wanted)?;
        engine.emit(Event::StorageChanged);
        Ok(JobOutcome::Done)
    }))
}

/// Makes the setting name the folder the store really is in. They differ if the
/// app died at the end of a move.
pub(super) fn follow_store(engine: &Inner) -> Result<()> {
    let Some(actual) = ChunkStore::remembered_folder(&engine.db)? else { return Ok(()) };
    let actual_key = paths::key(&actual);
    if paths::key(&folder_of(engine, engine.settings()?.history_folder.as_ref())) == actual_key {
        return Ok(());
    }
    let is_default = actual_key == paths::key(&engine.config.default_history_dir());
    save_folder(engine, (!is_default).then_some(actual))
}
