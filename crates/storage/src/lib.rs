//! Local database, history chunk store, retention and profiles.
//!
//! * [`Database`] keeps all metadata in one SQLite file. Its repositories are
//!   methods on it, one module per topic.
//! * [`ChunkStore`] keeps historical and add-on content in append-only pack
//!   files, indexed in the same database, and frees it by ownership.
//! * [`retention`] decides which versions a policy keeps.
//! * [`packages`] stores add-ons and profiles.
//!
//! Nothing here reads or writes files in a user's folder.

mod db;
pub mod packages;
mod repo;
pub mod retention;
mod store;

pub use db::Database;
pub use packages::{Profile, ProfileEntry};
pub use repo::checkpoints::Checkpoint;
pub use repo::collections::{Collection, Following, Installation, SafetyCopy};
pub use repo::devices::Device;
pub use repo::jobs::{JOB_HISTORY_LIMIT, JobRecord};
pub use repo::peers::Offer;
pub use repo::releases::StoredRelease;
pub use repo::sharing::SharedWith;
pub use repo::versions::{KeptVersion, KnownVersion, VersionEvent};
pub use store::{
    ChunkStore, CollectionUsage, GcReport, Lasting, Owner, OwnerSink, PackageUsage, StoreUsage, VersionUsage, chunk_set,
};
