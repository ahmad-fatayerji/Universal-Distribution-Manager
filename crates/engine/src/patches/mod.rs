//! Creating and inspecting patch files and version information files.

mod create;
pub(crate) mod estimate;
mod file_list;
mod statements;
mod version_files;

use std::collections::HashSet;
use std::path::Path;

use udm_api::PatchInfo;
use udm_core::version::describe;
use udm_core::{BuildId, CollectionId, Error, ErrorKind, FilePlan, RelPath, Result, VersionClaim};
use udm_patch::PatchFile;

use crate::items::{self, paths};
use crate::{Inner, sharing};

pub(crate) use create::create_patch;
pub(crate) use file_list::export_file_list;
pub(crate) use statements::{Statements, statements};

/// What is known here about a version, for a file that may go to anybody. Who
/// contributed it is left out: the devices of friends are not the user's to give
/// away, and nobody could check it.
fn claims_for_others(engine: &Inner, id: CollectionId, build: BuildId) -> Result<Vec<VersionClaim>> {
    let claims = engine.db.claims(id, build)?;
    Ok(claims.into_iter().map(|claim| VersionClaim { contributor: None, ..claim }).collect())
}

/// Whether a file that is about to be written would lie in this folder, however
/// either is spelled. There it would become part of what the folder holds.
pub(crate) fn lies_in(output: &Path, folder: &Path) -> bool {
    // The file does not exist yet, so only its folder can be resolved.
    paths::key(folder).contains(&paths::key(output.parent().unwrap_or(output)))
        || paths::key(folder) == paths::key(output)
}

#[derive(Default)]
struct Counts {
    added: u64,
    modified: u64,
    removed: u64,
    moved: u64,
}

/// What the patch changes, counted against its base version if that is known
/// here. The statistics inside the file are only its maker's claim.
fn counts(engine: &Inner, patch: &PatchFile) -> Result<Counts> {
    let plan = patch.base_plan();
    if let Some(base) = engine.db.manifest(patch.header().base, None)?
        && plan.validate(&base, patch.target()).is_ok()
    {
        let stats = udm_delta::stats(plan, &base, patch.target());
        return Ok(Counts {
            added: stats.added_files,
            modified: stats.modified_files,
            removed: stats.removed_files,
            moved: stats.moved_files,
        });
    }
    // Without the base a new file cannot be told from a changed one; a file
    // copied from a removed one has moved.
    let removed: HashSet<&RelPath> = plan.removals.iter().map(|removal| &removal.path).collect();
    let mut sources = HashSet::new();
    let mut counts = Counts::default();
    for file in &plan.files {
        match file {
            FilePlan::CopyOf { source, .. } if removed.contains(source) && sources.insert(source) => counts.moved += 1,
            _ => counts.modified += 1,
        }
    }
    counts.removed = (removed.len() - sources.len()) as u64;
    Ok(counts)
}

pub(crate) fn inspect_patch(engine: &Inner, path: &Path) -> Result<PatchInfo> {
    let patch = PatchFile::open(path)?;
    let header = patch.header();
    let said = statements(engine, header, None)?;
    let described = describe(header.target, &said.all());
    let counts = counts(engine, &patch)?;
    // Items that have the base version, as far as that is known without reading
    // their folders.
    let matches = items::records(engine)?
        .into_iter()
        .filter(|item| item.installation.base_build == Some(header.base) && item.is_present())
        .map(|item| item.id())
        .collect();
    let patch_bytes = std::fs::metadata(path).map_err(Error::io("could not open", path))?.len();
    if header.base == header.target && !patch.base_plan().files.is_empty() {
        return Err(Error::new(ErrorKind::Malformed, "the patch's instructions are inconsistent"));
    }
    Ok(PatchInfo {
        path: path.to_owned(),
        patch_bytes,
        full_size: patch.target().total_size(),
        label: described.title(),
        notes: described.notes.map(|notes| notes.value).unwrap_or_default(),
        publisher: said.publisher.map(|device| sharing::signer(engine, device)).transpose()?,
        from_build: header.base,
        to_build: header.target,
        added: counts.added,
        modified: counts.modified,
        removed: counts.removed,
        moved: counts.moved,
        matches,
    })
}
