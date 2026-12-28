//! How large a patch would be, from the two file lists alone.

use std::path::Path;
use std::sync::Arc;

use udm_api::{PatchBase, PatchEstimate, PatchTarget};
use udm_core::{BuildId, CollectionId, Manifest, Result};

use crate::{Inner, items, versions};

/// What a file and a block take in a list: their hash and a few numbers. The
/// paths hardly count once they are compressed, hashes cannot be.
const LISTED_FILE: u64 = 42;
const LISTED_BLOCK: u64 = 36;

/// How a version differs from another one.
pub(crate) struct Difference {
    /// Files that moved count as removed and as added, as a list shows them.
    pub changed_files: u64,
    pub added_files: u64,
    pub removed_files: u64,
    /// The content that has to come from elsewhere.
    pub new_bytes: u64,
}

/// Uses the plan by which patches are made and updates are done, so that all of
/// them agree on what is new. It reads no file.
pub(crate) fn compare(old: &Manifest, new: &Manifest) -> Result<Difference> {
    let stats = udm_delta::plan(old, new)?.stats;
    Ok(Difference {
        changed_files: stats.modified_files,
        added_files: stats.added_files + stats.moved_files,
        removed_files: stats.removed_files + stats.moved_files,
        new_bytes: stats.needed_bytes,
    })
}

/// What the list of a version takes in a patch, which holds all of it however
/// little changed. The hash of a file with one block is that of the block.
fn listed(list: &Manifest) -> u64 {
    let blocks = list.files.iter().map(|file| file.chunks.len() as u64).filter(|blocks| *blocks > 1).sum::<u64>();
    list.files.len() as u64 * LISTED_FILE + blocks * LISTED_BLOCK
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

fn of_version(engine: &Inner, item: CollectionId, build: BuildId) -> Result<Option<Arc<Manifest>>> {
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
    let found = compare(&old, &new)?;
    Ok(Some(PatchEstimate {
        estimated_bytes: found.new_bytes + listed(&new),
        changed_files: found.changed_files,
        added_files: found.added_files,
        removed_files: found.removed_files,
        full_size: new.total_size(),
    }))
}

/// What somebody who has one version of an item would download to get another.
pub(crate) fn download(engine: &Inner, item: CollectionId, from: BuildId, to: BuildId) -> Result<Option<u64>> {
    let (Some(old), Some(new)) = (of_version(engine, item, from)?, of_version(engine, item, to)?) else {
        return Ok(None);
    };
    Ok(Some(compare(&old, &new)?.new_bytes))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use udm_core::{ChunkRef, ChunkingParams, ContentHash, FileEntry, RelPath};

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
        let found = compare(&old, &new).unwrap();
        let took = started.elapsed();
        println!("20,000 files estimated in {took:?}");
        assert_eq!((found.changed_files, found.added_files, found.removed_files), (2_000, 0, 0));
        assert_eq!(found.new_bytes, 2_000 * 65_536);
        // Generous, for a build without optimisation on a busy machine.
        assert!(took.as_millis() < 1_000, "{took:?}");
    }
}
