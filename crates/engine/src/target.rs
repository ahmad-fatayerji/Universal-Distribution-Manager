//! Turns an [`UpdateSource`] into what a folder should become and where the
//! data for it can come from. Reads no folder content.

use std::path::PathBuf;
use std::sync::Arc;

use udm_api::{PeerRef, UpdateSource};
use udm_core::version::describe;
use udm_core::{
    BuildId, ChunkingParams, CollectionId, Error, ErrorKind, Manifest, PackageId, ProfileId, Result, VersionClaim,
};
use udm_patch::PatchFile;

use crate::items::ItemRecord;
use crate::jobs::JobContext;
use crate::patches::{Statements, statements};
use crate::{Inner, items, packages, sharing};

/// The folder as an update would leave it.
pub(crate) struct Target {
    /// `None` for a folder that is not in the library (only with a patch).
    pub item: Option<ItemRecord>,
    pub item_name: String,
    pub root: PathBuf,
    pub chunking: ChunkingParams,
    /// What the folder's files should be now; `None` before the first install
    /// and for a folder outside the library.
    pub installed: Option<Arc<Manifest>>,
    /// The version without add-ons after the update.
    pub base: Arc<Manifest>,
    pub profile: Option<ProfileId>,
    /// `base` with the add-ons of `profile`; what the files will be.
    pub applied: Arc<Manifest>,
    /// The first data source when the source is a patch file.
    pub patch: Option<Arc<PatchFile>>,
    /// What the patch says about versions. Not stored yet.
    pub said: Option<Statements>,
    /// Devices that may be asked for missing data.
    pub peers: Vec<PeerRef>,
    pub notes: Option<String>,
    /// Add-ons that do not fit `base` and will be switched off.
    pub dropped: Vec<PackageId>,
}

impl Target {
    pub(crate) fn collection(&self) -> Option<CollectionId> {
        self.item.as_ref().map(ItemRecord::id)
    }
}

pub(crate) fn resolve(engine: &Inner, source: &UpdateSource, job: &JobContext) -> Result<Target> {
    match source {
        UpdateSource::Version { item, build } => version(engine, *item, *build, job),
        UpdateSource::Profile { item, profile } => switch(engine, *item, *profile, job),
        UpdateSource::Restore { item } => restore(engine, *item),
        UpdateSource::Patch { file, folder } => patch(engine, file, folder, job),
    }
}

fn not_scanned() -> Error {
    Error::new(ErrorKind::NotPossible, "this folder has not been scanned yet")
}

fn usable(engine: &Inner, id: CollectionId) -> Result<ItemRecord> {
    let item = items::find(engine, id)?;
    items::check_usable(engine, &item)?;
    // An installed folder that is gone must not be created again somewhere else.
    if item.installation.base_build.is_some() && !item.is_present() {
        let message = format!("{} is not there any more", item.path().display());
        return Err(Error::new(ErrorKind::NotFound, message));
    }
    Ok(item)
}

/// The item's own part of a target, for a `base` it shall have.
fn for_item(
    engine: &Inner,
    item: ItemRecord,
    base: Arc<Manifest>,
    profile: Option<ProfileId>,
    job: &JobContext,
) -> Result<Target> {
    let composed = packages::compose(engine, &item, &base, profile, &job.ctx)?;
    let installed = items::applied(engine, &item)?;
    Ok(Target {
        item_name: item.collection.name.clone(),
        root: item.root().to_owned(),
        chunking: item.installation.chunking,
        installed,
        base,
        profile,
        applied: composed.manifest,
        patch: None,
        said: None,
        peers: Vec::new(),
        notes: None,
        dropped: composed.dropped,
        item: Some(item),
    })
}

/// What is said about a build, for the preview.
fn notes(engine: &Inner, id: Option<CollectionId>, build: BuildId, more: &[VersionClaim]) -> Result<Option<String>> {
    let mut claims = match id {
        Some(id) => engine.db.claims(id, build)?,
        None => Vec::new(),
    };
    claims.extend_from_slice(more);
    Ok(describe(build, &claims).notes.map(|notes| notes.value))
}

fn version(engine: &Inner, id: CollectionId, build: BuildId, job: &JobContext) -> Result<Target> {
    let item = usable(engine, id)?;
    let base = match items::manifest(engine, &item, build)? {
        Some(list) => list,
        None => sharing::fetch_manifest(engine, id, build, &job.ctx)?,
    };
    let profile = item.installation.active_profile;
    let mut target = for_item(engine, item, base, profile, job)?;
    target.peers = sharing::sources(engine, id, build)?;
    target.notes = notes(engine, Some(id), build, &[])?;
    Ok(target)
}

/// The recorded base version, which switching add-ons and restoring keep.
fn current_base(engine: &Inner, item: &ItemRecord) -> Result<Arc<Manifest>> {
    items::base(engine, item)?.ok_or_else(not_scanned)
}

fn switch(engine: &Inner, id: CollectionId, profile: Option<ProfileId>, job: &JobContext) -> Result<Target> {
    let item = usable(engine, id)?;
    let base = current_base(engine, &item)?;
    let build = base.build_id();
    let mut target = for_item(engine, item, base, profile, job)?;
    target.peers = sharing::sources(engine, id, build)?;
    Ok(target)
}

/// Puts back what was recorded, not what the profile would give now.
fn restore(engine: &Inner, id: CollectionId) -> Result<Target> {
    let item = usable(engine, id)?;
    let base = current_base(engine, &item)?;
    let applied = items::applied(engine, &item)?.ok_or_else(not_scanned)?;
    let peers = sharing::sources(engine, id, base.build_id())?;
    Ok(Target {
        item_name: item.collection.name.clone(),
        root: item.root().to_owned(),
        chunking: item.installation.chunking,
        installed: Some(applied.clone()),
        base,
        profile: item.installation.active_profile,
        applied,
        patch: None,
        said: None,
        peers,
        notes: None,
        dropped: Vec::new(),
        item: Some(item),
    })
}

fn patch(engine: &Inner, file: &std::path::Path, folder: &std::path::Path, job: &JobContext) -> Result<Target> {
    let patch = Arc::new(PatchFile::open(file)?);
    let base = Arc::new(patch.target().clone());
    let build = base.build_id();
    let found = items::at(engine, folder)?;
    let said = statements(engine, patch.header(), found.as_ref().map(ItemRecord::id))?;
    let mut target = match found {
        Some(found) => {
            let item = usable(engine, found.id())?;
            let scope = items::scope(engine, &item)?;
            if let Some(left_out) = base.files.iter().find(|file| !scope.is_tracked(&file.path)) {
                let message = format!("the patch contains files that this item leaves out, such as {}", left_out.path);
                return Err(Error::new(ErrorKind::NotPossible, message));
            }
            let (id, profile) = (item.id(), item.installation.active_profile);
            let mut target = for_item(engine, item, base, profile, job)?;
            target.peers = sharing::sources(engine, id, build)?;
            target.notes = notes(engine, Some(id), build, &said.all())?;
            target
        }
        None => {
            let root = items::add::check_outside(engine, folder)?;
            if !root.is_dir() {
                return Err(Error::new(ErrorKind::NotFound, "the folder to patch is not there"));
            }
            Target {
                item: None,
                item_name: root.file_name().map_or_else(|| "Folder".into(), |name| name.to_string_lossy().into_owned()),
                chunking: base.chunking,
                installed: None,
                applied: base.clone(),
                profile: None,
                patch: None,
                said: None,
                peers: Vec::new(),
                notes: notes(engine, None, build, &said.all())?,
                dropped: Vec::new(),
                base,
                root,
            }
        }
    };
    target.patch = Some(patch);
    target.said = Some(said);
    Ok(target)
}
