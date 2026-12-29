use std::path::PathBuf;

use crate::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JobKind {
    Scan,
    Check,
    Preview,
    /// Installing an update from a friend or group.
    Download,
    /// Serving data to others.
    Upload,
    InstallPatch,
    SwitchVersion,
    SwitchProfile,
    CreatePatch,
    ImportPackage,
    Share,
    CleanUp,
    /// Making or completing the safety copy of an item.
    KeepCopy,
    Recovery,
    Invitation,
    Export,
    AppUpdate,
}

impl JobKind {
    /// Belongs on the Transfers page (as opposed to only on the item).
    pub fn is_transfer(self) -> bool {
        matches!(self, Self::Download | Self::Upload | Self::InstallPatch | Self::CreatePatch | Self::Share)
    }
}

#[derive(Debug, Clone)]
pub struct JobInfo {
    pub id: JobId,
    pub kind: JobKind,
    /// What it is about, e.g. the item's name. Not a sentence.
    pub subject: String,
    pub collection: Option<CollectionId>,
    /// Whom an upload sends to.
    pub person: Option<PeerRef>,
    pub state: JobState,
    pub started: UnixTime,
    pub finished: Option<UnixTime>,
    pub can_pause: bool,
    pub can_cancel: bool,
    /// [`Backend::retry_job`] can start it again.
    pub can_retry: bool,
    /// For installs: what was chosen, as it was previewed.
    pub update: Option<Box<JobUpdate>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobUpdate {
    pub source: UpdateSource,
    pub to: VersionLabel,
    pub download_bytes: u64,
    pub reused_bytes: u64,
    pub full_size: u64,
}

#[derive(Debug, Clone)]
pub enum JobState {
    Queued,
    Running(LiveProgress),
    Paused(LiveProgress),
    Completed(JobOutcome),
    Failed(Failure),
    Cancelled,
}

impl JobState {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Queued | Self::Running(_) | Self::Paused(_))
    }
}

#[derive(Debug, Clone)]
pub struct LiveProgress {
    /// Of the current phase. The next phase starts again at zero.
    pub progress: Progress,
    /// Of the whole job, from 0 to 1. Never goes back. `None` while the amount
    /// of work is unknown.
    pub overall: Option<f32>,
    /// Smoothed. `None` until it is meaningful.
    pub bytes_per_second: Option<u64>,
    pub seconds_left: Option<u64>,
    /// Devices currently sending to or receiving from us.
    pub peers: u32,
}

#[derive(Debug, Clone)]
pub enum JobOutcome {
    Done,
    Scanned {
        changed: bool,
        build: BuildId,
    },
    Checked(CheckReport),
    Preview(Box<UpdatePreview>),
    Installed(InstallSummary),
    PatchCreated(PatchSummary),
    /// Both versions have the same files, so there is no patch and no file.
    NothingToPatch,
    ImportPreview(Box<ImportPreview>),
    PackageImported(PackageId),
    Exported(PathBuf),
    /// The safety copy now holds all of this version.
    CopyKept(VersionLabel),
    CleanedUp {
        freed_bytes: u64,
    },
}

/// Actual savings, shown after an update.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstallSummary {
    pub downloaded_bytes: u64,
    pub reused_bytes: u64,
    pub full_size: u64,
    pub seconds: u64,
    pub kept_previous: bool,
}

/// An error in words a person can act on. Build it with [`explain::failure`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub kind: ErrorKind,
    /// What happened, e.g. "Not enough free space".
    pub title: String,
    /// What to do about it.
    pub advice: String,
    /// Technical message for the "Details" disclosure.
    pub detail: String,
    pub can_retry: bool,
}
