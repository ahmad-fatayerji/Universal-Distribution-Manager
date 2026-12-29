//! Registering, finding, moving and forgetting folders.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use udm_api::{AddFolder, DiscoveredGame, Event, FolderSuggestion, JobId, JobKind, JobOutcome};
use udm_core::path::WORK_DIR;
use udm_core::scope::TrackedScope;
use udm_core::version::MAX_NAME_CHARS;
use udm_core::{ChunkingParams, CollectionId, Error, ErrorKind, InstallationId, Manifest, Phase, RelPath, Result};
use udm_integrations::{SteamApp, steam, suggest_name};
use udm_manifest::diff;
use udm_storage::{Collection, Installation};

use super::{
    ItemRecord, change_collection, content_changed, description_changed, find, needs_recovery, notes, observe, paths,
    records, retention_from_api, scan,
};
use crate::jobs::{self, JobSpec, Step, Task};
use crate::{Inner, keeping, now_unix, sharing, update};

/// Entries looked at to see which exclusions are worth suggesting.
const SUGGESTION_ENTRIES: usize = 20_000;

/// The trimmed name, if it can be shown.
pub(crate) fn valid_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        let message = format!("enter a name of at most {MAX_NAME_CHARS} characters");
        return Err(Error::new(ErrorKind::NotPossible, message));
    }
    Ok(name)
}

/// Folders the app writes to, which can therefore not be tracked.
fn own_folders(engine: &Inner) -> Result<Vec<PathBuf>> {
    let mut own = vec![engine.config.data_dir.clone(), engine.config.cache_dir.clone()];
    own.extend(keeping::history_folders(engine)?);
    Ok(own)
}

/// Where an item lies.
struct Place {
    root: PathBuf,
    /// Set when the item is a single file.
    file: Option<RelPath>,
}

impl Place {
    fn path(&self) -> PathBuf {
        self.file.as_ref().map_or_else(|| self.root.clone(), |file| file.to_native(&self.root))
    }
}

/// The library as it was when a place was looked at. Saved only while it still
/// is, so that two additions at the same time cannot overlap.
#[derive(PartialEq)]
struct Neighbours(Vec<(InstallationId, PathBuf, Option<RelPath>)>);

impl Neighbours {
    fn of(items: &[ItemRecord]) -> Self {
        let entry = |item: &ItemRecord| (item.installation.id, item.root().to_owned(), item.single_file().cloned());
        Self(items.iter().map(entry).collect())
    }
}

/// Finds a file or folder that may be registered, or to which the item
/// `ignoring` may move.
fn examine(engine: &Inner, path: &Path, ignoring: Option<CollectionId>, items: &[ItemRecord]) -> Result<Place> {
    let path = paths::absolute(path)?;
    let metadata = fs::metadata(&path).map_err(Error::io("could not open", &path))?;
    if !metadata.is_file() {
        let place = Place { root: path, file: None };
        check_free(engine, &place, ignoring, items)?;
        return Ok(place);
    }
    let name = path.file_name().zip(path.parent());
    let (name, parent) = name.ok_or_else(|| Error::new(ErrorKind::NotPossible, "this file cannot be tracked"))?;
    let place = Place { root: parent.to_owned(), file: Some(RelPath::from_native(Path::new(name))?) };
    check_free(engine, &place, ignoring, items)?;
    Ok(place)
}

/// [`ErrorKind::NotPossible`] for places that must not be tracked or already
/// belong to another item.
fn check_free(engine: &Inner, place: &Place, ignoring: Option<CollectionId>, items: &[ItemRecord]) -> Result<()> {
    let path = place.path();
    paths::check_allowed(&path, place.file.is_some(), &own_folders(engine)?)?;
    let wanted = paths::key(&path);
    let root = paths::key(&place.root);
    for other in items.iter().filter(|other| Some(other.id()) != ignoring) {
        let refuse = |what: &str| {
            let name = &other.collection.name;
            Err(Error::new(ErrorKind::NotPossible, format!("{what} \"{name}\", which is already in the library")))
        };
        let taken = paths::key(&other.path());
        if taken == wanted {
            return refuse("this is");
        }
        if taken.overlaps(&wanted) {
            return refuse("this overlaps");
        }
        // Updates keep their work files in the root, one update at a time.
        if paths::key(other.root()) == root {
            return refuse("another file of this folder belongs to");
        }
    }
    Ok(())
}

/// The absolute path of a folder that is not part of the library but may be
/// changed, for example by a patch.
pub(crate) fn check_outside(engine: &Inner, folder: &Path) -> Result<PathBuf> {
    let place = Place { root: paths::absolute(folder)?, file: None };
    check_free(engine, &place, None, &records(engine)?)?;
    Ok(place.root)
}

/// The block size new items are cut with.
pub(crate) fn chunking(engine: &Inner) -> Result<ChunkingParams> {
    let wanted = engine.settings()?.block_kib.checked_mul(1024).map(ChunkingParams::with_average);
    Ok(wanted.filter(|params| params.validate().is_ok()).unwrap_or_default())
}

fn steam_app(folder: &Path) -> Option<SteamApp> {
    steam::app_for_folder(folder)
}

/// What [`register`] adds.
pub(crate) struct Registration<'a> {
    /// The collection the folder is a copy of; `None` creates a new one.
    pub collection: Option<CollectionId>,
    pub name: &'a str,
    pub path: &'a Path,
    pub rules: Rules,
}

/// What is tracked, and how it is cut into blocks.
pub(crate) enum Rules {
    /// The folder or single file at the path, without the files that match, and
    /// with the block size of the settings.
    Own { exclude: Vec<String> },
    /// The rules and block size of a shared collection, so that equal folders
    /// have equal versions and equal blocks. The path is a folder, which may be
    /// missing: its first install creates it.
    Shared { scope: TrackedScope, chunking: ChunkingParams },
}

/// Adds a folder to the library without scanning it; follow with
/// [`scan::start`] if there is something in it. Watching starts here.
pub(crate) fn register(engine: &Inner, wanted: Registration) -> Result<ItemRecord> {
    let name = valid_name(wanted.name)?;
    loop {
        let items = records(engine)?;
        let (place, scope, chunking) = match &wanted.rules {
            Rules::Own { exclude } => {
                let place = examine(engine, wanted.path, wanted.collection, &items)?;
                let only = place.file.clone().map(|file| vec![file]);
                (place, TrackedScope { only, exclude: exclude.clone() }, chunking(engine)?)
            }
            Rules::Shared { scope, chunking } => {
                let place = Place { root: paths::absolute(wanted.path)?, file: None };
                if place.root.is_file() {
                    return Err(Error::new(ErrorKind::NotPossible, "choose a folder, not a file"));
                }
                check_free(engine, &place, wanted.collection, &items)?;
                chunking.validate()?;
                (place, scope.clone(), *chunking)
            }
        };
        scope.validate().map_err(|error| Error::new(ErrorKind::NotPossible, error.to_string()))?;
        let installation = Installation {
            id: InstallationId::new(),
            collection: wanted.collection.unwrap_or_else(CollectionId::new),
            origin: steam_app(&place.root).map(|_| "Steam".to_owned()),
            chunking,
            root: place.root,
            scope,
            base_build: None,
            active_profile: None,
            applied_build: None,
            given_build: None,
            last_scan: None,
            last_check: None,
        };
        let retention = retention_from_api(engine.settings()?.default_retention);
        let saved = engine.db.batch(|| {
            if Neighbours::of(&records(engine)?) != Neighbours::of(&items) {
                return Ok(None);
            }
            if !engine.db.installations_of(installation.collection)?.is_empty() {
                let message = "this item already has a folder on this device";
                return Err(Error::new(ErrorKind::NotPossible, message));
            }
            let collection = engine.db.collection(installation.collection)?.unwrap_or_else(|| Collection {
                id: installation.collection,
                name: name.to_owned(),
                retention,
                following: None,
                created: now_unix(),
            });
            engine.db.save_collection(&collection)?;
            engine.db.save_installation(&installation)?;
            Ok(Some(collection))
        })?;
        // Otherwise another item was added or moved meanwhile: look again.
        if let Some(collection) = saved {
            let item = ItemRecord { collection, installation };
            observe::watch(engine, &item);
            engine.emit(Event::LibraryChanged);
            return Ok(item);
        }
    }
}

pub(crate) fn add_folder(engine: &Arc<Inner>, request: AddFolder) -> Result<(CollectionId, JobId)> {
    let rules = Rules::Own { exclude: request.exclude };
    let item = register(engine, Registration { collection: None, name: &request.name, path: &request.path, rules })?;
    Ok((item.id(), scan::start(engine, &item)))
}

pub(crate) fn inspect_path(engine: &Inner, path: &Path) -> Result<FolderSuggestion> {
    let path = paths::absolute(path)?;
    let is_file = fs::metadata(&path).map_err(Error::io("could not open", &path))?.is_file();
    let folder = if is_file { path.parent().unwrap_or(&path) } else { &path };
    // For a single file the game around it says nothing about the file.
    let app = if is_file { None } else { steam_app(folder) };
    let wanted = paths::key(&path);
    let already_added = records(engine)?.iter().find(|item| paths::key(&item.path()) == wanted).map(ItemRecord::id);
    Ok(FolderSuggestion {
        is_empty: !is_file && holds_nothing(&path)?,
        name: app.as_ref().map_or_else(|| suggest_name(&path), |app| app.name.clone()),
        is_file,
        origin: app.map(|_| "Steam".to_owned()),
        already_added,
        suggested_exclusions: if is_file { Vec::new() } else { suggested_exclusions(&path)? },
        path,
    })
}

/// Whether there is nothing in the folder, apart from what this app keeps in a
/// folder that it manages.
fn holds_nothing(folder: &Path) -> Result<bool> {
    let failed = || Error::io("could not list", folder);
    for entry in fs::read_dir(folder).map_err(failed())? {
        if !entry.map_err(failed())?.file_name().eq_ignore_ascii_case(WORK_DIR) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The usual exclusions that match something in this folder. Only names are
/// looked at, and only so many of them.
fn suggested_exclusions(root: &Path) -> Result<Vec<String>> {
    let mut remaining = Vec::new();
    for pattern in TrackedScope::suggested_exclusions() {
        let matcher = TrackedScope { only: None, exclude: vec![pattern.clone()] }.compile()?;
        remaining.push((pattern, matcher));
    }
    let mut found = Vec::new();
    let mut seen = 0;
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        // What cannot be listed cannot be suggested.
        let Ok(entries) = fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > SUGGESTION_ENTRIES || remaining.is_empty() {
                return Ok(found);
            }
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(root) else { continue };
            let Ok(relative) = RelPath::from_native(relative) else { continue };
            remaining.retain(|(pattern, matcher)| {
                let matches = matcher.is_excluded(&relative);
                if matches {
                    found.push(pattern.clone());
                }
                !matches
            });
            // Links are reported as links here and are not entered.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(path);
            }
        }
    }
    Ok(found)
}

pub(crate) fn discover_games(engine: &Inner) -> Result<Vec<DiscoveredGame>> {
    let apps = match &engine.config.steam_dir {
        Some(folder) => steam::discover_in(folder),
        None => steam::discover(),
    };
    let added: Vec<_> = records(engine)?.iter().map(|item| paths::key(&item.path())).collect();
    Ok(apps
        .into_iter()
        .map(|app| DiscoveredGame {
            already_added: added.contains(&paths::key(&app.folder)),
            name: app.name,
            path: app.folder,
            launcher: "Steam".into(),
            launcher_version: app.build_id.map(|build| build.to_string()),
        })
        .collect())
}

pub(crate) fn rename(engine: &Inner, id: CollectionId, name: &str) -> Result<()> {
    let name = valid_name(name)?;
    find(engine, id)?;
    change_collection(engine, id, |collection| collection.name = name.to_owned())?;
    description_changed(engine, id);
    engine.emit(Event::LibraryChanged);
    Ok(())
}

pub(crate) fn relocate(engine: &Arc<Inner>, id: CollectionId, path: &Path) -> Result<JobId> {
    let item = find(engine, id)?;
    let path = paths::absolute(path)?;
    let folder = match fs::metadata(&path) {
        Ok(found) if found.is_file() => path.parent().unwrap_or(&path),
        _ => &path,
    };
    let spec = JobSpec::new(JobKind::Check, &item.collection.name).about(id).folder(item.root()).folder(folder);
    let spec = spec.retry({
        let path = path.clone();
        move |engine| relocate(engine, id, &path)
    });
    Ok(jobs::start(engine, spec, move |engine, job| {
        let refuse = |why: String| Err(Error::new(ErrorKind::NotPossible, why));
        job.plan(vec![Step::one(1.0, Phase::Scanning)]);
        loop {
            let items = records(engine)?;
            let mut item = find(engine, id)?;
            let place = examine(engine, &path, Some(id), &items)?;
            match (item.single_file(), &place.file) {
                (None, None) => {}
                (Some(old), Some(new)) if old == new => {}
                (Some(old), _) => return refuse(format!("choose the file named {old}")),
                (None, Some(_)) => return refuse("choose a folder, not a file".into()),
            }
            item.installation.root = place.root;
            item.installation.origin = steam_app(item.root()).map(|_| "Steam".to_owned());
            // A folder that was moved in the middle of an update holds neither
            // version; the journal in it says which item it is.
            if !has_own_update(engine, &item)?
                && let Some(installed) = super::applied(engine, &item)?
            {
                let _disk = job.disk()?;
                let (scope, chunking) = (super::scope(engine, &item)?, item.installation.chunking);
                let found = scan::read(engine, item.root(), &scope, chunking, &job.ctx)?;
                check_same(engine, &item, &installed, &found)?;
            }
            let saved = engine.db.batch(|| {
                let unchanged = Neighbours::of(&records(engine)?) == Neighbours::of(&items);
                if unchanged {
                    engine.db.save_installation(&item.installation)?;
                }
                Ok(unchanged)
            })?;
            if saved {
                engine.items.recheck_interrupted(Some(id));
                observe::set_on_disk(engine, &item, super::OnDisk::Installed);
                observe::watch(engine, &item);
                content_changed(engine, id);
                engine.emit(Event::LibraryChanged);
                if item.installation.applied_build.is_none() && observe::has_content(&item) {
                    scan::start(engine, &item);
                }
                return Ok(JobOutcome::Done);
            }
        }
    }))
}

/// Whether an interrupted update of this very item waits in its folder.
fn has_own_update(engine: &Inner, item: &ItemRecord) -> Result<bool> {
    let Some(interrupted) = udm_transactions::interrupted(item.root())? else { return Ok(false) };
    if update::item_of(engine, interrupted.id)? == Some(item.id()) {
        return Ok(true);
    }
    Err(Error::new(ErrorKind::RecoveryRequired, "an update of this folder was interrupted"))
}

/// [`ErrorKind::NotPossible`], naming what differs, unless `found` is the
/// folder that was registered.
fn check_same(engine: &Inner, item: &ItemRecord, installed: &Manifest, found: &Manifest) -> Result<()> {
    let own = notes::own_files(engine, item.installation.id, installed.build_id());
    if observe::holds(installed, found, &own) {
        return Ok(());
    }
    let difference = diff(installed, found);
    let mut parts = Vec::new();
    let mut describe = |count: usize, what: &str, example: Option<&RelPath>| {
        if let Some(example) = example {
            parts.push(format!("{count} {what} (for example {example})"));
        }
    };
    let extra: Vec<_> = difference.added.iter().filter(|path| !own.contains(*path)).collect();
    describe(difference.modified.len(), "changed", difference.modified.first());
    describe(difference.removed.len(), "missing", difference.removed.first());
    describe(difference.moved.len(), "moved", difference.moved.first().map(|(from, _)| from));
    describe(extra.len(), "additional", extra.first().copied());
    let message = format!("this folder does not hold the same files: {}", parts.join(", "));
    Err(Error::new(ErrorKind::NotPossible, message))
}

pub(crate) fn remove(engine: &Arc<Inner>, id: CollectionId) -> Result<()> {
    let item = find(engine, id)?;
    // Keeps new jobs waiting until the item is gone.
    let Some(hold) = jobs::take_over(engine, item.root()) else {
        return Err(Error::new(ErrorKind::Busy, "wait for the current task of this item to finish"));
    };
    // One that nobody can finish or undo must not keep the item here for ever.
    if item.is_present() && needs_recovery(engine, &item) && !update::is_beyond_recovery(item.root()) {
        let message = "finish or undo the interrupted update before removing this item";
        return Err(Error::new(ErrorKind::RecoveryRequired, message));
    }
    observe::unwatch(engine, id);
    if let Err(error) = engine.db.remove_collection(id) {
        observe::watch(engine, &item);
        return Err(error);
    }
    keeping::copy::stop(engine, id);
    notes::forget(engine, item.installation.id);
    engine.items.forget(id);
    engine.versions.forget_item(id);
    drop(hold);
    update::item_changed(engine, id);
    sharing::item_removed(engine, id);
    engine.jobs.background.submit(Task::FreeSpace);
    engine.emit(Event::LibraryChanged);
    engine.emit(Event::StorageChanged);
    Ok(())
}
