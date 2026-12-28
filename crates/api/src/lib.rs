//! The boundary between user interfaces and the engine.
//!
//! The desktop app and the CLI hold an `Arc<dyn Backend>` and nothing else from
//! the engine. `udm-engine` provides the real implementation; the app also has
//! an in-memory demo implementation for design work and UI tests.
//!
//! Conventions:
//! * Every method is safe to call from any thread and may touch the disk, so
//!   the UI calls all of them from a background task.
//! * Anything that can take longer than a moment returns a [`JobId`] at once.
//!   Follow it through [`Event::JobChanged`]; its result is in [`JobState`].
//! * Nothing is changed on disk by a preview.

mod backend;
mod events;
pub mod explain;
pub mod format;
mod jobs;
mod library;
mod offers;
mod settings;
mod sharing;
mod storage;
mod update;
mod versions;

pub use backend::Backend;
pub use events::*;
pub use jobs::*;
pub use library::*;
pub use offers::*;
pub use settings::*;
pub use sharing::*;
pub use storage::*;
pub use update::*;
pub use versions::*;

pub use udm_core::release::Channel;
pub use udm_core::{
    BuildId, CalendarDate, CollectionId, Confidence, DeviceId, Error, ErrorKind, GroupId, InvitationId, JobId, OfferId,
    PackageId, Phase, ProfileId, Progress, RelPath, Relationship, ReleaseId, Result, TransactionId,
};

/// Seconds since the Unix epoch.
pub type UnixTime = i64;
