//! Domain model and shared interfaces for the differential distribution engine.
//!
//! Every other crate speaks in these types. The crate deliberately contains no
//! UI, database, network or launcher code; see `docs/ARCHITECTURE.md`.

pub mod blob;
pub mod chunking;
pub mod codec;
pub mod error;
pub mod hash;
pub mod ids;
pub mod limits;
pub mod manifest;
mod names;
pub mod package;
pub mod path;
pub mod plan;
pub mod progress;
pub mod release;
pub mod scope;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;
pub mod version;

pub use blob::{BlobRef, BlobSink, BlobSource, FileTree, MemoryBlobs, TreeFile};
pub use chunking::{ChunkingParams, chunk_reader};
pub use error::{Error, ErrorKind, Result};
pub use hash::{ContentHash, Hasher};
pub use ids::*;
pub use manifest::{ChunkRef, FileAttributes, FileEntry, Manifest};
pub use path::RelPath;
pub use plan::{FilePlan, PlanStats, Removal, Segment, UpdatePlan};
pub use progress::{CancelToken, OpContext, Phase, Progress, ProgressSink};
pub use scope::TrackedScope;
pub use version::{CalendarDate, Confidence, Relationship, VersionClaim, VersionDescription, VersionGraph};
