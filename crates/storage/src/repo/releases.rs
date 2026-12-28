//! Signed release records. Signatures are checked by `udm-sharing` before a
//! record gets here; this module only keeps them and detects forks.

use rusqlite::{Row, params};
use udm_core::release::SignedBytes;
use udm_core::{BuildId, CollectionId, DeviceId, Error, ErrorKind, ReleaseId, Result};

use super::{bytes32, execute, id, optional, rows};
use crate::Database;

const MAX_RECORD_BYTES: usize = 1 << 20;
/// Records of one publisher in one collection.
const MAX_RELEASES: i64 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRelease {
    pub id: ReleaseId,
    pub collection: CollectionId,
    pub publisher: DeviceId,
    pub sequence: u64,
    pub build: BuildId,
    pub signed: SignedBytes,
}

const RELEASE: &str = "SELECT id, collection, publisher, sequence, build, payload, signer, signature FROM releases";

fn release(row: &Row) -> rusqlite::Result<StoredRelease> {
    Ok(StoredRelease {
        id: id(row, 0, ReleaseId)?,
        collection: id(row, 1, CollectionId)?,
        publisher: DeviceId(bytes32(row, 2)?),
        sequence: row.get::<_, i64>(3)? as u64,
        build: BuildId(bytes32(row, 4)?),
        signed: SignedBytes { payload: row.get(5)?, signer: DeviceId(bytes32(row, 6)?), signature: row.get(7)? },
    })
}

pub(crate) fn check_signed(signed: &SignedBytes) -> Result<()> {
    if signed.payload.len() > MAX_RECORD_BYTES || signed.signature.len() != 64 {
        return Err(Error::new(ErrorKind::LimitExceeded, "a signed record has an impossible size"));
    }
    Ok(())
}

impl Database {
    /// Stores a record; `false` if exactly this one is already there.
    /// [`ErrorKind::Conflict`] if its id, or its publisher's sequence number,
    /// is already used by a different one, [`ErrorKind::LimitExceeded`] if the
    /// publisher has too many.
    pub fn put_release(&self, value: &StoredRelease) -> Result<bool> {
        check_signed(&value.signed)?;
        let sequence = i64::try_from(value.sequence)
            .map_err(|_| Error::new(ErrorKind::LimitExceeded, "a release number is too large"))?;
        self.write(|tx| {
            let query = format!("{RELEASE} WHERE id = ?1 OR (collection = ?2 AND publisher = ?3 AND sequence = ?4)");
            let params_found =
                params![value.id.0.as_bytes(), value.collection.0.as_bytes(), value.publisher.0, sequence];
            let found = rows(tx, &query, params_found, release)?;
            if !found.is_empty() {
                return if found.iter().all(|f| f == value) {
                    Ok(false)
                } else {
                    Err(Error::new(ErrorKind::Conflict, "two different releases claim the same place"))
                };
            }
            let query = "SELECT count(*) FROM releases WHERE collection = ?1 AND publisher = ?2 HAVING count(*) >= ?3";
            let keys = params![value.collection.0.as_bytes(), value.publisher.0, MAX_RELEASES];
            if optional(tx, query, keys, |_| Ok(()))?.is_some() {
                return Err(Error::new(ErrorKind::LimitExceeded, "there are too many releases by one publisher"));
            }
            execute(
                tx,
                "INSERT INTO releases VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    value.id.0.as_bytes(),
                    value.collection.0.as_bytes(),
                    value.publisher.0,
                    sequence,
                    value.build.0,
                    value.signed.payload,
                    value.signed.signer.0,
                    value.signed.signature
                ],
            )?;
            Ok(true)
        })
    }

    pub fn release(&self, wanted: ReleaseId) -> Result<Option<StoredRelease>> {
        self.read(|c| optional(c, &format!("{RELEASE} WHERE id = ?1"), [wanted.0.as_bytes()], release))
    }

    /// One page of a collection's records, by publisher and sequence.
    pub fn releases(&self, collection: CollectionId, offset: u32, limit: u32) -> Result<Vec<StoredRelease>> {
        self.read(|c| {
            let query = format!("{RELEASE} WHERE collection = ?1 ORDER BY publisher, sequence LIMIT ?2 OFFSET ?3");
            rows(c, &query, params![collection.0.as_bytes(), limit, offset], release)
        })
    }

    pub fn latest_sequence(&self, collection: CollectionId, publisher: DeviceId) -> Result<Option<u64>> {
        self.read(|c| {
            let query = "SELECT max(sequence) FROM releases WHERE collection = ?1 AND publisher = ?2";
            let found: Option<Option<i64>> =
                optional(c, query, params![collection.0.as_bytes(), publisher.0], |r| r.get(0))?;
            Ok(found.flatten().map(|s| s as u64))
        })
    }
}
