//! Published releases: provenance and labels, kept apart from content identity.

use serde::{Deserialize, Serialize};

use crate::{BuildId, CalendarDate, CollectionId, Confidence, DeviceId, ReleaseId, TrackedScope};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Channel {
    #[default]
    Stable,
    Development,
    Nightly,
}

/// What a publisher signs. Never contains local paths. Any member with publish
/// rights can create one; a collection may have several publishers and several
/// lines of development.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseRecord {
    pub id: ReleaseId,
    pub collection: CollectionId,
    /// Display name of the collection, chosen by the publisher.
    pub collection_name: String,
    pub build: BuildId,
    /// Which files the collection tracks. Everyone who links a folder uses these
    /// rules; with others, the same folder would have a different [`BuildId`].
    pub scope: TrackedScope,
    /// Builds this one directly follows. Empty when unknown, more than one after
    /// a merge. This, not dates or `sequence`, is what establishes order.
    pub predecessors: Vec<BuildId>,
    pub version_number: Option<String>,
    pub version_name: Option<String>,
    /// When the build was released or made, if known, and how that is known.
    pub release_date: Option<(CalendarDate, Confidence)>,
    /// When this record was created. Shown as "Shared", never as "Released".
    pub published_unix: i64,
    pub channel: Channel,
    pub notes: String,
    pub publisher: DeviceId,
    /// Increases with every record a publisher makes in a collection. Detects
    /// replayed and withheld records; says nothing about the age of a build.
    pub sequence: u64,
    pub total_size: u64,
    pub file_count: u64,
}

/// Canonical bytes plus an Ed25519 signature over
/// [`signing_message`]`(context, payload)`. Signing and checking live in
/// `udm-sharing`; other crates only carry these around.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedBytes {
    pub payload: Vec<u8>,
    pub signer: DeviceId,
    /// Always 64 bytes.
    pub signature: Vec<u8>,
}

/// Binds a signature to its purpose, so that a signature over one kind of
/// record can never be replayed as another.
pub fn signing_message(context: &'static str, payload: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(context.len() + payload.len() + 9);
    message.extend_from_slice(&(context.len() as u64).to_le_bytes());
    message.extend_from_slice(context.as_bytes());
    message.push(0);
    message.extend_from_slice(payload);
    message
}

pub const RELEASE_CONTEXT: &str = "udm release record v1";
