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
    /// `None` for a new or empty folder.
    pub from: Option<VersionLabel>,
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
    /// From the speeds measured on this device by earlier installs; `None`
    /// until there are any that apply.
    pub estimated_seconds: Option<u64>,

    pub disk: DiskNeeds,
    pub added: ChangeList,
    pub modified: ChangeList,
    pub removed: ChangeList,
    pub moved: ChangeList,
    /// Files that a change of add-ons cannot put back as they were, because the
    /// original is not on this device and nobody offers it. They stay as they
    /// are, and all others are switched. A launcher's own check of the files is
    /// the way to get them again.
    pub not_restored: ChangeList,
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
    pub fn can_install(&self, keep_previous: bool) -> bool {
        self.blocked_by.is_empty() && self.unavailable_bytes == 0 && self.disk.is_sufficient(keep_previous)
    }
}

/// Three different things that must not be added together or confused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiskNeeds {
    /// Needed only while the update runs.
    pub peak_temporary: u64,
    /// Change in the folder's own size afterwards. May be negative.
    pub final_change: i64,
    /// Extra space if the previous version is kept, whether or not that is the
    /// default. Zero for a restore or a change of profile, where the version
    /// stays the same.
    pub kept_history: u64,
    pub available: u64,
}

impl DiskNeeds {
    pub fn is_sufficient(&self, keep_previous: bool) -> bool {
        let growth = u64::try_from(self.final_change).unwrap_or(0);
        let kept = if keep_previous { self.kept_history } else { 0 };
        self.peak_temporary.max(growth).saturating_add(kept) <= self.available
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
    /// What people get by applying the patch.
    pub new: PatchTarget,
    /// What they have now.
    pub base: PatchBase,
    pub output: PathBuf,
    pub preset: Preset,
    pub label: Option<String>,
    pub notes: String,
}

/// Both sides of a patch can be any two versions on this PC: folders, or
/// versions of a library item whose files are here, installed or kept.
///
/// The folder of a library item stands for the version of that item that it
/// holds: without add-ons, and without files that the user put beside it. A
/// patch of a [`Self::KnownVersion`] holds exactly that version. If files of it
/// were changed since and no copy is kept, the job fails with
/// [`udm_core::ErrorKind::NotPossible`] and says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchTarget {
    Folder(PathBuf),
    KnownVersion { item: CollectionId, build: BuildId },
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// Set only when a signature was present and valid. The name is empty for a
    /// device that is neither a friend nor in one of the groups.
    pub publisher: Option<PeerRef>,
    pub from_build: BuildId,
    pub to_build: BuildId,
    pub added: u64,
    pub modified: u64,
    pub removed: u64,
    pub moved: u64,
    /// Library items this patch applies to as they are now.
    pub matches: Vec<CollectionId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_for_the_previous_version_counts_only_if_it_is_kept() {
        let disk = DiskNeeds { peak_temporary: 60, final_change: -10, kept_history: 50, available: 100 };
        assert!(disk.is_sufficient(false));
        assert!(!disk.is_sufficient(true));
        assert!(!DiskNeeds { final_change: 101, ..disk }.is_sufficient(false));
    }
}
