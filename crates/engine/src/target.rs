//! Turns an [`UpdateSource`] into what a folder should become and where the
//! data for it can come from. Reads no folder content.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use udm_api::{PeerRef, UpdateSource};
use udm_core::version::describe;
use udm_core::{
    BlobRef, BuildId, ChunkingParams, CollectionId, ContentHash, Error, ErrorKind, FileEntry, Manifest, PackageId,
    ProfileId, RelPath, Result, VersionClaim,
};
use udm_patch::PatchFile;

use crate::differences::{Differences, widest};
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
    /// What the folder's files should be now, against which changes by others
    /// are noticed; `None` before the first install and for a folder outside the
    /// library. See [`items::given`].
    pub installed: Option<Arc<Manifest>>,
    /// What is recorded as applied now, if not what `installed` says.
    pub recorded: Option<Arc<Manifest>>,
    /// The version without add-ons after the update.
    pub base: Arc<Manifest>,
    pub profile: Option<ProfileId>,
    /// `base` with the add-ons of `profile`: what is recorded as installed.
    pub applied: Arc<Manifest>,
    /// `base` with the add-ons of `profile`. `applied` differs from it only where
    /// a switch leaves a file of an add-on as its program has changed it.
    pub composed: Arc<Manifest>,
    /// What the files will be. That is `applied`, except that switching add-ons
    /// leaves alone what they do not touch, see [`Target::only_switch`].
    pub files: Arc<Manifest>,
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

    /// Limits a change of add-ons to the files that the add-ons give differently
    /// before and after. Everything else stays as the folder has it in
    /// `managed`, also where a program has written its settings and saves over
    /// what was installed, or removed them: that is none of the add-ons' business,
    /// and what was there before may be nowhere any more.
    pub(crate) fn only_switch(&mut self, managed: &Manifest) -> Result<()> {
        let Some(gave) = &self.installed else { return Ok(()) };
        if let Some(recorded) = &self.recorded {
            self.applied = Arc::new(switched(gave, &self.composed, recorded)?);
        }
        let recorded = self.recorded.as_ref().unwrap_or(gave);
        self.files = if managed.build_id() == recorded.build_id() {
            self.applied.clone()
        } else {
            Arc::new(switched(gave, &self.composed, managed)?)
        };
        Ok(())
    }

    /// Leaves as the folder has them the originals that need one of the blocks in
    /// `missing`, which are nowhere to be had, so that all other files can still
    /// be switched. Returns them with the size they would have had. A file of an
    /// add-on is no original: without it there is nothing to switch to.
    pub(crate) fn leave_as_found(&mut self, managed: &Manifest, missing: &[BlobRef]) -> Result<Vec<(RelPath, u64)>> {
        let missing: HashSet<ContentHash> = missing.iter().map(|blob| blob.hash).collect();
        // A program may have written its file under a name in other case. That
        // one has to stay then, not go with the name that is expected.
        let managed_files: HashMap<String, &FileEntry> =
            managed.files.iter().map(|file| (file.path.collision_key(), file)).collect();
        let mut left = Vec::new();
        let mut files = Vec::with_capacity(self.files.files.len());
        for file in &self.files.files {
            if !file.chunks.iter().any(|chunk| missing.contains(&chunk.hash)) {
                files.push(file.clone());
                continue;
            }
            let found = managed_files.get(&file.path.collision_key()).copied();
            let changes = found.is_none_or(|found| found.hash != file.hash);
            let is_original = self.base.file(&file.path).is_some_and(|original| original.hash == file.hash);
            if changes && is_original {
                left.push((file.path.clone(), file.size));
                files.extend(found.cloned());
            } else {
                files.push(file.clone());
            }
        }
        self.files = Arc::new(Manifest::new(widest(&[&self.files, managed]), files, self.files.empty_dirs.clone())?);
        Ok(left)
    }
}

/// `after` where it differs from `before`, and `found` everywhere else.
fn switched(before: &Manifest, after: &Manifest, found: &Manifest) -> Result<Manifest> {
    let different = Differences::between(before, after);
    let kept = found.files.iter().filter(|file| !different.contains(&file.path));
    let files: Vec<FileEntry> = kept.chain(different.sides().filter_map(|(_, after)| after)).cloned().collect();

    let dirs = |list: &Manifest| -> HashSet<String> { list.empty_dirs.iter().map(RelPath::collision_key).collect() };
    let (old, new) = (dirs(before), dirs(after));
    let stays = |dir: &RelPath| {
        let key = dir.collision_key();
        old.contains(&key) == new.contains(&key)
    };
    let kept = found.empty_dirs.iter().filter(|dir| stays(dir));
    let mut empty_dirs: Vec<RelPath> = kept.chain(after.empty_dirs.iter().filter(|dir| !stays(dir))).cloned().collect();
    if !empty_dirs.is_empty() {
        // A folder is only listed while it is empty.
        let occupied: HashSet<String> =
            files.iter().flat_map(|file| file.path.ancestors()).map(|dir| dir.collision_key()).collect();
        empty_dirs.retain(|dir| !occupied.contains(&dir.collision_key()));
    }
    Manifest::new(widest(&[found, after]), files, empty_dirs)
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
    let installed = items::given(engine, &item)?;
    let differs = item.installation.given_build.is_some();
    let recorded = if differs { items::applied(engine, &item)? } else { None };
    Ok(Target {
        item_name: item.collection.name.clone(),
        root: item.root().to_owned(),
        chunking: item.installation.chunking,
        installed,
        recorded,
        base,
        profile,
        files: composed.manifest.clone(),
        applied: composed.manifest.clone(),
        composed: composed.manifest,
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
    let composed = items::given(engine, &item)?.ok_or_else(not_scanned)?;
    Ok(Target {
        item_name: item.collection.name.clone(),
        root: item.root().to_owned(),
        chunking: item.installation.chunking,
        installed: Some(applied.clone()),
        recorded: None,
        composed,
        base,
        profile: item.installation.active_profile,
        files: applied.clone(),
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
                recorded: None,
                composed: base.clone(),
                files: base.clone(),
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

#[cfg(test)]
mod tests {
    use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};

    use super::*;

    /// A version from somebody who cuts files into larger blocks than this item.
    #[test]
    fn a_switch_takes_files_that_are_cut_into_larger_blocks() {
        let large = ChunkingParams::with_average(64 * 1024);
        let folder = Tree::new().file("app.exe", random_bytes(1, 200_000)).file("save.dat", "level 7");
        let after = Tree::new().file("app.exe", random_bytes(2, 300_000)).manifest(large);
        let before = folder.clone().without("save.dat").manifest(TEST_CHUNKING);
        assert!(after.files[0].chunks.iter().any(|chunk| chunk.len > TEST_CHUNKING.max));

        let result = switched(&before, &after, &folder.manifest(TEST_CHUNKING)).unwrap();
        let expected = folder.file("app.exe", random_bytes(2, 300_000)).manifest(large);
        assert_eq!(result.build_id(), expected.build_id());
    }
}
