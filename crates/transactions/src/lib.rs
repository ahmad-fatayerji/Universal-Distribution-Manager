//! Recoverable, journalled directory updates.
//!
//! This is the only code that changes files in a user's folder. One operation
//! covers updates, downgrades, restores and profile switches: *make this folder
//! match that manifest*.
//!
//! # Guarantees
//!
//! - Every changed file is rebuilt in `<root>/.udm/tx/<id>/new/`, hashed and
//!   flushed before the first original is touched.
//! - An original that no longer has the content the plan was made for stops the
//!   operation before anything changes.
//! - Originals are renamed aside, never overwritten, and deleted only after the
//!   installed state has been verified.
//! - A crash at any point leaves a journal from which [`resume`] reaches the
//!   target and [`restore`] returns to the original. Both are idempotent. Once
//!   the new state has been verified the update counts as complete and only
//!   clean-up remains.
//! - Files known to neither version are never removed or changed. See
//!   [`managed_base`].

mod analyze;
mod batch;
mod engine;
mod env;
mod fsutil;
mod install;
mod journal;
mod managed;
mod pool;
mod progress;
mod source;
mod stage;
#[cfg(test)]
mod tests;

pub use analyze::{Conflict, ConflictPolicy, ConflictReason, Preflight, preflight, space_needed};
pub use engine::{Apply, ApplyReport, Interrupted, InterruptedStage, apply, interrupted, restore, resume, tidy};
pub use managed::managed_base;
