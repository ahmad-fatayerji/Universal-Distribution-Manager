//! Group logs: signed entries that only `udm-sharing` can interpret, kept in
//! order.

use rusqlite::params;
use udm_core::release::SignedBytes;
use udm_core::{DeviceId, Error, ErrorKind, GroupId, Result};

use super::releases::check_signed;
use super::sharing::{SharedWith, forget_audience};
use super::{bytes32, execute, id, optional, rows};
use crate::Database;

const MAX_ENTRIES: u64 = 100_000;

impl Database {
    /// Appends the entry at `position`, which must be the next free one.
    /// Storing the same entry again changes nothing; a different entry at a
    /// used position is a [`ErrorKind::Conflict`] (a forked log), and a gap is
    /// [`ErrorKind::MissingData`].
    pub fn append_group_entry(&self, group: GroupId, position: u64, entry: &SignedBytes) -> Result<()> {
        check_signed(entry)?;
        if position >= MAX_ENTRIES {
            return Err(Error::new(ErrorKind::LimitExceeded, "the group history is too long"));
        }
        let key = group.0.as_bytes();
        self.write(|tx| {
            let next: i64 =
                optional(tx, "SELECT coalesce(max(position) + 1, 0) FROM group_log WHERE group_id = ?1", [key], |r| {
                    r.get(0)
                })?
                .unwrap_or(0);
            if position > next as u64 {
                return Err(Error::new(ErrorKind::MissingData, "earlier group history is missing"));
            }
            if position < next as u64 {
                let same = optional(
                    tx,
                    "SELECT 1 FROM group_log WHERE group_id = ?1 AND position = ?2 AND payload = ?3 \
                     AND signer = ?4 AND signature = ?5",
                    params![key, position as i64, entry.payload, entry.signer.0, entry.signature],
                    |_| Ok(()),
                )?;
                return match same {
                    Some(()) => Ok(()),
                    None => Err(Error::new(ErrorKind::Conflict, "the group history has two different versions")),
                };
            }
            execute(
                tx,
                "INSERT INTO group_log VALUES (?1, ?2, ?3, ?4, ?5)",
                params![key, position as i64, entry.payload, entry.signer.0, entry.signature],
            )
            .map(drop)
        })
    }

    /// Up to `limit` entries starting at position `from`.
    pub fn group_entries(&self, group: GroupId, from: u64, limit: u32) -> Result<Vec<SignedBytes>> {
        let from = i64::try_from(from).unwrap_or(i64::MAX);
        self.read(|c| {
            let query = "SELECT payload, signer, signature FROM group_log \
                         WHERE group_id = ?1 AND position >= ?2 ORDER BY position LIMIT ?3";
            rows(c, query, params![group.0.as_bytes(), from, limit], |r| {
                Ok(SignedBytes { payload: r.get(0)?, signer: DeviceId(bytes32(r, 1)?), signature: r.get(2)? })
            })
        })
    }

    /// Every group that has a log here.
    pub fn group_ids(&self) -> Result<Vec<GroupId>> {
        self.read(|c| rows(c, "SELECT DISTINCT group_id FROM group_log", [], |r| id(r, 0, GroupId)))
    }

    /// Forgets a group's log and stops sharing anything with it.
    pub fn remove_group(&self, group: GroupId) -> Result<()> {
        let key = group.0.as_bytes();
        self.write(|tx| {
            execute(tx, "DELETE FROM group_log WHERE group_id = ?1", [key])?;
            forget_audience(tx, SharedWith::Group(group))
        })
    }
}
