//! Device identity, signed releases, private groups and permissions.
//!
//! Pure logic over bytes and records: nothing here opens a socket or a
//! database. The engine persists what these types return (`udm-storage`) and
//! carries it between devices (`udm-network`). Every function that accepts
//! bytes or text from somewhere else is bounded, verifies before it trusts and
//! reports failure as an [`udm_core::Error`]; none of them panic on input.
//!
//! * [`identity`]: this device's Ed25519 key and where it is kept.
//! * [`release`]: what publishers sign, and what may be concluded from it.
//! * [`metadata`]: a device's own version information, passed to peers.
//! * [`group`]: private groups as a signed, hash-linked log.
//! * [`invite`]: one-line invitations for friends and groups.
//! * [`access`]: the default-deny decisions everything else asks.

pub mod access;
pub mod backup;
pub mod group;
pub mod identity;
pub mod invite;
pub mod metadata;
pub mod release;
mod signed;

pub use access::{Access, Friend};
pub use backup::{export_identity, import_identity};
pub use group::{Action, GroupLog, GroupState, InsertReport, Inserted, InviteStatus, Role};
pub use identity::{CredentialStore, Identity, KeyStore, MemoryKeyStore};
pub use invite::{Acceptance, Invitation, InviteScope, IssuedInvite, Pairing};
pub use metadata::{MetadataBundle, ReceivedMetadata};
pub use release::{Evidence, Observation, SequenceTracker, VerifiedRelease, sign_release, verify_release};
pub use signed::verify_signature;
