//! Signed updates of the application itself.
//!
//! Trust is entirely separate from sharing: a release is accepted only when its
//! manifest is signed by a release key compiled into this build. Nothing from a
//! peer, group or patch can ever reach this code.
//!
//! In the application:
//!
//! 1. At every start, once the application's data is open, call
//!    [`confirm_started`], so that a running update is accepted. When it answers
//!    [`Startup::Interrupted`], run [`recovery_command`] and exit; when it
//!    answers [`Startup::RolledBack`], tell the user.
//! 2. [`Updater::check`], then [`Updater::download`]. Without the user asking
//!    for it, leave out updates with [`AvailableUpdate::failed_before`].
//! 3. When no job is running, spawn [`Updater::handoff`] and exit. The separate
//!    updater executable verifies everything again, swaps the files, starts the
//!    new version and restores the old one if that start is never confirmed.
//!
//! All working files live in `<install folder>.update`, beside the
//! installation. User data lives elsewhere and is never touched.

mod bundle;
mod client;
mod fetch;
mod install;
mod release;

pub use bundle::{pack, unpack};
pub use client::{AvailableUpdate, CheckOutcome, StagedUpdate, Updater, recovery_command};
pub use fetch::UpdateSource;
pub use install::{Applied, ApplyRequest, Layout, Running, Startup, apply, confirm_started, recover};
pub use release::{
    Artifact, Channel, ReleaseKeys, ReleaseManifest, SealedRelease, digest_file, open_release, seal_release,
    sign_manifest, verify_manifest,
};

/// File name of the application's executable inside the installation.
pub const APP_EXE: &str = if cfg!(windows) { "udm.exe" } else { "udm" };
/// File name of the updater inside the installation.
pub const UPDATER_EXE: &str = if cfg!(windows) { "udm-updater.exe" } else { "udm-updater" };
