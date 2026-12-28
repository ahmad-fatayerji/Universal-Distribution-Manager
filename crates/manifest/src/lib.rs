//! Scanning, caching, comparing and checking folders.
//!
//! Everything read from disk, from a cache or from a `.udmlist` file is treated
//! as untrusted. Files below a user folder are only opened through
//! [`udm_platform::SafeRoot`], links are never followed, and a returned
//! [`udm_core::Manifest`] describes one state of the folder or nothing at all.

mod blobs;
mod buffers;
mod cache;
mod check;
mod diff;
pub mod file_list;
mod meter;
mod pool;
mod read;
mod scan;
mod split;
mod steady;
mod walk;

pub use blobs::FolderBlobs;
pub use cache::{CacheEntry, Remembered, ScanCache, ScanRecord, SqliteScanCache};
pub use check::{CheckResult, check, looks_unchanged};
pub use diff::{TreeDiff, diff, similarity};
pub use scan::{ScanOptions, ScanResult, ScanStats, scan};
pub use walk::{Survey, survey};
