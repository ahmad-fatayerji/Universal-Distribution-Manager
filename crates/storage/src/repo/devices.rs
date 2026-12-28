//! Other people's devices.

use rusqlite::{Row, params};
use udm_core::{DeviceId, Result};

use super::sharing::SharedWith;
use super::{bytes32, execute, optional, rows};
use crate::Database;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
    /// Added by the user, as opposed to only seen in a group.
    pub friend: bool,
    pub blocked: bool,
    pub last_seen: Option<i64>,
}

const DEVICE: &str = "SELECT id, name, friend, blocked, last_seen FROM devices";

fn device(row: &Row) -> rusqlite::Result<Device> {
    Ok(Device {
        id: DeviceId(bytes32(row, 0)?),
        name: row.get(1)?,
        friend: row.get(2)?,
        blocked: row.get(3)?,
        last_seen: row.get(4)?,
    })
}

impl Database {
    /// Creates or updates a device. A last-seen time is never moved backwards.
    pub fn save_device(&self, value: &Device) -> Result<()> {
        self.write(|tx| {
            execute(
                tx,
                "INSERT INTO devices VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(id) DO UPDATE SET \
                 name = excluded.name, friend = excluded.friend, blocked = excluded.blocked, \
                 last_seen = nullif(max(coalesce(excluded.last_seen, -1), coalesce(last_seen, -1)), -1)",
                params![value.id.0, value.name, value.friend, value.blocked, value.last_seen],
            )
            .map(drop)
        })
    }

    pub fn device(&self, wanted: DeviceId) -> Result<Option<Device>> {
        self.read(|c| optional(c, &format!("{DEVICE} WHERE id = ?1"), [wanted.0], device))
    }

    /// One page of devices, by name.
    pub fn devices(&self, offset: u32, limit: u32) -> Result<Vec<Device>> {
        self.read(|c| rows(c, &format!("{DEVICE} ORDER BY name, id LIMIT ?1 OFFSET ?2"), [limit, offset], device))
    }

    /// Forgets a device, what it offered and what was shared with it. Adding it
    /// again later does not bring the access back.
    pub fn remove_device(&self, wanted: DeviceId) -> Result<()> {
        self.write(|tx| {
            execute(tx, "DELETE FROM offers WHERE device = ?1", [wanted.0])?;
            super::sharing::forget_audience(tx, SharedWith::Friend(wanted))?;
            execute(tx, "DELETE FROM devices WHERE id = ?1", [wanted.0]).map(drop)
        })
    }
}
