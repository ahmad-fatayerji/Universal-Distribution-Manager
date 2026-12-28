//! Private groups: who belongs, with which rights, and which collections are
//! shared, as a log of signed entries that every member can check for itself.
//!
//! # The log
//!
//! The owner signs a *founding* entry. Every later entry names its parents (the
//! newest entries its author knew) by hash, so the log is a graph that records
//! what each author had seen. An entry is accepted only if it is signed by its
//! author and the author was allowed to make it in the state formed by the
//! entry's own ancestors. Acceptance therefore depends on the entry and its
//! ancestors, not on the order in which things arrived. The two exceptions are
//! below, under *Limits* and *Handing a group on*.
//!
//! # Concurrent entries
//!
//! Two entries are concurrent when neither follows the other. That may be
//! coincidence, or somebody writing today as if they had seen nothing since
//! last year; the two look the same. The rules below therefore give an entry
//! from the past no more power than its author would have today.
//!
//! *Rank* orders concurrent entries: the author's role where the entry was
//! written; then ownership transfers and departures, then removals, withdrawals
//! and revocations, then demotions, then everything else; then the smaller
//! entry hash.
//!
//! 1. **Removals win.** A removal voids every concurrent entry of the removed
//!    member, however it ranks, and a demotion lets those entries count, and
//!    rank, only as far as the new role allows. An ownership transfer voids
//!    whatever else the previous owner wrote concurrently. This reaches only
//!    entries written with a lower role than that of whoever removes or
//!    demotes, and only if their own right to do so is not void in turn.
//!    Departures are never voided, but end only the membership that the leaver
//!    knew of.
//! 2. **Order.** The highest-ranked entry is applied first, together with its
//!    whole history, in which again the highest rank goes first; then the
//!    highest-ranked of what is left. Nothing an admin backdates can therefore
//!    get ahead of what the owner did, or of what the owner had seen and built
//!    upon. Each entry is checked again as it is applied. One that is no longer
//!    allowed changes nothing.
//! 3. **Same subject.** When concurrent entries change the same member, name or
//!    collection, one that ranks lower than one already applied is ignored.
//!    Removals, departures and withdrawals are never ignored this way: where
//!    both are possible, the result is less access. An invitation is spent by
//!    its first valid use, even if a concurrent change keeps the device out.
//!
//! Devices that hold the same entries therefore hold the same state.
//!
//! # Handing a group on
//!
//! Whoever owned a group can sign a second transfer to someone else and date it
//! as they like. No rule can tell which of the two is older, so each device
//! keeps the one it learns of first and refuses the other
//! ([`udm_core::ErrorKind::Conflict`]). Members who know the new owner cannot be
//! led back. Devices that were told a different story first stay apart until
//! they leave the group and join again.
//!
//! # Limits
//!
//! The log is bounded, per author and in total, so a member who floods it is
//! cut off. Entries beyond the author's limit are still accepted when an admin
//! or the owner has built upon them, so that everybody can follow the entry that
//! ends the flood. Times in entries are claims of their authors.

mod bits;
mod entry;
mod log;
mod settle;
mod state;

use serde::{Deserialize, Serialize};
use udm_core::release::SignedBytes;
use udm_core::{CollectionId, ContentHash, DeviceId, GroupId};

pub use log::{
    GroupLog, InsertReport, Inserted, MAX_ENTRIES, MAX_ENTRIES_PER_AUTHOR, MAX_ENTRIES_PER_PUBLISHER,
    MAX_FORKS_PER_AUTHOR, MAX_PARENTS, RESERVED_FOR_OWNER,
};
pub use state::{GroupState, InviteStatus, MAX_COLLECTIONS, MAX_MEMBERS, SharedCollection};

/// What a member may do. Each role includes the ones before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Role {
    /// Downloads.
    Member,
    /// Also publishes releases and shares collections.
    Publisher,
    /// Also invites, removes and changes the roles of those below them.
    Admin,
    /// Everything; cannot be removed, only hand the group on.
    Owner,
}

/// One change to a group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// The first entry; its author is the owner.
    Genesis {
        name: String,
    },
    Rename {
        name: String,
    },
    /// `secret` is the hash of an invitation secret; the secret itself is never
    /// written down here.
    CreateInvite {
        secret: ContentHash,
        role: Role,
        expires_unix: i64,
    },
    RevokeInvite {
        secret: ContentHash,
    },
    /// Admits the device that signed `proof` (see [`crate::Acceptance`]). Made
    /// by a member who checked the invitation secret.
    Join {
        proof: SignedBytes,
    },
    SetRole {
        member: DeviceId,
        role: Role,
    },
    Remove {
        member: DeviceId,
    },
    Leave,
    TransferOwnership {
        to: DeviceId,
    },
    ShareCollection {
        collection: CollectionId,
        name: String,
    },
    WithdrawCollection {
        collection: CollectionId,
    },
}

/// The signed content of one log entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub group: GroupId,
    /// Hashes of the entries this one directly follows, sorted. None of them
    /// follows another.
    pub parents: Vec<ContentHash>,
    pub author: DeviceId,
    pub at_unix: i64,
    pub action: Action,
}
