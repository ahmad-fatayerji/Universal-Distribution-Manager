//! What others share that is not linked to a folder here yet, and linking it.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use udm_api::{Audience, Event, LinkTarget, SharedItem};
use udm_core::{BuildId, ChunkingParams, CollectionId, DeviceId, Error, ErrorKind, Result, TrackedScope};
use udm_storage::Collection;

use super::worker::Task;
use super::{book, facts, groups, offers, refresh, releases};
use crate::items::{self, ItemRecord, add::Registration, add::Rules};
use crate::{Inner, jobs, versions};

/// How alike a folder must be to be suggested.
const ALIKE: f32 = 0.5;
/// Offered versions of one item that folders are compared with.
const COMPARED: usize = 4;
/// Comparisons remembered at most.
const MAX_ALIKE: usize = 100_000;

/// Who offers anything of this item.
fn offering(engine: &Inner, id: CollectionId) -> Result<BTreeSet<DeviceId>> {
    let offers = versions::offers(engine, id)?;
    Ok(offers.into_iter().flat_map(|(_, devices)| devices).map(|offer| offer.device).collect())
}

/// Through which friends and groups an item reaches this device.
fn via(engine: &Inner, id: CollectionId, from: &BTreeSet<DeviceId>) -> Result<Vec<Audience>> {
    let mut found = Vec::new();
    for &device in from {
        if let Some(friend) = engine.db.device(device)?.filter(|known| known.friend) {
            found.push(Audience::Friend { id: device, name: friend.name });
        }
    }
    let me = facts(engine)?.me;
    for group in groups::states(engine)? {
        if group.role(me).is_some() && group.shares(id) && from.iter().any(|device| group.role(*device).is_some()) {
            found.push(Audience::Group { id: group.id(), name: group.name().to_owned() });
        }
    }
    Ok(found)
}

/// How alike pairs of versions are. Versions never change, so this is never
/// outdated, only dropped when there is too much of it.
#[derive(Default)]
pub(super) struct Alike(Mutex<HashMap<(BuildId, BuildId), f32>>);

fn alike(engine: &Inner, offered: BuildId, item: &ItemRecord) -> Result<f32> {
    let Some(here) = item.installation.base_build else { return Ok(0.0) };
    if let Some(known) = engine.sharing.alike.0.lock().get(&(offered, here)) {
        return Ok(*known);
    }
    // The list may still come, so its absence is not remembered.
    let Some(theirs) = engine.db.manifest(offered, None)? else { return Ok(0.0) };
    let Some(ours) = items::manifest(engine, item, here)? else { return Ok(0.0) };
    let found = udm_manifest::similarity(&ours, &theirs);
    let mut known = engine.sharing.alike.0.lock();
    if known.len() >= MAX_ALIKE {
        known.clear();
    }
    known.insert((offered, here), found);
    Ok(found)
}

/// A folder of the library that holds one of the offered versions, is much like
/// one, or has the same name. One that already belongs to something shared is
/// only suggested if its content is the same.
pub(super) fn suggestion(
    engine: &Inner,
    id: CollectionId,
    name: &str,
    library: &[ItemRecord],
) -> Result<Option<PathBuf>> {
    let offered: BTreeSet<BuildId> = versions::offers(engine, id)?.into_iter().map(|(build, _)| build).collect();
    let same = library.iter().find(|item| {
        let installation = &item.installation;
        [installation.base_build, installation.applied_build].into_iter().flatten().any(|b| offered.contains(&b))
    });
    if let Some(item) = same {
        return Ok(Some(item.path()));
    }
    let received = book(engine).read(|records| records.received.clone())?;
    let mut best: Option<(f32, PathBuf)> = None;
    for item in library.iter().filter(|item| !received.contains(&item.id())) {
        let mut likeness = if item.collection.name.eq_ignore_ascii_case(name) { 1.0 } else { 0.0 };
        for &build in offered.iter().take(COMPARED) {
            if likeness < 1.0 {
                likeness = alike(engine, build, item)?.max(likeness);
            }
        }
        if likeness >= ALIKE && best.as_ref().is_none_or(|(found, _)| likeness > *found) {
            best = Some((likeness, item.path()));
        }
    }
    Ok(best.map(|(_, path)| path))
}

pub(super) fn shared_items(engine: &Inner) -> Result<Vec<SharedItem>> {
    let library = items::records(engine)?;
    let mut found = Vec::new();
    for collection in items::collections(engine)? {
        let id = collection.id;
        if library.iter().any(|item| item.id() == id) {
            continue;
        }
        let from = offering(engine, id)?;
        if from.is_empty() {
            continue;
        }
        let versions = match versions::list(engine, id) {
            // Withdrawn since the list of items was read.
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            versions => versions?,
        };
        found.push(SharedItem {
            collection: id,
            via: via(engine, id, &from)?,
            versions,
            suggested_match: suggestion(engine, id, &collection.name, &library)?,
            name: collection.name,
        });
    }
    Ok(found)
}

/// Which files are tracked and how they are cut: from the newest release that
/// counts if there is one, otherwise as the others said.
fn terms(engine: &Inner, id: CollectionId) -> Result<(TrackedScope, ChunkingParams)> {
    let said = book(engine).read(|records| records.terms.get(&id).cloned())?;
    let (current, known) = (facts(engine)?, releases::known(engine, id)?);
    let counted = known.by_build(id, &current);
    let newest = counted.values().max_by_key(|release| release.record().published_unix);
    let chunking = said.as_ref().map_or(ChunkingParams::DEFAULT, |said| said.chunking);
    let scope = newest.map(|release| release.record().scope.clone()).or(said.map(|said| said.scope));
    let unknown = || Error::new(ErrorKind::MissingData, "nobody has described this item yet; try again in a moment");
    Ok((scope.ok_or_else(unknown)?, chunking))
}

fn is_empty_or_absent(folder: &Path) -> Result<bool> {
    match fs::read_dir(folder) {
        Ok(mut entries) => Ok(entries.next().is_none()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(Error::io("could not open", folder)(error)),
    }
}

/// The user chose to take this item from those who offer it, so their releases
/// of it count from now on. Noted before the item gets its folder: if this app
/// ends in between, trust without a folder does nothing, but a folder without
/// trust would never hear of a release. Returns who offers it.
fn trust(engine: &Arc<Inner>, id: CollectionId, adopting: bool) -> Result<BTreeSet<DeviceId>> {
    let from = offering(engine, id)?;
    let current = facts(engine)?;
    let mine = current.groups.iter().filter(|group| group.role(current.me).is_some() && group.shares(id));
    let groups: Vec<_> = mine.map(|group| (group.id(), id)).collect();
    book(engine).change(|records| {
        records.received.insert(id);
        let friends = from.iter().filter(|device| current.friends.contains_key(device));
        records.trusted_friends.extend(friends.map(|device| (*device, id)));
        records.trusted_groups.extend(groups);
        if adopting {
            records.adopting.insert(id);
        }
    })?;
    refresh(engine)?;
    Ok(from)
}

/// Takes that back when the item could not be linked, unless somebody else has
/// linked it meanwhile.
fn distrust(engine: &Inner, id: CollectionId) -> Result<()> {
    if items::lookup(engine, id)?.is_some() {
        return Ok(());
    }
    book(engine).change(|records| {
        records.received.remove(&id);
        records.adopting.remove(&id);
        records.trusted_friends.retain(|(_, collection)| *collection != id);
        records.trusted_groups.retain(|(_, collection)| *collection != id);
    })?;
    refresh(engine)
}

pub(super) fn link(engine: &Arc<Inner>, id: CollectionId, target: LinkTarget) -> Result<()> {
    let unknown = || Error::new(ErrorKind::NotFound, "nothing is shared under this name any more");
    let collection = engine.db.collection(id)?.ok_or_else(unknown)?;
    if items::lookup(engine, id)?.is_some() {
        return Err(Error::new(ErrorKind::NotPossible, "this item already has a folder on this computer"));
    }
    let existing = match &target {
        LinkTarget::NewFolder(_) => None,
        LinkTarget::ExistingFolder(path) => items::at(engine, path)?,
    };
    let from = trust(engine, id, existing.is_some())?;
    let linked = terms(engine, id).and_then(|terms| match existing {
        Some(item) => relink(engine, &item, id, terms),
        None => add(engine, &collection, &target, terms),
    });
    if let Err(error) = linked {
        distrust(engine, id)?;
        return Err(error);
    }
    releases::settle(engine, id)?;
    engine.versions.forget_item(id);
    items::description_changed(engine, id);
    // Their version information can be taken in now that there is a folder.
    for device in from {
        engine.sharing.queue.push(Task::Refresh(device));
    }
    engine.emit(Event::SharingChanged);
    engine.emit(Event::LibraryChanged);
    Ok(())
}

/// Gives the item a folder that is not in the library yet.
fn add(
    engine: &Arc<Inner>,
    collection: &Collection,
    target: &LinkTarget,
    (scope, chunking): (TrackedScope, ChunkingParams),
) -> Result<()> {
    let (LinkTarget::NewFolder(path) | LinkTarget::ExistingFolder(path)) = target;
    let is_new = matches!(target, LinkTarget::NewFolder(_));
    if is_new && !is_empty_or_absent(path)? {
        return Err(Error::new(ErrorKind::NotPossible, "choose a new or empty folder"));
    }
    let rules = Rules::Shared { scope, chunking };
    let wanted = Registration { collection: Some(collection.id), name: &collection.name, path, rules };
    let item = items::add::register(engine, wanted)?;
    if !is_new && item.is_present() {
        items::scan::start(engine, &item);
    }
    Ok(())
}

/// Rules that name single files only fit an item that is that file.
fn check_kind(item: &ItemRecord, scope: &TrackedScope) -> Result<()> {
    let refused = |message: String| Err(Error::new(ErrorKind::NotPossible, message));
    match (item.single_file(), scope.only.as_deref()) {
        (None, None) => Ok(()),
        (Some(file), Some([theirs])) if file.collision_key() == theirs.collision_key() => Ok(()),
        (Some(_), Some([theirs])) => {
            refused(format!("the shared item is the file {theirs}; choose one with that name"))
        }
        (Some(_), _) => refused("this is a single file, but the shared item is a folder".into()),
        (None, Some(_)) => refused("this is a folder, but the shared item is a single file".into()),
    }
}

/// The item goes on as the shared one, with everything it has here, and takes
/// over its rules.
fn relink(
    engine: &Arc<Inner>,
    item: &ItemRecord,
    shared: CollectionId,
    (scope, chunking): (TrackedScope, ChunkingParams),
) -> Result<()> {
    check_kind(item, &scope)?;
    let old = item.id();
    {
        let Some(_hold) = jobs::take_over(engine, item.root()) else {
            return Err(Error::new(ErrorKind::Busy, "something else is using this folder"));
        };
        items::check_usable(engine, item)?;
        engine.db.change_collection_id(old, shared)?;
        items::identity_changed(engine, old, shared);
    }
    engine.sharing.serving.forget(old);
    engine.sharing.releases.forget(old);
    if let Err(error) = offers::retain(engine, |collection, _| collection != old) {
        tracing::warn!(%error, "the offers under the former id of an item could not be cleared");
    }
    // From here on the item is linked, so nothing may fail any more.
    if let Err(error) = book(engine).change(|records| records.forget_collection(old)) {
        tracing::warn!(%error, "what was remembered under the former id of an item could not be cleared");
    }
    if let Err(error) = refresh(engine) {
        tracing::warn!(%error, "others may still be told of an item under its former id");
    }
    if let Err(error) = items::scan::adopt_rules(engine, shared, scope, Some(chunking)) {
        tracing::warn!(%error, "an item will take over the rules of the shared one later");
    }
    Ok(())
}

/// Repeats what the last run did not finish: scanning linked folders with the
/// rules of the shared item, without which equal folders are not recognised.
pub(super) fn resume(engine: &Arc<Inner>) -> Result<()> {
    for id in book(engine).read(|records| records.adopting.clone())? {
        let wanted = items::lookup(engine, id)?.zip(terms(engine, id).ok());
        match wanted {
            Some((item, (scope, chunking)))
                if (&item.installation.scope, item.installation.chunking) != (&scope, chunking) =>
            {
                items::scan::adopt_rules(engine, id, scope, Some(chunking))?;
            }
            _ => adopted(engine, id)?,
        }
    }
    Ok(())
}

/// The item has the rules it should have.
pub(super) fn adopted(engine: &Inner, id: CollectionId) -> Result<()> {
    if book(engine).read(|records| records.adopting.contains(&id))? {
        book(engine).change(|records| _ = records.adopting.remove(&id))?;
    }
    Ok(())
}
