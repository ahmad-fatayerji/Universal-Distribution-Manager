use crate::*;

/// "Keep previous versions".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum RetentionPolicy {
    #[default]
    LatestOnly,
    KeepPrevious,
    KeepLast(u32),
    KeepAll,
    /// Only versions the user pinned.
    PinnedOnly,
    /// Newest first until the limit is reached. Pinned versions always stay.
    Budget {
        max_bytes: u64,
    },
    /// Remember version information but not the old files.
    ListOnly,
}

#[derive(Debug, Clone, Default)]
pub struct StorageOverview {
    pub items: Vec<ItemStorage>,
    /// Version information, settings and indexes.
    pub database_bytes: u64,
    /// Leftovers and partial downloads that can be removed safely.
    pub temporary_bytes: u64,
    pub reclaimable_bytes: u64,
    pub disk_free: u64,
    pub disk_total: u64,
}

#[derive(Debug, Clone)]
pub struct ItemStorage {
    pub id: CollectionId,
    pub name: String,
    /// The user's own files.
    pub installed_bytes: u64,
    /// Size on disk of what kept versions and profiles add.
    pub history_bytes: u64,
    pub profile_bytes: u64,
    /// What the kept versions would take as full copies.
    pub logical_history_bytes: u64,
    pub kept_versions: u32,
}

#[derive(Debug, Clone, Default)]
pub struct CleanupPreview {
    pub freed_bytes: u64,
    /// Item name and version label of everything that would no longer be
    /// restorable.
    pub removed_versions: Vec<(String, String)>,
    pub temporary_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct ProfileInfo {
    pub id: ProfileId,
    pub name: String,
    pub is_active: bool,
    pub added: u64,
    pub replaced: u64,
    pub removed: u64,
    pub stored_bytes: u64,
    /// Set when the item was updated since the profile was made.
    pub conflict: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CreateProfile {
    pub item: CollectionId,
    pub name: String,
    pub from: ProfileSource,
}

#[derive(Debug, Clone)]
pub enum ProfileSource {
    /// The item's folder as it is now, compared with the installed version.
    CurrentChanges,
    /// A modified copy elsewhere.
    Folder(std::path::PathBuf),
}
