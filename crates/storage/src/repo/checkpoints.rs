//! Where interrupted transfers can pick up again.

use rusqlite::{Row, params};
use udm_core::{BuildId, CollectionId, Error, ErrorKind, JobId, Result};

use super::{bytes32, execute, id, optional, rows};
use crate::Database;

const MAX_STATE_BYTES: usize = 16 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub id: JobId,
    pub collection: CollectionId,
    pub target: BuildId,
    /// Opaque to storage.
    pub state: Vec<u8>,
    pub updated: i64,
}

const CHECKPOINT: &str = "SELECT id, collection, target, state, updated FROM checkpoints";

fn checkpoint(row: &Row) -> rusqlite::Result<Checkpoint> {
    Ok(Checkpoint {
        id: id(row, 0, JobId)?,
        collection: id(row, 1, CollectionId)?,
        target: BuildId(bytes32(row, 2)?),
        state: row.get(3)?,
        updated: row.get(4)?,
    })
}

impl Database {
    pub fn save_checkpoint(&self, value: &Checkpoint) -> Result<()> {
        if value.state.len() > MAX_STATE_BYTES {
            return Err(Error::new(ErrorKind::LimitExceeded, "the transfer state is too large"));
        }
        self.write(|tx| {
            execute(
                tx,
                "INSERT OR REPLACE INTO checkpoints VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    value.id.0.as_bytes(),
                    value.collection.0.as_bytes(),
                    value.target.0,
                    value.state,
                    value.updated
                ],
            )
            .map(drop)
        })
    }

    pub fn checkpoint(&self, wanted: JobId) -> Result<Option<Checkpoint>> {
        self.read(|c| optional(c, &format!("{CHECKPOINT} WHERE id = ?1"), [wanted.0.as_bytes()], checkpoint))
    }

    pub fn checkpoints(&self, collection: CollectionId) -> Result<Vec<Checkpoint>> {
        self.read(|c| {
            let query = format!("{CHECKPOINT} WHERE collection = ?1 ORDER BY updated DESC, id LIMIT 100");
            rows(c, &query, [collection.0.as_bytes()], checkpoint)
        })
    }

    pub fn remove_checkpoint(&self, wanted: JobId) -> Result<()> {
        self.write(|tx| execute(tx, "DELETE FROM checkpoints WHERE id = ?1", [wanted.0.as_bytes()]).map(drop))
    }
}
