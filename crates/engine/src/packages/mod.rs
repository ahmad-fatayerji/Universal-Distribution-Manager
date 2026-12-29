//! Add-ons and profiles.
//!
//! An add-on's content belongs to it in the chunk store, whatever happens to
//! the item's version. A profile is composed with a base version into an
//! ordinary target; applying it is an update like any other.

mod import;

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

use parking_lot::Mutex;
use udm_api::{Event, PackageFit, PackageInfo, PackageOverlap, ProfileInfo, ProfilePackage};
use udm_core::package::{Overlap, Package, compatible, compose as compose_packages};
use udm_core::{
    BuildId, ChunkingParams, CollectionId, Error, ErrorKind, Manifest, OpContext, PackageId, ProfileId, Result,
};
use udm_storage::{Owner, Profile};

use crate::items::{self, ItemRecord};
use crate::jobs::{self, FolderHold, Task};
use crate::{Inner, update};

pub(crate) use import::{export_package, import_package, preview_import};

/// Paths listed by name for a reason or an overlap.
const EXAMPLES: usize = 20;
/// Results of each kind that are remembered; an item rarely needs more.
const REMEMBERED: usize = 64;

/// What is worked out about add-ons. An add-on never changes under its id, so
/// this is never outdated.
#[derive(Default)]
pub(crate) struct State {
    /// Add-ons cut into other blocks, because cutting reads all of them.
    cut: Remembered<(PackageId, ChunkingParams), Arc<Package>>,
    /// What add-ons that are switched on give together, in this order, on a base.
    given: Remembered<(BuildId, Vec<PackageId>), Arc<Given>>,
    /// An add-on compared with a base, without what depends on anything else.
    infos: Remembered<(PackageId, Option<BuildId>), PackageInfo>,
}

struct Remembered<K, V>(Mutex<HashMap<K, V>>);

impl<K, V> Default for Remembered<K, V> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K: Eq + Hash, V: Clone> Remembered<K, V> {
    fn get_or(&self, key: K, work: impl FnOnce() -> Result<V>) -> Result<V> {
        if let Some(known) = self.0.lock().get(&key) {
            return Ok(known.clone());
        }
        let value = work()?;
        let mut known = self.0.lock();
        if known.len() >= REMEMBERED {
            known.clear();
        }
        known.insert(key, value.clone());
        Ok(value)
    }
}

fn no_longer_stored() -> Error {
    Error::new(ErrorKind::NotFound, "this add-on is not stored any more")
}

fn package(engine: &Inner, id: PackageId) -> Result<Package> {
    engine.db.package(id)?.ok_or_else(no_longer_stored)
}

/// The item an add-on belongs to.
fn owner_of(engine: &Inner, id: PackageId) -> Result<CollectionId> {
    for collection in items::collections(engine)? {
        if engine.db.package_ids(collection.id)?.contains(&id) {
            return Ok(collection.id);
        }
    }
    Err(no_longer_stored())
}

/// The add-on cut like `chunking`. The new blocks belong to the add-on, so they
/// are there when a profile is applied and go when it is deleted.
fn cut_as(engine: &Inner, package: Package, chunking: ChunkingParams, ctx: &OpContext) -> Result<Arc<Package>> {
    if package.chunking == chunking {
        return Ok(Arc::new(package));
    }
    engine.packages.cut.get_or((package.id, chunking), || {
        let store = engine.store()?;
        let sink = store.sink(Owner::Package(package.id));
        let cut = Arc::new(package.rechunked(chunking, store.as_ref(), &sink, ctx)?);
        udm_core::BlobSink::flush(&sink)?;
        engine.emit(Event::StorageChanged);
        Ok(cut)
    })
}

/// A base version with the add-ons of a profile.
pub(crate) struct Composed {
    pub manifest: Arc<Manifest>,
    /// Add-ons that are switched on but do not fit this base.
    pub dropped: Vec<PackageId>,
}

fn enabled(profile: &Profile) -> impl Iterator<Item = PackageId> + '_ {
    profile.packages.iter().filter(|entry| entry.enabled).map(|entry| entry.package)
}

/// What `profile` gives on `base`; with `None`, the base itself.
pub(crate) fn compose(
    engine: &Inner,
    item: &ItemRecord,
    base: &Arc<Manifest>,
    profile: Option<ProfileId>,
    ctx: &OpContext,
) -> Result<Composed> {
    let Some(profile) = profile else { return Ok(Composed { manifest: base.clone(), dropped: Vec::new() }) };
    let found = engine.db.profile(profile)?.filter(|profile| profile.collection == item.id());
    let profile = found.ok_or_else(|| Error::new(ErrorKind::NotFound, "this profile no longer exists"))?;
    let enabled: Vec<Arc<Package>> =
        enabled(&profile).map(|id| cut_as(engine, package(engine, id)?, base.chunking, ctx)).collect::<Result<_>>()?;
    let enabled: Vec<&Package> = enabled.iter().map(Arc::as_ref).collect();
    let (fit, unfit) = compatible(base, &enabled);
    let dropped = unfit.iter().map(|(package, _)| package.id).collect();
    let manifest = if fit.is_empty() { base.clone() } else { Arc::new(compose_packages(base, &fit)?.manifest) };
    Ok(Composed { manifest, dropped })
}

/// Whether an add-on can be used with `base`.
fn fit(package: &Package, base: Option<&Manifest>) -> PackageFit {
    let protected = package.protected_paths();
    if !protected.is_empty() {
        return PackageFit::Protected { examples: protected.into_iter().take(EXAMPLES).collect() };
    }
    let issues = base.map(|base| package.issues(base)).unwrap_or_default();
    if issues.is_empty() {
        return PackageFit::Fits;
    }
    let count = issues.len() as u64;
    PackageFit::DoesNotFit { examples: issues.into_iter().take(EXAMPLES).map(|issue| issue.path).collect(), count }
}

fn info(package: &Package, base: Option<&Manifest>) -> PackageInfo {
    use udm_core::package::PackageChange as Change;
    let count = |wanted: fn(&Change) -> bool| package.changes.iter().filter(|change| wanted(change)).count() as u64;
    PackageInfo {
        id: package.id,
        name: package.name.clone(),
        version: package.version.clone(),
        notes: package.notes.clone(),
        added: count(|change| matches!(change, Change::Add(_))),
        replaced: count(|change| matches!(change, Change::Replace { .. })),
        removed: count(|change| matches!(change, Change::Remove { .. })),
        stored_bytes: 0,
        fit: fit(package, base),
        used_by: Vec::new(),
    }
}

pub(crate) fn packages(engine: &Inner, id: CollectionId) -> Result<Vec<PackageInfo>> {
    let item = items::find(engine, id)?;
    let base = items::base(engine, &item)?;
    let profiles = engine.db.profiles(id)?;
    let usage = items::usage(engine);
    let stored = usage.collections.get(&id).map(|usage| usage.packages.as_slice()).unwrap_or_default();
    let mut all = Vec::new();
    for package_id in engine.db.package_ids(id)? {
        let compared = (package_id, item.installation.base_build);
        let mut info =
            engine.packages.infos.get_or(compared, || Ok(info(&package(engine, package_id)?, base.as_deref())))?;
        info.stored_bytes = stored.iter().find(|u| u.package == package_id).map_or(0, |u| u.stored_bytes);
        let uses = |profile: &&Profile| profile.packages.iter().any(|entry| entry.package == package_id);
        info.used_by = profiles.iter().filter(uses).map(|profile| profile.id).collect();
        all.push(info);
    }
    Ok(all)
}

/// What add-ons give together.
#[derive(Default)]
struct Given {
    /// `None` for a combination that cannot exist at all, which is reported when
    /// it is to be applied.
    build: Option<BuildId>,
    overlaps: Vec<PackageOverlap>,
}

/// For looking at a profile. Blocks play no part in it, and to cut add-ons like
/// the base would read all of them.
fn given(engine: &Inner, base: &Arc<Manifest>, enabled: &[PackageId]) -> Result<Given> {
    if enabled.is_empty() {
        return Ok(Given { build: Some(base.build_id()), overlaps: Vec::new() });
    }
    let mut packages = enabled.iter().map(|id| package(engine, *id)).collect::<Result<Vec<_>>>()?;
    let sizes = packages.iter().map(|package| package.chunking).chain([base.chunking]);
    let widest = sizes.max_by_key(|chunking| chunking.max).unwrap_or(base.chunking);
    packages.iter_mut().for_each(|package| package.chunking = widest);
    let mut base = Cow::Borrowed(base.as_ref());
    if base.chunking != widest {
        base.to_mut().chunking = widest;
    }
    let packages: Vec<&Package> = packages.iter().collect();
    let (fit, _) = compatible(&base, &packages);
    let Ok(composition) = compose_packages(&base, &fit) else { return Ok(Given::default()) };
    Ok(Given { build: Some(composition.manifest.build_id()), overlaps: overlaps(composition.overlaps) })
}

/// Where two add-ons change the same file differently, by pair.
fn overlaps(all: Vec<Overlap>) -> Vec<PackageOverlap> {
    let mut found: Vec<PackageOverlap> = Vec::new();
    let mut places = HashMap::new();
    for overlap in all {
        let at = *places.entry((overlap.loser, overlap.winner)).or_insert_with(|| {
            let pair = (overlap.loser, overlap.winner);
            found.push(PackageOverlap { first: pair.0, used: pair.1, files: 0, examples: Vec::new() });
            found.len() - 1
        });
        found[at].files += 1;
        if found[at].examples.len() < EXAMPLES {
            found[at].examples.push(overlap.path);
        }
    }
    found
}

fn profile_info(
    engine: &Inner,
    item: &ItemRecord,
    base: Option<&Arc<Manifest>>,
    profile: Profile,
) -> Result<ProfileInfo> {
    let installation = &item.installation;
    let is_active = installation.active_profile == Some(profile.id);
    let (mut needs_apply, mut found) = (false, Vec::new());
    if let Some(base) = base {
        let enabled: Vec<PackageId> = enabled(&profile).collect();
        let key = (base.build_id(), enabled.clone());
        let given = engine.packages.given.get_or(key, || given(engine, base, &enabled).map(Arc::new))?;
        let recorded = installation.applied_build.map(|applied| items::given_build(engine, item, applied));
        needs_apply = is_active && given.build != recorded;
        found.clone_from(&given.overlaps);
    }
    let members = profile.packages.iter().map(|entry| ProfilePackage {
        package: entry.package,
        enabled: entry.enabled,
        switched_off_by_update: entry.switched_off_by_update,
    });
    Ok(ProfileInfo {
        id: profile.id,
        name: profile.name,
        is_active,
        packages: members.collect(),
        needs_apply,
        overlaps: found,
    })
}

pub(crate) fn profiles(engine: &Inner, id: CollectionId) -> Result<Vec<ProfileInfo>> {
    let item = items::find(engine, id)?;
    let profiles = engine.db.profiles(id)?;
    if profiles.is_empty() {
        return Ok(Vec::new());
    }
    let base = items::base(engine, &item)?;
    profiles.into_iter().map(|profile| profile_info(engine, &item, base.as_ref(), profile)).collect()
}

/// What a change of profiles or add-ons makes outdated.
fn changed(engine: &Inner, id: CollectionId) {
    update::drop_previews(engine, id);
    engine.emit(Event::ItemChanged(id));
}

fn collection_of(engine: &Inner, profile: ProfileId) -> Result<CollectionId> {
    let found = engine.db.profile(profile)?;
    found.map(|p| p.collection).ok_or_else(|| Error::new(ErrorKind::NotFound, "this profile no longer exists"))
}

pub(crate) fn create_profile(engine: &Inner, id: CollectionId, name: &str, members: &[PackageId]) -> Result<ProfileId> {
    items::find(engine, id)?;
    let name = items::add::valid_name(name)?;
    let profile = engine.db.create_profile(id, name, members)?;
    changed(engine, id);
    Ok(profile)
}

pub(crate) fn set_profile_packages(engine: &Inner, id: ProfileId, members: Vec<(PackageId, bool)>) -> Result<()> {
    let collection = collection_of(engine, id)?;
    engine.db.set_profile_packages(id, &members)?;
    changed(engine, collection);
    Ok(())
}

pub(crate) fn duplicate_profile(engine: &Inner, id: ProfileId, name: &str) -> Result<ProfileId> {
    let collection = collection_of(engine, id)?;
    let copy = engine.db.duplicate_profile(id, items::add::valid_name(name)?)?;
    changed(engine, collection);
    Ok(copy)
}

pub(crate) fn rename_profile(engine: &Inner, id: ProfileId, name: &str) -> Result<()> {
    let collection = collection_of(engine, id)?;
    engine.db.rename_profile(id, items::add::valid_name(name)?)?;
    engine.emit(Event::ItemChanged(collection));
    Ok(())
}

/// Keeps updates of an item away while something they may count on is deleted.
/// One that is running or waiting has been previewed with it, and one that did
/// not finish needs it to be continued.
fn without_updates(engine: &Arc<Inner>, id: CollectionId) -> Result<Option<FolderHold>> {
    let Some(item) = items::lookup(engine, id)? else { return Ok(None) };
    let busy = || Error::new(ErrorKind::Busy, "another task is working on this folder");
    let hold = jobs::take_over(engine, item.root()).ok_or_else(busy)?;
    items::check_usable(engine, &item)?;
    if update::is_unsettled(engine, id)? {
        return Err(busy());
    }
    Ok(Some(hold))
}

pub(crate) fn delete_profile(engine: &Arc<Inner>, id: ProfileId) -> Result<()> {
    let collection = collection_of(engine, id)?;
    let _hold = without_updates(engine, collection)?;
    engine.db.delete_profile(id)?;
    changed(engine, collection);
    Ok(())
}

pub(crate) fn delete_package(engine: &Arc<Inner>, id: PackageId) -> Result<()> {
    let collection = owner_of(engine, id)?;
    let _hold = without_updates(engine, collection)?;
    engine.db.delete_package(id)?;
    engine.packages.cut.0.lock().retain(|(package, _), _| *package != id);
    engine.jobs.background.submit(Task::FreeSpace);
    engine.emit(Event::StorageChanged);
    changed(engine, collection);
    Ok(())
}
