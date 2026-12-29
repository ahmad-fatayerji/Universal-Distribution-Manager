//! Giving a collection another id: a folder of the user's own turns out to be
//! a copy of a shared collection, and goes on under that collection's id with
//! everything it has here.

use rusqlite::{Connection, params};
use udm_core::version::MetadataSource;
use udm_core::{CollectionId, DeviceId, Error, ErrorKind, Result, VersionClaim};

use super::{execute, json, optional, rows};
use crate::Database;

impl Database {
    /// Moves the folder, history, kept versions, add-ons, profiles and audiences
    /// of `old` to `new`, all at once, and forgets `old`. `new` may already be
    /// known from what others offer; what is said about it is kept. The name,
    /// retention and following of `old` win, because the user chose them.
    ///
    /// Releases and offers of `old` are dropped: they speak about that id.
    /// [`ErrorKind::Conflict`] if `new` already has a folder here.
    pub fn change_collection_id(&self, old: CollectionId, new: CollectionId) -> Result<()> {
        if old == new {
            return Ok(());
        }
        let (from, to) = (old.0.as_bytes(), new.0.as_bytes());
        self.write(|tx| {
            let known = |id: &[u8; 16]| {
                optional(tx, "SELECT 1 FROM collections WHERE id = ?1", [id], |_| Ok(())).map(|found| found.is_some())
            };
            if !known(from)? {
                return Err(Error::new(ErrorKind::NotFound, "this item is not known"));
            }
            if optional(tx, "SELECT 1 FROM installations WHERE collection = ?1", [to], |_| Ok(()))?.is_some() {
                return Err(Error::new(ErrorKind::Conflict, "the shared item already has a folder on this device"));
            }
            let row = if known(to)? {
                "UPDATE collections SET (name, retention, following, keep_copy, copied, copied_before, gathered, \
                 gathered_by, created) = (SELECT o.name, o.retention, o.following, o.keep_copy, o.copied, \
                 o.copied_before, o.gathered, o.gathered_by, min(o.created, collections.created) \
                 FROM collections o WHERE o.id = ?1) WHERE id = ?2"
            } else {
                "INSERT INTO collections (id, name, retention, following, created, keep_copy, copied, \
                 copied_before, gathered, gathered_by) SELECT ?2, name, retention, following, created, \
                 keep_copy, copied, copied_before, gathered, gathered_by FROM collections WHERE id = ?1"
            };
            execute(tx, row, params![from, to])?;
            for query in [
                "INSERT INTO versions SELECT ?2, build, first_seen, shared, installed, scanned \
                 FROM versions WHERE collection = ?1 ON CONFLICT DO UPDATE SET \
                 first_seen = min(first_seen, excluded.first_seen), \
                 shared = coalesce(shared, excluded.shared), \
                 installed = coalesce(excluded.installed, installed), \
                 scanned = coalesce(excluded.scanned, scanned)",
                "DELETE FROM claims WHERE collection = ?1 AND EXISTS (SELECT 1 FROM claims n \
                 WHERE n.collection = ?2 AND n.build = claims.build AND n.claim = claims.claim)",
                "UPDATE claims SET collection = ?2 WHERE collection = ?1",
                "UPDATE OR IGNORE relations SET collection = ?2 WHERE collection = ?1",
                "UPDATE OR IGNORE audiences SET collection = ?2 WHERE collection = ?1",
                "UPDATE OR IGNORE kept SET collection = ?2 WHERE collection = ?1",
                "UPDATE installations SET collection = ?2 WHERE collection = ?1",
                "UPDATE packages SET collection = ?2 WHERE collection = ?1",
                "UPDATE profiles SET collection = ?2 WHERE collection = ?1",
                "UPDATE checkpoints SET collection = ?2 WHERE collection = ?1",
                "UPDATE jobs SET collection = ?2 WHERE collection = ?1",
            ] {
                execute(tx, query, params![from, to])?;
            }
            crate::store::move_owners(tx, old, new)?;
            execute(tx, "DELETE FROM releases WHERE collection = ?1", [from])?;
            execute(tx, "DELETE FROM offers WHERE collection = ?1", [from])?;
            execute(tx, "DELETE FROM collections WHERE id = ?1", [from]).map(drop)
        })
    }

    /// Removes what `device` itself has said about the builds of a collection
    /// and about their order, because it sent a newer and complete account. What
    /// its signed releases say stays.
    pub fn withdraw_statements_by(&self, collection: CollectionId, device: DeviceId) -> Result<()> {
        self.write(|tx| {
            let query = "SELECT rowid, claim FROM claims WHERE collection = ?1";
            let claims: Vec<(i64, VersionClaim)> =
                rows(tx, query, [collection.0.as_bytes()], |r| Ok((r.get(0)?, json(r, 1)?)))?;
            let theirs = claims
                .iter()
                .filter(|(_, claim)| claim.contributor == Some(device) && claim.source != MetadataSource::Release);
            for (row, _) in theirs {
                execute(tx, "DELETE FROM claims WHERE rowid = ?1", [row])?;
            }
            withdraw_order(tx, collection, device)
        })
    }

    /// The same for what `device` has said about the order alone.
    pub fn withdraw_order_by(&self, collection: CollectionId, device: DeviceId) -> Result<()> {
        self.write(|tx| withdraw_order(tx, collection, device))
    }
}

fn withdraw_order(tx: &Connection, collection: CollectionId, device: DeviceId) -> Result<()> {
    // Basis 0 is what a person said; release history has another.
    let said = "DELETE FROM relations WHERE collection = ?1 AND basis = 0 AND contributor = ?2";
    execute(tx, said, params![collection.0.as_bytes(), device.0]).map(drop)
}
