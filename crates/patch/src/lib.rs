//! The offline patch container: writing, reading and inspecting.
//!
//! `.udmpatch` files carry one update; `.udmaddon` files carry one add-on. Both
//! are the same container of hash-addressed blobs, described byte by byte in
//! `docs/PATCH_FORMAT.md`. Everything in a file that was opened has been
//! checked against strict bounds; every blob is hashed again when it is read.

mod addon;
mod cache;
mod container;
mod create;
mod direct;
mod layout;
mod patch;
mod positional;
mod write;

pub use addon::{PackageFile, export_package};
pub use create::{PatchInputs, PatchReport, create};
pub use patch::{PatchFile, PatchHeader};

/// Extension of an offline update.
pub const PATCH_EXTENSION: &str = "udmpatch";
/// Extension of an exported add-on.
pub const ADDON_EXTENSION: &str = "udmaddon";

#[cfg(test)]
mod tests;
