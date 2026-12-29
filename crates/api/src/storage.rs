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

/// The safety copy of an item: everything of the installed version, stored so
/// that it can be gone back to after another program changes the folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CopyState {
    #[default]
    Off,
    Making {
        done_bytes: u64,
        total_bytes: u64,
        /// The newest version that can already be restored.
        complete: Option<VersionLabel>,
    },
    /// All of the installed version is stored.
    Complete(VersionLabel),
    /// Something of what the folder holds is not stored, or cannot be got at.
    Behind { complete: Option<VersionLabel>, why: CopyBehind },
}

/// Why a safety copy is not up to date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyBehind {
    /// The files are not those of the recorded version. Recording what is there
    /// brings the copy up to date.
    FolderChanged,
    /// Waiting for the launcher to finish changing the folder.
    LauncherUpdating,
    /// Waiting for another program to let go of a file, for example a game that
    /// is running.
    FileInUse,
    /// The drive with the folder or with the kept versions is not there. It goes
    /// on by itself when it is.
    NotConnected,
    NotEnoughSpace {
        needed: u64,
        free: u64,
    },
    /// Not made yet, or cancelled.
    NotMade,
    /// The task failed; the task list says how.
    Failed,
}

/// What turning a safety copy on takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyNeeds {
    /// The most it can add, without compression.
    pub bytes: u64,
    /// Free on the drive with the kept versions.
    pub free_bytes: u64,
    /// The folder of the kept versions.
    pub folder: std::path::PathBuf,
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
    /// What the safety copy takes, also one that is not finished. It shares most
    /// of that with the kept versions: a finished one is counted in
    /// `history_bytes` too.
    pub copy_bytes: u64,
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
    /// Items whose safety copy was turned off and would be removed.
    pub removed_copies: Vec<String>,
}

/// A stored set of changes, shown as "Add-on". It is kept on its own, whatever
/// happens to the item's version, and any number of profiles can use it.
#[derive(Debug, Clone)]
pub struct PackageInfo {
    pub id: PackageId,
    pub name: String,
    pub version: Option<String>,
    pub notes: String,
    pub added: u64,
    pub replaced: u64,
    pub removed: u64,
    pub stored_bytes: u64,
    pub fit: PackageFit,
    pub used_by: Vec<ProfileId>,
}

/// Whether an add-on can be used with the installed version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageFit {
    Fits,
    /// Files it was made for are different now. It stays stored but off.
    DoesNotFit {
        examples: Vec<RelPath>,
        count: u64,
    },
    /// Touches licensing, anti-cheat or system files; can never be enabled.
    Protected {
        examples: Vec<RelPath>,
    },
}

/// A named combination of add-ons. The original files are the profile `None`.
#[derive(Debug, Clone)]
pub struct ProfileInfo {
    pub id: ProfileId,
    pub name: String,
    pub is_active: bool,
    /// In order; where two change the same file, the later one wins.
    pub packages: Vec<ProfilePackage>,
    /// The folder does not match the profile's current settings yet. Apply with
    /// [`UpdateSource::Profile`].
    pub needs_apply: bool,
    pub overlaps: Vec<PackageOverlap>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProfilePackage {
    pub package: PackageId,
    pub enabled: bool,
    /// Was enabled, but switched off because it no longer fits after an update.
    pub switched_off_by_update: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageOverlap {
    pub first: PackageId,
    /// Later in the list, so its files are used.
    pub used: PackageId,
    pub files: u64,
    pub examples: Vec<RelPath>,
}

#[derive(Debug, Clone)]
pub struct ImportPackage {
    pub item: CollectionId,
    pub name: String,
    pub from: PackageSource,
    /// Files of the preview that the user does not want in the add-on.
    pub leave_out: Vec<RelPath>,
}

#[derive(Debug, Clone)]
pub struct ImportPreview {
    pub item: CollectionId,
    pub from: PackageSource,
    pub suggested_name: String,
    /// Sorted by path. Empty when nothing is different.
    pub files: Vec<ImportFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportFile {
    pub path: RelPath,
    pub change: ImportChange,
    /// Of the file in the add-on; of the original for a removed one.
    pub bytes: u64,
    /// Looks like a save, a setting, a log or credentials. Leave it out unless
    /// the user includes it.
    pub looks_private: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportChange {
    Added,
    Replaced,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageSource {
    /// A folder whose files are laid over the original ones.
    Folder(std::path::PathBuf),
    /// A complete, modified copy of the item. Missing files count as removed.
    ModifiedCopy(std::path::PathBuf),
    /// What is different in the item's own folder right now.
    CurrentChanges,
    /// An add-on file exported by this app. It is taken as it is: its preview
    /// shows what is inside, and nothing can be left out.
    File(std::path::PathBuf),
}
