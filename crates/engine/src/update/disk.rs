//! The space an update needs, on the drive of the folder and on the one with the
//! kept versions.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use udm_api::DiskNeeds;
use udm_core::{BuildId, ContentHash, FileEntry, Manifest, Result, TransactionId, UpdatePlan};
use udm_storage::chunk_set;
use udm_storage::retention::RetentionPolicy;
use udm_transactions::{Preflight, space_needed};

use crate::items::{self, ItemRecord};
use crate::target::Target;
use crate::{Inner, keeping};

/// What an update adds to the kept versions.
pub(super) struct History {
    /// Stored whatever the user chooses.
    pub always: u64,
    /// Stored if the replaced version is kept.
    pub previous: u64,
    pub keep_by_default: bool,
}

/// `previous` is the version that is replaced, if one is.
pub(super) fn history(
    engine: &Inner,
    target: &Target,
    managed: &Manifest,
    previous: Option<BuildId>,
) -> Result<History> {
    let Some(item) = &target.item else { return Ok(History { always: 0, previous: 0, keep_by_default: false }) };
    let change = keeping::Change {
        item,
        transaction: TransactionId::new(),
        new_base: &target.base,
        new_applied: &target.applied,
        new_gave: &target.composed,
        keep_previous: true,
    };
    let extra = keeping::extra_space(engine, &change)?;
    let can_keep = previous.is_some() && is_whole(engine, item, managed, &target.applied)?;
    Ok(History {
        always: extra.always,
        previous: if can_keep { extra.if_kept } else { 0 },
        keep_by_default: can_keep && asks_to_keep(engine, item, previous)?,
    })
}

fn asks_to_keep(engine: &Inner, item: &ItemRecord, previous: Option<BuildId>) -> Result<bool> {
    let pinned = engine.db.kept_versions(item.id())?.iter().any(|k| Some(k.build) == previous && k.pinned);
    Ok(pinned
        || engine.db.safety_copy(item.id())?.keep
        || matches!(
            item.collection.retention,
            RetentionPolicy::KeepPrevious
                | RetentionPolicy::KeepLast(_)
                | RetentionPolicy::KeepAll
                | RetentionPolicy::Budget { .. }
        ))
}

/// Whether every file of the installed version can still be had: a version of
/// which the user changed files cannot be kept.
fn is_whole(engine: &Inner, item: &ItemRecord, managed: &Manifest, applied: &Manifest) -> Result<bool> {
    let Some(previous) = items::base(engine, item)? else { return Ok(false) };
    let mut here = chunk_set(managed);
    here.extend(chunk_set(applied));
    let missing: HashSet<ContentHash> =
        engine.store()?.missing_blobs(&previous, &here)?.iter().map(|blob| blob.hash).collect();
    if missing.is_empty() {
        return Ok(true);
    }
    let files: HashSet<ContentHash> = managed.files.iter().chain(&applied.files).map(|file| file.hash).collect();
    let lost =
        |file: &FileEntry| !files.contains(&file.hash) && file.chunks.iter().any(|chunk| missing.contains(&chunk.hash));
    Ok(!previous.files.iter().any(lost))
}

/// The folder, or the nearest one above it that exists.
pub(super) fn existing(engine: &Inner, root: &Path) -> PathBuf {
    let folder = root.ancestors().find(|folder| folder.is_dir());
    folder.unwrap_or(&engine.config.data_dir).to_owned()
}

/// The space for `plan`, with `downloads` bytes that land in the store first.
pub(super) fn needs(
    engine: &Inner,
    target: &Target,
    plan: &UpdatePlan,
    room: &Preflight,
    downloads: u64,
    history: &History,
) -> Result<DiskNeeds> {
    // As the transaction will count, or it would refuse what was promised.
    let rebuilding = if plan.is_noop() { 0 } else { space_needed(room.staging_bytes, plan.files.len()) };
    let stored = downloads.saturating_add(history.always);
    let store_free = if stored.saturating_add(history.previous) == 0 {
        None
    } else {
        let store = engine.store()?.folder();
        let same = udm_platform::same_volume(&store, &existing(engine, &target.root))?;
        if same { None } else { Some(udm_platform::free_space(&store)?) }
    };
    Ok(on_drives(rebuilding, room.final_change, room.available, stored, history.previous, store_free))
}

/// The facts are about one drive. `store_free` is given when the kept versions
/// are on another one: then they are about that drive if it is the one without
/// enough space, and otherwise about the folder's.
fn on_drives(
    rebuilding: u64,
    final_change: i64,
    folder_free: u64,
    stored: u64,
    previous: u64,
    store_free: Option<u64>,
) -> DiskNeeds {
    let about =
        |peak_temporary, available| DiskNeeds { peak_temporary, final_change, kept_history: previous, available };
    let Some(store_free) = store_free else { return about(rebuilding.saturating_add(stored), folder_free) };
    if stored.saturating_add(previous) > store_free {
        return about(stored, store_free);
    }
    let on_folder = rebuilding.max(u64::try_from(final_change).unwrap_or(0));
    let enough = on_folder.saturating_add(previous);
    // The history has its place over there and must not hold up an update that
    // just fits here.
    about(rebuilding, if on_folder <= folder_free { folder_free.max(enough) } else { folder_free })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_on_one_drive_is_added_up() {
        let needs = on_drives(100, 50, 160, 10, 50, None);
        assert_eq!((needs.peak_temporary, needs.kept_history, needs.available), (110, 50, 160));
        assert!(needs.is_sufficient(true));
        assert!(!on_drives(100, 50, 159, 10, 50, None).is_sufficient(true));
    }

    #[test]
    fn each_of_two_drives_needs_room_for_its_own_part() {
        assert!(on_drives(100, 50, 100, 10, 50, Some(60)).is_sufficient(true));
        let folder_full = on_drives(100, 50, 99, 10, 50, Some(1000));
        assert!(!folder_full.is_sufficient(true));
        assert_eq!(folder_full.available, 99);
        let store_full = on_drives(100, 50, 1000, 10, 50, Some(59));
        assert!(!store_full.is_sufficient(true));
        assert_eq!(store_full.available, 59, "the drive that is short");
        // Not keeping the previous version would be enough.
        assert!(DiskNeeds { kept_history: 0, ..store_full }.peak_temporary <= 59);
        assert_eq!(on_drives(100, 50, 5000, 10, 50, Some(1000)).available, 5000, "the true figure where it is enough");
    }
}
