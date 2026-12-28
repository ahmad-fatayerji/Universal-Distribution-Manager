//! Bounds applied to every untrusted input before memory is allocated for it.

/// Longest portable relative path, in UTF-8 bytes.
pub const MAX_PATH_BYTES: usize = 1024;
/// Longest single path component, in UTF-16 units (the NTFS limit).
pub const MAX_COMPONENT_UTF16: usize = 255;
pub const MAX_PATH_DEPTH: usize = 64;

pub const MAX_FILES: usize = 4_000_000;
pub const MAX_CHUNKS: usize = 128_000_000;
/// Encoded manifest size. 1 TB at 64 KiB average chunks is about 600 MiB.
pub const MAX_MANIFEST_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Largest single file a manifest may describe (16 TiB).
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024 * 1024 * 1024;

pub const MIN_CHUNK_AVG: u32 = 4 * 1024;
pub const MAX_CHUNK_AVG: u32 = 4 * 1024 * 1024;
/// Largest chunk any supported parameter set can produce.
pub const MAX_CHUNK_BYTES: u32 = 16 * 1024 * 1024;

/// Largest blob (chunk or per-file delta) that may be materialised in memory.
pub const MAX_BLOB_BYTES: u64 = 256 * 1024 * 1024;
