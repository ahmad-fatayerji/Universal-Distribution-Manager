use std::path::PathBuf;

use crate::*;

#[derive(Debug, Clone)]
pub struct LibraryItem {
    pub id: CollectionId,
    pub name: String,
    pub path: PathBuf,
    pub status: ItemStatus,
    /// The installed version. `None` until the first scan has finished.
    pub version: Option<VersionLabel>,
    pub size: u64,
    pub file_count: u64,
    /// Extra space used by kept versions and profiles.
    pub history_bytes: u64,
    pub active_profile: Option<String>,
    pub shared_with: u32,
    /// "Steam" and so on. A hint, never required.
    pub origin: Option<String>,
    pub active_job: Option<JobId>,
    pub last_changed: UnixTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemStatus {
    /// First scan has not finished.
    Preparing,
    /// Nothing else is on offer.
    Ready,
    /// Somebody offers a different build. It is called newer only when
    /// `relationship` says so; which one to use is the user's choice.
    OtherVersionAvailable {
        version: VersionLabel,
        relationship: Relationship,
        download_bytes: Option<u64>,
    },
    /// Files differ from the installed version, for example after a launcher
    /// update. Offer to record it as a new version or to restore.
    ChangedLocally,
    /// An update was interrupted and needs a decision.
    NeedsRecovery,
    /// The folder is not where it was.
    Missing,
    Busy,
}

#[derive(Debug, Clone)]
pub struct ItemDetail {
    pub item: LibraryItem,
    pub retention: RetentionPolicy,
    pub copy: CopyState,
    /// The same list as [`Backend::versions`].
    pub versions: Vec<VersionInfo>,
    pub profiles: Vec<ProfileInfo>,
    pub shared_with: Vec<Audience>,
    pub following: Option<Following>,
    pub last_checked: Option<UnixTime>,
    /// How the folder differs from the installed version. `None` while it does
    /// not, or before a comparison has said how.
    pub changes: Option<LocalChanges>,
}

/// What differs from the installed version, such as after a launcher update or
/// because the program writes its settings and saves into its own folder.
#[derive(Debug, Clone, Default)]
pub struct LocalChanges {
    /// Changed, added and removed files. The examples begin with those that
    /// `leave_out` would not leave out, so if the first one is, all are.
    pub files: ChangeList,
    /// Up to three patterns to leave out, such as `users/**`. Only suggestions:
    /// never programs or libraries, and never applied by themselves.
    pub leave_out: Vec<String>,
    /// The launcher, if it says that it has updated the program since the
    /// version was recorded.
    pub updated_by: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AddFolder {
    /// A folder or a single file.
    pub path: PathBuf,
    pub name: String,
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct FolderSuggestion {
    pub path: PathBuf,
    pub name: String,
    pub is_file: bool,
    /// Not there yet, or a folder without anything in it.
    pub is_empty: bool,
    pub origin: Option<String>,
    pub already_added: Option<CollectionId>,
    /// Patterns worth offering because matching files exist. Off by default.
    pub suggested_exclusions: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct DiscoveredGame {
    pub name: String,
    pub path: PathBuf,
    pub launcher: String,
    pub launcher_version: Option<String>,
    pub already_added: bool,
}

/// What is and is not part of an item.
#[derive(Debug, Clone, Default)]
pub struct FileScope {
    pub tracked_files: u64,
    pub tracked_bytes: u64,
    pub patterns: Vec<String>,
    /// Up to a few hundred examples; `excluded_files` is the full count.
    pub excluded_examples: Vec<RelPath>,
    pub excluded_files: u64,
    /// Links and special files that cannot be tracked, with a reason.
    pub unsupported: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckReport {
    pub checked_files: u64,
    pub checked_bytes: u64,
    pub modified: Vec<RelPath>,
    pub missing: Vec<RelPath>,
    /// Present but not part of the version. Informational.
    pub extra: Vec<RelPath>,
}

impl CheckReport {
    pub fn is_healthy(&self) -> bool {
        self.modified.is_empty() && self.missing.is_empty()
    }
}
