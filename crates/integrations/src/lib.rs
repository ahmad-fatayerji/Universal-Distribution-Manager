//! Optional launcher discovery, version detection and folder watching.
//!
//! Everything here is read-only and best effort: nothing in this crate writes
//! to a launcher's files or to a user's folder, and missing or damaged input
//! yields fewer results rather than an error.
//!
//! * [`steam`] lists installed Steam applications.
//! * [`detect`] proposes [`udm_core::VersionClaim`]s and a name for a folder.
//! * [`watch`] reports when a folder has changed and then settled.

pub mod detect;
pub mod steam;
pub mod vdf;
pub mod watch;

mod pe;
mod winapi;

pub use detect::{DetectRequest, Detection, detect, suggest_name};
pub use steam::{InstallState, SteamApp};
pub use watch::{FolderWatcher, WatchConfig, WatchEvent};
