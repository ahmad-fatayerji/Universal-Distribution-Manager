//! Rows of the chunk index: where each stored chunk is.

use std::collections::{BTreeMap, HashMap};

use rusqlite::{Connection, Row, params};
use udm_core::{ContentHash, Error, ErrorKind, Result};

use super::refs::MAX_ID;
use crate::db::sql;
use crate::repo::{execute, optional};

/// Where one stored chunk is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Record {
    pub pack: u32,
    pub start: u64,
    pub stored: u32,
    pub len: u32,
    pub codec: u8,
}

impl Record {
    pub fn end(&self) -> u64 {
        self.start.saturating_add(self.stored.into())
    }
}

pub(crate) struct Found {
    pub id: u64,
    pub record: Record,
    /// Failed verification, so it is as good as missing.
    pub bad: bool,
}

/// A chunk that was copied to another place.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Moved {
    pub hash: ContentHash,
    pub from: Record,
    pub to: Record,
}

/// How long each pack file is. A pack that something outside the app removed or
/// cut short does not have what the index says.
#[derive(Debug, Clone, Default)]
pub(crate) struct Lengths(HashMap<u32, u64>);

impl Lengths {
    pub fn of(packs: &[(u32, u64)]) -> Self {
        Self(packs.iter().copied().collect())
    }

    pub fn holds(&self, record: &Record) -> bool {
        self.0.get(&record.pack).is_some_and(|length| record.end() <= *length)
    }

    pub fn grow(&mut self, pack: u32, length: u64) {
        let known = self.0.entry(pack).or_insert(0);
        *known = length.max(*known);
    }

    pub fn forget(&mut self, pack: u32) {
        self.0.remove(&pack);
    }
}

pub(crate) fn chunk_id(row: &Row, column: usize) -> rusqlite::Result<u64> {
    let id: i64 = row.get(column)?;
    let valid = u64::try_from(id).ok().filter(|id| *id < MAX_ID);
    valid.ok_or(rusqlite::Error::IntegralValueOutOfRange(column, id))
}

/// Reads five columns: pack, start, stored, len, codec.
pub(crate) fn record(row: &Row, first: usize) -> rusqlite::Result<Record> {
    Ok(Record {
        pack: row.get(first)?,
        // A negative place is damage; as a huge one it is beyond every pack.
        start: row.get::<_, i64>(first + 1)? as u64,
        stored: row.get(first + 2)?,
        len: row.get(first + 3)?,
        codec: row.get(first + 4)?,
    })
}

pub(crate) fn find(connection: &Connection, hash: &ContentHash) -> Result<Option<Found>> {
    let query = "SELECT id, bad, pack, start, stored, len, codec FROM blobs WHERE hash = ?1";
    optional(connection, query, [hash.0], |r| Ok(Found { id: chunk_id(r, 0)?, bad: r.get(1)?, record: record(r, 2)? }))
}

pub(crate) fn meta(connection: &Connection, key: &str) -> Result<Option<String>> {
    optional(connection, "SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
}

pub(crate) fn set_meta(connection: &Connection, key: &str, value: &str) -> Result<()> {
    execute(connection, "INSERT OR REPLACE INTO meta VALUES (?1, ?2)", [key, value]).map(drop)
}

fn damaged() -> Error {
    Error::new(ErrorKind::Database, "the app's data about stored history is damaged")
}

/// The pack that was last written to and how much of it is recorded.
pub(crate) fn newest_pack(connection: &Connection) -> Result<Option<(u32, u64)>> {
    let Some(text) = meta(connection, "newest_pack")? else { return Ok(None) };
    let parsed = text.split_once(' ').and_then(|(pack, end)| Some((pack.parse().ok()?, end.parse().ok()?)));
    parsed.map(Some).ok_or_else(damaged)
}

/// Records chunks that are durable in their packs. `new` must be sorted, which
/// keeps a large batch from visiting the index at random. A chunk that is
/// recorded already was missing or damaged there, and gets its new place.
pub(crate) fn insert(tx: &Connection, new: &[(ContentHash, Record)], ends: &BTreeMap<u32, u64>) -> Result<()> {
    let next = meta(tx, "next_chunk")?.map_or(Ok(0), |text| text.parse::<u64>().map_err(|_| damaged()))?;
    if next + new.len() as u64 > MAX_ID {
        return Err(Error::new(ErrorKind::LimitExceeded, "the history store is full"));
    }
    let mut insert = tx
        .prepare_cached(
            "INSERT INTO blobs VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0) ON CONFLICT(hash) DO UPDATE SET \
             pack = excluded.pack, start = excluded.start, stored = excluded.stored, len = excluded.len, \
             codec = excluded.codec, bad = 0",
        )
        .map_err(sql)?;
    for (id, (hash, r)) in (next as i64..).zip(new) {
        insert.execute(params![hash.0, id, r.pack, r.start as i64, r.stored, r.len, r.codec]).map_err(sql)?;
    }
    set_meta(tx, "next_chunk", &(next + new.len() as u64).to_string())?;
    if let Some((&pack, &end)) = ends.last_key_value()
        && newest_pack(tx)?.is_none_or(|known| known < (pack, end))
    {
        set_meta(tx, "newest_pack", &format!("{pack} {end}"))?;
    }
    Ok(())
}

/// Points chunks to their copies, unless they went somewhere else meanwhile.
pub(crate) fn relocate(tx: &Connection, moved: &[Moved]) -> Result<()> {
    let mut update = tx
        .prepare_cached(
            "UPDATE blobs SET pack = ?4, start = ?5, stored = ?6, codec = ?7, bad = 0 \
             WHERE hash = ?1 AND pack = ?2 AND start = ?3",
        )
        .map_err(sql)?;
    for Moved { hash, from, to } in moved {
        let from_start = from.start as i64;
        update
            .execute(params![hash.0, from.pack, from_start, to.pack, to.start as i64, to.stored, to.codec])
            .map_err(sql)?;
    }
    Ok(())
}

/// Marks a chunk that failed verification at this place.
pub(crate) fn mark_bad(tx: &Connection, hash: &ContentHash, at: &Record) -> Result<()> {
    let query = "UPDATE blobs SET bad = 1 WHERE hash = ?1 AND pack = ?2 AND start = ?3";
    execute(tx, query, params![hash.0, at.pack, at.start as i64]).map(drop)
}
