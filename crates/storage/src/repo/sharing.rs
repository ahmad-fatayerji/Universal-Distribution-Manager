//! Whom each collection is shared with. Which local folder a shared collection
//! belongs to is simply its installation.

use rusqlite::{Connection, params};
use udm_core::{CollectionId, DeviceId, GroupId, Result};

use super::{execute, id, rows};
use crate::Database;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SharedWith {
    Friend(DeviceId),
    Group(GroupId),
}

impl SharedWith {
    fn columns(&self) -> (u8, &[u8]) {
        match self {
            Self::Friend(device) => (0, &device.0),
            Self::Group(group) => (1, group.0.as_bytes()),
        }
    }
}

/// Stops sharing anything with this person or group.
pub(super) fn forget_audience(tx: &Connection, audience: SharedWith) -> Result<()> {
    let (kind, target) = audience.columns();
    execute(tx, "DELETE FROM audiences WHERE kind = ?1 AND target = ?2", params![kind, target]).map(drop)
}

impl Database {
    pub fn share_with(&self, collection: CollectionId, audience: SharedWith) -> Result<()> {
        let (kind, target) = audience.columns();
        self.write(|tx| {
            let query = "INSERT OR IGNORE INTO audiences VALUES (?1, ?2, ?3)";
            execute(tx, query, params![collection.0.as_bytes(), kind, target]).map(drop)
        })
    }

    pub fn stop_sharing_with(&self, collection: CollectionId, audience: SharedWith) -> Result<()> {
        let (kind, target) = audience.columns();
        self.write(|tx| {
            let query = "DELETE FROM audiences WHERE collection = ?1 AND kind = ?2 AND target = ?3";
            execute(tx, query, params![collection.0.as_bytes(), kind, target]).map(drop)
        })
    }

    /// Everything that is shared directly with a person, or with a group.
    pub fn collections_shared_with(&self, audience: SharedWith) -> Result<Vec<CollectionId>> {
        let (kind, target) = audience.columns();
        self.read(|c| {
            let query = "SELECT collection FROM audiences WHERE kind = ?1 AND target = ?2 ORDER BY collection";
            rows(c, query, params![kind, target], |r| id(r, 0, CollectionId))
        })
    }

    pub fn shared_with(&self, collection: CollectionId) -> Result<Vec<SharedWith>> {
        self.read(|c| {
            let query = "SELECT kind, target FROM audiences WHERE collection = ?1 ORDER BY kind, target";
            rows(c, query, [collection.0.as_bytes()], |r| {
                Ok(match r.get::<_, u8>(0)? {
                    0 => SharedWith::Friend(DeviceId(r.get(1)?)),
                    _ => SharedWith::Group(GroupId(uuid::Uuid::from_bytes(r.get(1)?))),
                })
            })
        })
    }
}
