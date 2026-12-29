//! Finished jobs in the database, so that the history survives a restart.

use serde::{Deserialize, Serialize};
use udm_api::{JobInfo, JobKind, JobOutcome, JobState, explain};
use udm_core::{Error, ErrorKind};
use udm_storage::JobRecord;

/// Previews are left out: they would push the transfers out of the history.
const KINDS: [(JobKind, &str); 16] = [
    (JobKind::Scan, "scan"),
    (JobKind::Check, "check"),
    (JobKind::Download, "download"),
    (JobKind::Upload, "upload"),
    (JobKind::InstallPatch, "install-patch"),
    (JobKind::SwitchVersion, "switch-version"),
    (JobKind::SwitchProfile, "switch-profile"),
    (JobKind::CreatePatch, "create-patch"),
    (JobKind::ImportPackage, "import-package"),
    (JobKind::Share, "share"),
    (JobKind::CleanUp, "clean-up"),
    (JobKind::Recovery, "recovery"),
    (JobKind::Invitation, "invitation"),
    (JobKind::Export, "export"),
    (JobKind::AppUpdate, "app-update"),
    (JobKind::Preview, "preview"),
];

#[derive(Serialize, Deserialize)]
enum Outcome {
    Completed,
    Cancelled,
    Failed { kind: ErrorKind, detail: String },
}

/// `None` for what is not worth remembering.
pub(super) fn record(info: &JobInfo) -> Option<JobRecord> {
    if info.kind == JobKind::Preview {
        return None;
    }
    let outcome = match &info.state {
        JobState::Completed(_) => Outcome::Completed,
        JobState::Cancelled => Outcome::Cancelled,
        JobState::Failed(failure) => Outcome::Failed { kind: failure.kind, detail: failure.detail.clone() },
        _ => return None,
    };
    Some(JobRecord {
        id: info.id,
        kind: KINDS.iter().find(|(kind, _)| *kind == info.kind)?.1.to_owned(),
        subject: info.subject.clone(),
        collection: info.collection,
        outcome: serde_json::to_string(&outcome).ok()?,
        started: info.started,
        finished: info.finished?,
    })
}

/// Only how it ended is stored, not what it produced. `None` for a row written
/// by another version of the app.
pub(super) fn restore(record: JobRecord) -> Option<JobInfo> {
    let state = match serde_json::from_str(&record.outcome).ok()? {
        Outcome::Completed => JobState::Completed(JobOutcome::Done),
        Outcome::Cancelled => JobState::Cancelled,
        Outcome::Failed { kind, detail } => JobState::Failed(explain::failure(&Error::new(kind, detail))),
    };
    Some(JobInfo {
        id: record.id,
        kind: KINDS.iter().find(|(_, name)| *name == record.kind)?.0,
        subject: record.subject,
        collection: record.collection,
        person: None,
        state,
        started: record.started,
        finished: Some(record.finished),
        can_pause: false,
        can_cancel: false,
        // What it was asked to do is not stored.
        can_retry: false,
        update: None,
    })
}
