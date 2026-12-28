//! Which device offers which build, as last confirmed.

use rusqlite::params;
use udm_core::{BuildId, CollectionId, DeviceId, Error, ErrorKind, Result};

use super::{bytes32, execute, rows};
use crate::Database;

const MAX_BUILDS_PER_DEVICE: usize = 10_000;
/// Bound on what one listing returns.
const MAX_OFFERS: u32 = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offer {
    pub device: DeviceId,
    pub confirmed: i64,
}

impl Database {
    /// Replaces everything `device` offers in the collection.
    pub fn set_offers(&self, collection: CollectionId, device: DeviceId, builds: &[BuildId], at: i64) -> Result<()> {
        if builds.len() > MAX_BUILDS_PER_DEVICE {
            return Err(Error::new(ErrorKind::LimitExceeded, "a device offers too many versions"));
        }
        let key = collection.0.as_bytes();
        self.write(|tx| {
            execute(tx, "DELETE FROM offers WHERE device = ?1 AND collection = ?2", params![device.0, key])?;
            for build in builds {
                execute(
                    tx,
                    "INSERT OR IGNORE INTO offers VALUES (?1, ?2, ?3, ?4)",
                    params![key, build.0, device.0, at],
                )?;
            }
            Ok(())
        })
    }

    /// Offers of a collection, one entry per build, most recently confirmed
    /// device first.
    pub fn offers(&self, collection: CollectionId) -> Result<Vec<(BuildId, Vec<Offer>)>> {
        let found = self.read(|c| {
            let query = "SELECT build, device, confirmed FROM offers WHERE collection = ?1 \
                         ORDER BY build, confirmed DESC, device LIMIT ?2";
            rows(c, query, params![collection.0.as_bytes(), MAX_OFFERS], |r| {
                Ok((BuildId(bytes32(r, 0)?), Offer { device: DeviceId(bytes32(r, 1)?), confirmed: r.get(2)? }))
            })
        })?;
        let mut grouped: Vec<(BuildId, Vec<Offer>)> = Vec::new();
        for (build, offer) in found {
            match grouped.last_mut() {
                Some((last, offers)) if *last == build => offers.push(offer),
                _ => grouped.push((build, vec![offer])),
            }
        }
        Ok(grouped)
    }
}
