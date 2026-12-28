use std::path::PathBuf;

use crate::*;

/// Where a new state for an item comes from. Receiving someone's version, going
/// back to a kept one and switching profile are the same operation with a
/// different source, and share preview and recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateSource {
    /// `folder` is a library item or a folder that is not in the library yet.
    Patch { file: PathBuf, folder: PathBuf },
    /// Any known version, kept on this device or offered by others. Newer,
    /// older and unrelated versions are all fine; the user decides.
    Version { item: CollectionId, build: BuildId },
    /// Applies the profile's enabled add-ons to the installed version. `None`
    /// returns to the original, unmodified files.
    Profile { item: CollectionId, profile: Option<ProfileId> },
    /// Undo local modifications to tracked files.
    Restore { item: CollectionId },
}

/// Identifies one preview held by the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PreviewId(pub u64);

#[derive(Debug, Clone)]
pub struct UpdatePreview {
    pub id: PreviewId,
    pub source: UpdateSource,
    pub item_name: String,
    /// What is installed now and what will be installed: always show both.
    pub from: VersionLabel,
    pub to: VersionLabel,
    /// `to` compared with `from`; `Newer` means `to` is newer.
    pub relationship: Relationship,
    pub notes: Option<String>,
    /// Devices that can supply data. Empty when everything is local.
    pub sources: Vec<PeerRef>,

    /// Bytes to obtain from elsewhere. Zero when everything is on this device.
    pub download_bytes: u64,
    /// Size of the complete new version, for an honest comparison.
    pub full_size: u64,
    pub reused_bytes: u64,
    pub estimated_seconds: Option<u64>,

    pub disk: DiskNeeds,
    pub added: ChangeList,
    pub modified: ChangeList,
    pub removed: ChangeList,
    pub moved: ChangeList,
    /// Add-ons of the active profile that do not fit the new version. They will
    /// be switched off and stay stored.
    pub dropped_packages: Vec<String>,
    pub conflicts: Vec<Conflict>,
    /// Names of running programs that hold affected files open.
    pub blocked_by: Vec<String>,
    /// What the item's retention setting implies; the user may override it.
    pub keep_previous_default: bool,
    /// Data that no reachable device currently offers. Not empty means the
    /// install cannot start yet.
    pub unavailable_bytes: u64,
}

impl UpdatePreview {
    /// Identical content: nothing to transfer and nothing to install.
    pub fn is_same_version(&self) -> bool {
        self.relationship == Relationship::Same
    }
    pub fn can_install(&self) -> bool {
        self.blocked_by.is_empty() && self.unavailable_bytes == 0 && self.disk.is_sufficient()
    }
}

/// Three different things that must not be added together or confused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiskNeeds {
    /// Needed only while the update runs.
    pub peak_temporary: u64,
    /// Change in the folder's own size afterwards. May be negative.
    pub final_change: i64,
    /// Extra space if the previous version is kept.
    pub kept_history: u64,
    pub available: u64,
}

impl DiskNeeds {
    pub fn is_sufficient(&self) -> bool {
        let growth = u64::try_from(self.final_change).unwrap_or(0);
        self.peak_temporary.max(growth).saturating_add(self.kept_history) <= self.available
    }
}

#[derive(Debug, Clone, Default)]
pub struct ChangeList {
    pub count: u64,
    pub bytes: u64,
    /// At most a few hundred, for display.
    pub examples: Vec<RelPath>,
}

/// A tracked file whose local content is neither the old nor the new version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub path: RelPath,
    pub reason: ConflictReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictReason {
    /// The user or another program edited it.
    ModifiedLocally,
    /// The new version adds a file where an untracked one already exists.
    UntrackedInTheWay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConflictChoice {
    /// Refuse to install while there are conflicts. The default.
    #[default]
    Stop,
    /// Install the new version and keep each local file beside it, renamed.
    KeepCopies,
    Overwrite,
}

#[derive(Debug, Clone)]
pub struct InstallRequest {
    pub preview: PreviewId,
    pub keep_previous: bool,
    pub conflicts: ConflictChoice,
}

#[derive(Debug, Clone)]
pub struct InterruptedUpdate {
    pub id: TransactionId,
    pub item: Option<CollectionId>,
    pub item_name: String,
    pub path: PathBuf,
    pub started: UnixTime,
    pub can_continue: bool,
    pub can_restore: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryAction {
    Continue,
    Restore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Preset {
    Fast,
    #[default]
    Balanced,
    /// "Smallest download".
    MaximumSavings,
}

#[derive(Debug, Clone)]
pub struct CreatePatch {
    /// Folder that contains the new version.
    pub new_folder: PathBuf,
    pub base: PatchBase,
    pub output: PathBuf,
    pub preset: Preset,
    pub label: Option<String>,
    pub notes: String,
}

#[derive(Debug, Clone)]
pub enum PatchBase {
    OldFolder(PathBuf),
    /// Exported version information; the old files are not needed.
    FileList(PathBuf),
    KnownVersion {
        item: CollectionId,
        build: BuildId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchSummary {
    pub path: PathBuf,
    pub patch_bytes: u64,
    pub full_size: u64,
    pub changed_files: u64,
}

#[derive(Debug, Clone)]
pub struct PatchInfo {
    pub path: PathBuf,
    pub patch_bytes: u64,
    pub full_size: u64,
    pub label: Option<String>,
    pub notes: String,
    /// Set only when a signature was present and valid.
    pub publisher: Option<DeviceId>,
    pub from_build: BuildId,
    pub to_build: BuildId,
    pub added: u64,
    pub modified: u64,
    pub removed: u64,
    pub moved: u64,
    /// Library items this patch applies to as they are now.
    pub matches: Vec<CollectionId>,
}
