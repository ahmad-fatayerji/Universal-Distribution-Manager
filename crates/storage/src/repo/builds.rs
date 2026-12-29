//! Builds and their file lists.

use rusqlite::params;
use udm_core::codec::{decode_manifest, encode_manifest};
use udm_core::limits::MAX_MANIFEST_BYTES;
use udm_core::{BuildId, ChunkingParams, Error, ErrorKind, Manifest, Result};

use super::{execute, optional};
use crate::Database;
use crate::db::sql;

/// File lists are mostly hashes, which do not compress; the cheapest level
/// takes what paths and structure give.
const LEVEL: i32 = 1;

fn insert_build(tx: &rusqlite::Connection, build: BuildId, total_size: u64, file_count: u64) -> Result<()> {
    execute(
        tx,
        "INSERT INTO builds VALUES (?1, ?2, ?3) ON CONFLICT(build) DO NOTHING",
        params![build.0, total_size as i64, file_count as i64],
    )
    .map(drop)
}

/// Forgets those of the builds, with their file lists, that nothing refers to.
pub(super) fn prune(tx: &rusqlite::Connection, builds: impl IntoIterator<Item = BuildId>) -> Result<()> {
    let unused = "NOT EXISTS (SELECT 1 FROM versions WHERE build = ?1) \
                  AND NOT EXISTS (SELECT 1 FROM kept WHERE build = ?1) \
                  AND NOT EXISTS (SELECT 1 FROM checkpoints WHERE target = ?1) \
                  AND NOT EXISTS (SELECT 1 FROM installations \
                                  WHERE base_build = ?1 OR applied_build = ?1 OR given_build = ?1)";
    for build in builds {
        execute(tx, &format!("DELETE FROM manifests WHERE build = ?1 AND {unused}"), [build.0])?;
        execute(tx, &format!("DELETE FROM builds WHERE build = ?1 AND {unused}"), [build.0])?;
    }
    Ok(())
}

impl Database {
    /// Records what is known about a build without having its file list.
    pub fn record_build(&self, build: BuildId, total_size: u64, file_count: u64) -> Result<()> {
        self.write(|tx| insert_build(tx, build, total_size, file_count))
    }

    /// Total size and file count of a build.
    pub fn build_totals(&self, build: BuildId) -> Result<Option<(u64, u64)>> {
        self.read(|c| {
            optional(c, "SELECT total_size, file_count FROM builds WHERE build = ?1", [build.0], |r| {
                Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64))
            })
        })
    }

    /// Validates and stores a file list, once per build and chunking. A build
    /// that nothing refers to can be forgotten when a collection is removed, so
    /// store the list in one [`Database::batch`] with what it is for, such as
    /// [`Database::record_version`].
    pub fn put_manifest(&self, manifest: &Manifest) -> Result<BuildId> {
        let build = manifest.build_id();
        let avg = manifest.chunking.avg;
        let known = self.read(|c| {
            let query = "SELECT 1 FROM manifests WHERE build = ?1 AND chunk_avg = ?2";
            optional(c, query, params![build.0, avg], |_| Ok(()))
        })?;
        if known.is_some() {
            return Ok(build);
        }
        // Encoding and compressing happen before the writer is taken.
        let raw = encode_manifest(manifest)?;
        let data = zstd::bulk::compress(&raw, LEVEL)
            .map_err(|e| Error::internal(format!("could not compress version information: {e}")))?;
        self.write(|tx| {
            insert_build(tx, build, manifest.total_size(), manifest.files.len() as u64)?;
            tx.prepare_cached("INSERT INTO manifests VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING")
                .and_then(|mut s| s.execute(params![build.0, avg, raw.len() as i64, data]))
                .map_err(sql)?;
            Ok(build)
        })
    }

    /// The file list of a build, preferably split as `chunking` says, because
    /// stored chunks only match a list that was split the same way.
    pub fn manifest(&self, build: BuildId, chunking: Option<ChunkingParams>) -> Result<Option<Manifest>> {
        let found = self.read(|c| {
            optional(
                c,
                "SELECT raw_len, data FROM manifests WHERE build = ?1 ORDER BY chunk_avg = ?2 DESC, chunk_avg LIMIT 1",
                params![build.0, chunking.map(|c| c.avg)],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
        })?;
        let Some((raw_len, data)) = found else { return Ok(None) };
        let damaged = || Error::new(ErrorKind::Corrupted, "stored version information is damaged");
        let raw_len = u64::try_from(raw_len).ok().filter(|n| *n <= MAX_MANIFEST_BYTES).ok_or_else(damaged)?;
        let raw = zstd::bulk::decompress(&data, raw_len as usize).map_err(|_| damaged())?;
        let manifest = decode_manifest(&raw)?;
        if manifest.build_id() != build {
            return Err(damaged());
        }
        Ok(Some(manifest))
    }
}
