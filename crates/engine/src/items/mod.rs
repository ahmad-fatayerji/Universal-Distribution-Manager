//! The library: the registered folders, what is known about each and the status
//! it is shown with.
//!
//! An item is a collection together with its one folder on this device. What is
//! remembered about it while the app runs is in `memory`, what must survive a
//! restart and is not in the database in `notes`.

pub(crate) mod add;
mod changes;
pub(crate) mod leave_out;
mod memory;
pub(crate) mod notes;
pub(crate) mod observe;
pub(crate) mod paths;
pub(crate) mod record;
pub(crate) mod scan;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use udm_api::{
    ChangeList, Event, FollowMode, Following, ItemDetail, ItemStatus, LibraryItem, LocalChanges, RetentionPolicy,
};
use udm_core::scope::ScopeMatcher;
use udm_core::{BuildId, CollectionId, Error, ErrorKind, Manifest, RelPath, Result};
use udm_storage::retention::RetentionPolicy as StoredRetention;
use udm_storage::{Collection, Installation, StoreUsage};

pub(crate) use memory::{OnDisk, State};

use crate::{Inner, jobs, keeping, packages, sharing, update, versions};

const PAGE: u32 = 500;

/// A collection and its folder, as they are in the database right now.
#[derive(Debug, Clone)]
pub(crate) struct ItemRecord {
    pub collection: Collection,
    pub installation: Installation,
}

impl ItemRecord {
    pub(crate) fn id(&self) -> CollectionId {
        self.collection.id
    }

    /// The folder that is scanned and updated. For a single file, its parent.
    pub(crate) fn root(&self) -> &Path {
        &self.installation.root
    }

    /// The file, when the item is a single one.
    pub(crate) fn single_file(&self) -> Option<&RelPath> {
        match self.installation.scope.only.as_deref() {
            Some([file]) => Some(file),
            _ => None,
        }
    }

    /// What the user added: the folder, or the single file.
    pub(crate) fn path(&self) -> PathBuf {
        match self.single_file() {
            Some(file) => file.to_native(self.root()),
            None => self.root().to_owned(),
        }
    }

    /// The rules alone; see [`scope`] for what is tracked in the folder.
    pub(crate) fn rules(&self) -> Result<ScopeMatcher> {
        self.installation.scope.compile()
    }

    /// False when the folder or file is not where it was.
    pub(crate) fn is_present(&self) -> bool {
        let found = std::fs::metadata(self.path());
        found.is_ok_and(|metadata| metadata.is_file() == self.single_file().is_some())
    }
}

fn not_found() -> Error {
    Error::new(ErrorKind::NotFound, "this item is not in the library")
}

/// [`ErrorKind::NotFound`] for a collection without a folder here.
pub(crate) fn find(engine: &Inner, id: CollectionId) -> Result<ItemRecord> {
    lookup(engine, id)?.ok_or_else(not_found)
}

pub(crate) fn lookup(engine: &Inner, id: CollectionId) -> Result<Option<ItemRecord>> {
    let Some(collection) = engine.db.collection(id)? else { return Ok(None) };
    let installation = engine.db.installations_of(id)?.into_iter().next();
    Ok(installation.map(|installation| ItemRecord { collection, installation }))
}

/// The item that is this folder or file, however it is spelled.
pub(crate) fn at(engine: &Inner, path: &Path) -> Result<Option<ItemRecord>> {
    let wanted = paths::key(path);
    Ok(records(engine)?.into_iter().find(|item| paths::key(&item.path()) == wanted))
}

/// Changes an item's name, retention or following without undoing what
/// somebody else changes at the same moment. Tell others afterwards.
pub(crate) fn change_collection(
    engine: &Inner,
    id: CollectionId,
    change: impl FnOnce(&mut Collection),
) -> Result<Collection> {
    engine.db.batch(|| {
        let mut collection = engine.db.collection(id)?.ok_or_else(not_found)?;
        change(&mut collection);
        engine.db.save_collection(&collection)?;
        Ok(collection)
    })
}

/// The content or place of an item changed: previews and offers made from what
/// it was are outdated.
pub(crate) fn content_changed(engine: &Inner, id: CollectionId) {
    update::item_changed(engine, id);
    sharing::item_changed(engine, id);
    engine.emit(Event::ItemChanged(id));
}

/// Something that is only said about an item changed: its name, or the name,
/// dates or order of its versions.
pub(crate) fn description_changed(engine: &Inner, id: CollectionId) {
    sharing::item_changed(engine, id);
    engine.emit(Event::ItemChanged(id));
}

/// An item goes on under the id of a shared collection. Call right after the
/// database changed, still holding the folder.
pub(crate) fn identity_changed(engine: &Arc<Inner>, old: CollectionId, new: CollectionId) {
    engine.items.rename(old, new);
    engine.jobs.collection_renamed(old, new);
    engine.items.forget_usage();
    engine.versions.forget_item(old);
    update::item_changed(engine, old);
    content_changed(engine, new);
    keeping::copy::stop(engine, old);
    keeping::copy::recorded(engine, new);
    engine.emit(Event::LibraryChanged);
}

/// Every collection, with or without a folder here, by name.
pub(crate) fn collections(engine: &Inner) -> Result<Vec<Collection>> {
    let mut all = Vec::new();
    loop {
        let page = engine.db.collections(all.len() as u32, PAGE)?;
        let last = page.len() < PAGE as usize;
        all.extend(page);
        if last {
            return Ok(all);
        }
    }
}

/// Every item of the library, by name.
pub(crate) fn records(engine: &Inner) -> Result<Vec<ItemRecord>> {
    let mut records = Vec::new();
    for collection in collections(engine)? {
        if let Some(installation) = engine.db.installations_of(collection.id)?.into_iter().next() {
            records.push(ItemRecord { collection, installation });
        }
    }
    Ok(records)
}

/// The file list of a build of this item, cut into the item's blocks if such a
/// list is stored. `None` when no list is known.
pub(crate) fn manifest(engine: &Inner, item: &ItemRecord, build: BuildId) -> Result<Option<Arc<Manifest>>> {
    let chunking = item.installation.chunking;
    if let Some(manifest) = engine.items.manifests.lock().get(build, chunking) {
        return Ok(Some(manifest));
    }
    let Some(manifest) = engine.db.manifest(build, Some(chunking))?.map(Arc::new) else { return Ok(None) };
    engine.items.manifests.lock().put(build, chunking, manifest.clone());
    Ok(Some(manifest))
}

/// What a scan found in the folder, if that is still in memory.
pub(crate) fn scanned(engine: &Inner, item: &ItemRecord, build: BuildId) -> Option<Arc<Manifest>> {
    engine.items.manifests.lock().get(build, item.installation.chunking)
}

/// What the files of the folder should be: the base with the enabled add-ons.
/// `None` until the first scan has finished.
pub(crate) fn applied(engine: &Inner, item: &ItemRecord) -> Result<Option<Arc<Manifest>>> {
    stored(engine, item, item.installation.applied_build)
}

/// What the add-ons gave: [`applied`], except where their program had changed a
/// file of theirs when the folder was last recorded.
pub(crate) fn given(engine: &Inner, item: &ItemRecord) -> Result<Option<Arc<Manifest>>> {
    let Some(applied) = item.installation.applied_build else { return Ok(None) };
    match manifest(engine, item, given_build(engine, item, applied))? {
        Some(gave) => Ok(Some(gave)),
        None => stored(engine, item, Some(applied)),
    }
}

/// The build of [`given`] for what is recorded as `applied`.
pub(crate) fn given_build(engine: &Inner, item: &ItemRecord, applied: BuildId) -> BuildId {
    notes::gave(engine, item.installation.id, applied).unwrap_or(applied)
}

/// Keeps what the add-ons `gave` for what is about to be recorded as `applied`.
pub(crate) fn remember_given(engine: &Inner, item: &ItemRecord, applied: &Manifest, gave: &Manifest) -> Result<()> {
    if gave.build_id() != applied.build_id() {
        engine.db.put_manifest(gave)?;
    }
    notes::set_gave(engine, item.installation.id, applied.build_id(), gave.build_id())
}

/// The installed version without add-ons.
pub(crate) fn base(engine: &Inner, item: &ItemRecord) -> Result<Option<Arc<Manifest>>> {
    stored(engine, item, item.installation.base_build)
}

fn stored(engine: &Inner, item: &ItemRecord, build: Option<BuildId>) -> Result<Option<Arc<Manifest>>> {
    let Some(build) = build else { return Ok(None) };
    match manifest(engine, item, build)? {
        Some(manifest) => Ok(Some(manifest)),
        None => Err(Error::new(ErrorKind::Database, "the file list of the installed version is missing")),
    }
}

/// Which files of the item's folder are tracked: those the rules do not leave
/// out, and all that the installed version and its add-ons have. A version from
/// before a rule was made, or from somebody without it, would otherwise look
/// damaged as soon as it is installed.
pub(crate) fn scope(engine: &Inner, item: &ItemRecord) -> Result<ScopeMatcher> {
    including_installed(engine, item, item.rules()?)
}

/// The same with other rules.
pub(crate) fn including_installed(engine: &Inner, item: &ItemRecord, rules: ScopeMatcher) -> Result<ScopeMatcher> {
    let mut scope = rules;
    let builds = [item.installation.applied_build, item.installation.base_build];
    let once = if builds[0] == builds[1] { &builds[..1] } else { &builds[..] };
    for build in once {
        match stored(engine, item, *build) {
            Ok(Some(list)) => scope = scope.including(list.files.iter().map(|file| &file.path)),
            Ok(None) => {}
            // A scan repairs an item whose lists were lost, so it must be able
            // to go by the rules.
            Err(error) => tracing::warn!(%error, "only the rules say what is tracked"),
        }
    }
    Ok(scope)
}

/// True while an interrupted update of this folder waits for a decision. For
/// callers that have the folder.
pub(crate) fn needs_recovery(engine: &Inner, item: &ItemRecord) -> bool {
    if let Some(known) = engine.items.with(item.id(), |memory| memory.interrupted) {
        return known;
    }
    if !item.is_present() {
        return false;
    }
    let found = match udm_transactions::interrupted(item.root()) {
        Ok(found) => found.is_some(),
        // Another program is working on it right now; ask again next time.
        Err(error) if error.kind() == ErrorKind::Busy => return true,
        // Says nothing about an update; whatever is done next reports it.
        Err(error) if matches!(error.kind(), ErrorKind::Io | ErrorKind::PermissionDenied | ErrorKind::NotFound) => {
            tracing::warn!(%error, "could not look for an interrupted update");
            return false;
        }
        // A journal that cannot be read also needs the user.
        Err(_) => true,
    };
    engine.items.with(item.id(), |memory| memory.interrupted = Some(found));
    found
}

/// The same for everybody else. Looking takes the folder for a moment, because
/// it must not get in the way of an update that is just starting. Quiet work
/// makes room for it, or an update that waits would not be shown as long as a
/// large folder is read.
pub(crate) fn waits_for_decision(engine: &Arc<Inner>, item: &ItemRecord) -> bool {
    if let Some(known) = engine.items.with(item.id(), |memory| memory.interrupted) {
        return known;
    }
    // Used by a job: it will be asked again when that has ended.
    let Some(_hold) = jobs::take_over(engine, item.root()) else { return false };
    needs_recovery(engine, item)
}

/// [`ErrorKind::RecoveryRequired`] while an interrupted update waits.
pub(crate) fn check_usable(engine: &Inner, item: &ItemRecord) -> Result<()> {
    if needs_recovery(engine, item) {
        return Err(Error::new(ErrorKind::RecoveryRequired, "an update of this folder was interrupted"));
    }
    Ok(())
}

/// Disk use of kept versions and add-ons, computed once until it changes. Empty
/// when the store cannot be opened.
pub(crate) fn usage(engine: &Inner) -> Arc<StoreUsage> {
    let generation = match engine.items.usage() {
        Ok(usage) => return usage,
        Err(generation) => generation,
    };
    match engine.store().and_then(|store| store.usage()) {
        Ok(usage) => {
            let usage = Arc::new(usage);
            engine.items.remember_usage(generation, usage.clone());
            usage
        }
        Err(error) => {
            tracing::warn!(%error, "kept versions cannot be read");
            Arc::new(StoreUsage { collections: HashMap::new(), temporary_bytes: 0 })
        }
    }
}

pub(crate) fn library(engine: &Arc<Inner>) -> Result<Vec<LibraryItem>> {
    let usage = usage(engine);
    records(engine)?.iter().map(|item| summary(engine, item, &usage)).collect()
}

fn status(engine: &Arc<Inner>, item: &ItemRecord, busy: bool) -> Result<ItemStatus> {
    let present = item.is_present();
    let installed = item.installation.base_build.is_some();
    if installed && !present {
        return Ok(ItemStatus::Missing);
    }
    if busy {
        return Ok(if installed { ItemStatus::Busy } else { ItemStatus::Preparing });
    }
    if waits_for_decision(engine, item) {
        return Ok(ItemStatus::NeedsRecovery);
    }
    if installed && observe::on_disk(engine, item) != OnDisk::Installed {
        return Ok(ItemStatus::ChangedLocally);
    }
    // Before its first install, a shared item has an empty folder or none.
    Ok(match versions::offered(engine, item)? {
        Some(other) => ItemStatus::OtherVersionAvailable {
            version: other.version,
            relationship: other.relationship,
            download_bytes: other.download_bytes,
        },
        None if installed => ItemStatus::Ready,
        None if present => ItemStatus::Preparing,
        None => ItemStatus::Missing,
    })
}

fn summary(engine: &Arc<Inner>, item: &ItemRecord, usage: &StoreUsage) -> Result<LibraryItem> {
    let id = item.id();
    let installation = &item.installation;
    let active_job = engine.jobs.active_for(id);
    let totals = match installation.applied_build {
        Some(build) => engine.db.build_totals(build)?,
        None => None,
    };
    let (size, file_count) = totals.unwrap_or_default();
    let (version, known) = match installation.base_build {
        Some(build) => (Some(versions::version_label(engine, id, build)?), engine.db.known_version(id, build)?),
        None => (None, None),
    };
    let active_profile = match installation.active_profile {
        Some(profile) => engine.db.profile(profile)?.map(|p| p.name),
        None => None,
    };
    let history_bytes = usage.collections.get(&id).map_or(0, |u| u.history_bytes + u.profile_bytes);
    let last_changed = known.and_then(|k| k.installed.max(k.scanned).or(Some(k.first_seen)));
    Ok(LibraryItem {
        id,
        name: item.collection.name.clone(),
        path: item.path(),
        status: status(engine, item, active_job.is_some())?,
        version,
        size,
        file_count,
        history_bytes,
        active_profile,
        shared_with: engine.db.shared_with(id)?.len() as u32,
        origin: installation.origin.clone(),
        active_job,
        last_changed: last_changed.unwrap_or(item.collection.created),
    })
}

pub(crate) fn detail(engine: &Arc<Inner>, id: CollectionId) -> Result<ItemDetail> {
    let item = find(engine, id)?;
    Ok(ItemDetail {
        item: summary(engine, &item, &usage(engine))?,
        retention: retention_to_api(item.collection.retention),
        copy: keeping::copy::state(engine, &item)?,
        versions: versions::list(engine, id)?,
        profiles: packages::profiles(engine, id)?,
        shared_with: sharing::audiences(engine, id)?,
        following: item.collection.following.map(|following| Following {
            publisher: following.publisher,
            mode: if following.install { FollowMode::Install } else { FollowMode::Notify },
        }),
        last_checked: item.installation.last_check,
        changes: local_changes(engine, &item),
    })
}

/// File lists that stood for the recorded version until files were left out of
/// it, or until that was taken back. They are no versions of their own.
pub(crate) fn replaced(engine: &Inner, item: &ItemRecord) -> Vec<BuildId> {
    let mut replaced = notes::replaced(engine, item.installation.id);
    replaced.retain(|build| Some(*build) != item.installation.base_build);
    replaced
}

/// The one of them that is recorded again if leaving out is taken back.
pub(crate) fn can_come_back(engine: &Inner, item: &ItemRecord) -> Option<BuildId> {
    let installation = &item.installation;
    let undo = notes::left_out(engine, installation.id)?;
    let still = (Some(undo.after.0), Some(undo.after.1)) == (installation.base_build, installation.applied_build);
    still.then_some(undo.before.0)
}

/// What the last comparison found, while the folder still counts as changed.
fn local_changes(engine: &Inner, item: &ItemRecord) -> Option<LocalChanges> {
    let applied = item.installation.applied_build?;
    if observe::on_disk(engine, item) == OnDisk::Installed {
        return None;
    }
    let found = notes::differs(engine, item.installation.id, applied)?;
    Some(LocalChanges {
        files: ChangeList { count: found.files, bytes: found.bytes, examples: found.examples },
        leave_out: found.leave_out,
        updated_by: changes::updated_by(engine, item),
    })
}

/// Notes what the launcher has installed, as the version `base` is recorded.
pub(crate) fn note_launcher(engine: &Inner, item: &ItemRecord, base: BuildId, afresh: bool) {
    if let Some(number) = changes::launcher_build(engine, item) {
        notes::set_launcher(engine, item.installation.id, base, number, afresh);
    }
}

pub(crate) fn retention_to_api(policy: StoredRetention) -> RetentionPolicy {
    match policy {
        StoredRetention::LatestOnly => RetentionPolicy::LatestOnly,
        StoredRetention::KeepPrevious => RetentionPolicy::KeepPrevious,
        StoredRetention::KeepLast(count) => RetentionPolicy::KeepLast(count),
        StoredRetention::KeepAll => RetentionPolicy::KeepAll,
        StoredRetention::PinnedOnly => RetentionPolicy::PinnedOnly,
        StoredRetention::Budget { max_bytes } => RetentionPolicy::Budget { max_bytes },
        StoredRetention::ListOnly => RetentionPolicy::ListOnly,
    }
}

pub(crate) fn retention_from_api(policy: RetentionPolicy) -> StoredRetention {
    match policy {
        RetentionPolicy::LatestOnly => StoredRetention::LatestOnly,
        RetentionPolicy::KeepPrevious => StoredRetention::KeepPrevious,
        RetentionPolicy::KeepLast(count) => StoredRetention::KeepLast(count),
        RetentionPolicy::KeepAll => StoredRetention::KeepAll,
        RetentionPolicy::PinnedOnly => StoredRetention::PinnedOnly,
        RetentionPolicy::Budget { max_bytes } => StoredRetention::Budget { max_bytes },
        RetentionPolicy::ListOnly => StoredRetention::ListOnly,
    }
}
