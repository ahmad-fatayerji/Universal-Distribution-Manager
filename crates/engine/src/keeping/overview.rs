//! What takes how much space.

use std::fs;

use udm_api::{ItemStorage, StorageOverview};
use udm_core::Result;
use udm_storage::Owner;

use super::cleanup::reclaimable;
use crate::Inner;
use crate::items;

pub(crate) fn storage_overview(engine: &Inner) -> Result<StorageOverview> {
    let store = engine.store()?;
    let usage = items::usage(engine);
    let size_of = |build| Ok::<_, udm_core::Error>(engine.db.build_totals(build)?.map_or(0, |totals| totals.0));
    let mut items = Vec::new();
    for item in items::records(engine)? {
        let id = item.id();
        let installation = &item.installation;
        let mut logical_history_bytes = 0u64;
        let mut kept_versions = 0;
        let replaced = items::replaced(engine, &item);
        for kept in engine.db.kept_versions(id)? {
            if Some(kept.build) == installation.base_build || replaced.contains(&kept.build) {
                continue;
            }
            logical_history_bytes = logical_history_bytes.saturating_add(size_of(kept.build)?);
            kept_versions += 1;
        }
        let stored = usage.collections.get(&id);
        // Finished, or as far as it is by now.
        let copy = engine.db.safety_copy(id)?;
        let copied = copy.copied.and_then(|copied| stored?.versions.iter().find(|version| version.build == copied));
        let gathered = copy.gathering.map(|(_, by)| store.owned_bytes(Owner::Transaction(by))).transpose()?;
        items.push(ItemStorage {
            id,
            name: item.collection.name.clone(),
            installed_bytes: installation.applied_build.map(size_of).transpose()?.unwrap_or(0),
            history_bytes: stored.map_or(0, |stored| stored.history_bytes),
            profile_bytes: stored.map_or(0, |stored| stored.profile_bytes),
            copy_bytes: copied.map_or(0, |version| version.stored_bytes).max(gathered.unwrap_or(0)),
            logical_history_bytes,
            kept_versions,
        });
    }
    let freed = reclaimable(engine)?;
    let folder = store.folder();
    let cache_bytes = fs::metadata(engine.config.cache_path()).map_or(0, |found| found.len());
    Ok(StorageOverview {
        items,
        database_bytes: engine.db.size_on_disk().saturating_add(cache_bytes),
        temporary_bytes: freed.temporary,
        reclaimable_bytes: freed.total,
        disk_free: udm_platform::free_space(&folder)?,
        disk_total: udm_platform::volume_size(&folder)?,
    })
}
