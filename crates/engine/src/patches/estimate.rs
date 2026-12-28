//! How large a patch would be, from the two file lists alone.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use udm_api::{PatchBase, PatchEstimate, PatchTarget};
use udm_core::{ContentHash, Manifest, OpContext, RelPath, Result};

use crate::{Inner, items, versions};

/// What `new` has that `old` does not. A file that moved counts as removed and
/// added, though none of its content is new.
pub(crate) fn between(old: &Manifest, new: &Manifest, ctx: &OpContext) -> Result<PatchEstimate> {
    let mut before: HashMap<&RelPath, ContentHash> = old.files.iter().map(|file| (&file.path, file.hash)).collect();
    let mut known: HashSet<ContentHash> = old.files.iter().flat_map(|file| &file.chunks).map(|c| c.hash).collect();
    let mut found = PatchEstimate {
        estimated_bytes: 0,
        changed_files: 0,
        added_files: 0,
        removed_files: 0,
        full_size: new.total_size(),
    };
    for file in &new.files {
        ctx.check()?;
        match before.remove(&file.path) {
            Some(hash) if hash == file.hash => continue,
            Some(_) => found.changed_files += 1,
            None => found.added_files += 1,
        }
        let added = file.chunks.iter().filter(|chunk| known.insert(chunk.hash));
        found.estimated_bytes += added.map(|chunk| u64::from(chunk.len)).sum::<u64>();
    }
    found.removed_files = before.len() as u64;
    Ok(found)
}

/// The list of what a folder holds, if it is the folder of an item that has not
/// changed since it was last looked at. Nothing is read.
fn of_folder(engine: &Inner, path: &Path) -> Result<Option<Arc<Manifest>>> {
    let Some(item) = items::at(engine, path)? else { return Ok(None) };
    let unchanged = versions::measure::folder_content(engine, Some(&item)) == item.installation.applied_build;
    if !item.is_present() || !unchanged || item.installation.applied_build.is_none() {
        return Ok(None);
    }
    // Without add-ons, as a patch is made.
    items::base(engine, &item)
}

fn of_version(engine: &Inner, item: udm_core::CollectionId, build: udm_core::BuildId) -> Result<Option<Arc<Manifest>>> {
    items::manifest(engine, &items::find(engine, item)?, build)
}

fn of_base(engine: &Inner, base: PatchBase) -> Result<Option<Arc<Manifest>>> {
    match base {
        PatchBase::OldFolder(path) => of_folder(engine, &path),
        PatchBase::FileList(path) => Ok(Some(Arc::new(udm_manifest::file_list::read(&path)?.manifest))),
        PatchBase::KnownVersion { item, build } => of_version(engine, item, build),
    }
}

fn of_target(engine: &Inner, new: PatchTarget) -> Result<Option<Arc<Manifest>>> {
    match new {
        PatchTarget::Folder(path) => of_folder(engine, &path),
        PatchTarget::KnownVersion { item, build } => of_version(engine, item, build),
    }
}

/// `None` if a list is not at hand.
pub(crate) fn estimate(engine: &Inner, base: PatchBase, new: PatchTarget) -> Result<Option<PatchEstimate>> {
    let (Some(old), Some(new)) = (of_base(engine, base)?, of_target(engine, new)?) else { return Ok(None) };
    between(&old, &new, &OpContext::detached()).map(Some)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use udm_core::{ChunkRef, ChunkingParams, FileEntry};

    use super::*;

    /// A version of 20,000 files of three blocks, a tenth of which `changed`
    /// makes different.
    fn list(changed: bool) -> Manifest {
        let block = |seed: u64| ChunkRef { hash: ContentHash::of(&seed.to_le_bytes()), len: 65_536 };
        let files = (0..20_000u64).map(|n| {
            let other = u64::from(changed && n % 10 == 0) * 1_000_000;
            FileEntry {
                path: RelPath::parse(&format!("data/{:03}/file{n:05}.bin", n / 100)).unwrap(),
                size: 3 * 65_536,
                hash: ContentHash::of(&(n + other).to_be_bytes()),
                chunks: vec![block(n * 3), block(n * 3 + 1), block(n * 3 + 2 + other)],
                attributes: Default::default(),
            }
        });
        Manifest { chunking: ChunkingParams::DEFAULT, files: files.collect(), empty_dirs: Vec::new() }
    }

    #[test]
    fn a_large_folder_is_estimated_while_the_list_is_followed() {
        let (old, new) = (list(false), list(true));
        let started = Instant::now();
        let found = between(&old, &new, &OpContext::detached()).unwrap();
        let took = started.elapsed();
        println!("20,000 files estimated in {took:?}");
        assert_eq!((found.changed_files, found.added_files, found.removed_files), (2_000, 0, 0));
        assert_eq!(found.estimated_bytes, 2_000 * 65_536);
        // Generous, for a build without optimisation on a busy machine.
        assert!(took.as_millis() < 1_000, "{took:?}");
    }
}
