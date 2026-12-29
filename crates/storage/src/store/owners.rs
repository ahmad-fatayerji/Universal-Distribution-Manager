//! Who needs which chunks. A chunk is kept as long as anybody does.

use std::sync::Arc;

use parking_lot::Mutex;
use rusqlite::{Connection, params};
use udm_core::{
    BlobRef, BlobSink, BlobSource, BuildId, CollectionId, Error, ErrorKind, PackageId, Result, TransactionId,
};

use super::refs::{self, Entry, IdSet};
use super::{ChunkStore, Held, check, find};
use crate::db::sql;
use crate::repo::{execute, id, optional, rows};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Owner {
    /// Content kept so that a version can be restored.
    Version { collection: CollectionId, build: BuildId },
    /// The files of an add-on.
    Package(PackageId),
    /// Original files that add-ons replaced or removed.
    ProfileOriginals(CollectionId),
    /// Data an unfinished update depends on.
    Transaction(TransactionId),
    /// Downloads worth keeping for a while.
    Cache,
}

pub(super) const VERSION: u8 = 0;
pub(super) const PACKAGE: u8 = 1;
pub(super) const PROFILE_ORIGINALS: u8 = 2;
pub(super) const TRANSACTION: u8 = 3;
pub(super) const CACHE: u8 = 4;

impl Owner {
    fn columns(&self) -> (u8, Vec<u8>, Option<CollectionId>) {
        match *self {
            Self::Version { collection, build } => {
                (VERSION, [&collection.0.as_bytes()[..], &build.0].concat(), Some(collection))
            }
            Self::Package(package) => (PACKAGE, package.0.as_bytes().to_vec(), None),
            Self::ProfileOriginals(collection) => {
                (PROFILE_ORIGINALS, collection.0.as_bytes().to_vec(), Some(collection))
            }
            Self::Transaction(transaction) => (TRANSACTION, transaction.0.as_bytes().to_vec(), None),
            Self::Cache => (CACHE, Vec::new(), None),
        }
    }
}

pub(super) fn row_id(connection: &Connection, owner: Owner) -> Result<Option<i64>> {
    let (kind, key, _) = owner.columns();
    optional(connection, "SELECT id FROM owners WHERE kind = ?1 AND key = ?2", params![kind, key], |r| r.get(0))
}

/// Removes an owner and, with it, its references.
pub(crate) fn delete_owner(connection: &Connection, owner: Owner) -> Result<()> {
    let (kind, key, _) = owner.columns();
    execute(connection, "DELETE FROM owners WHERE kind = ?1 AND key = ?2", params![kind, key]).map(drop)
}

/// Hands everything that `from` holds to `to`, which gives up what it held. Both
/// name their collection by themselves, if they have one.
pub(crate) fn change_owner(connection: &Connection, from: Owner, to: Owner) -> Result<()> {
    delete_owner(connection, to)?;
    let ((old_kind, old_key, _), (kind, key, collection)) = (from.columns(), to.columns());
    let query = "UPDATE owners SET kind = ?3, key = ?4, collection = ?5 WHERE kind = ?1 AND key = ?2";
    let collection = collection.map(|c| c.0.into_bytes());
    match execute(connection, query, params![old_kind, old_key, kind, key, collection])? {
        0 => Err(Error::new(ErrorKind::MissingData, "what was gathered is no longer stored")),
        _ => Ok(()),
    }
}

/// Gives the kept versions and original files of a collection to another id,
/// which is part of their keys. Where the new id owns the same thing already,
/// the old claim goes with its collection.
pub(crate) fn move_owners(connection: &Connection, old: CollectionId, new: CollectionId) -> Result<()> {
    let query = "SELECT id, kind, key FROM owners WHERE collection = ?1";
    let owned: Vec<(i64, u8, Vec<u8>)> =
        rows(connection, query, [old.0.as_bytes()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    for (owner, kind, mut key) in owned {
        // Both kinds that name the collection begin with it.
        if matches!(kind, VERSION | PROFILE_ORIGINALS) && key.len() >= 16 {
            key[..16].copy_from_slice(new.0.as_bytes());
        }
        let query = "UPDATE OR IGNORE owners SET key = ?2, collection = ?3 WHERE id = ?1";
        execute(connection, query, params![owner, key, new.0.as_bytes()])?;
    }
    execute(connection, "DELETE FROM owners WHERE collection = ?1", [old.0.as_bytes()]).map(drop)
}

/// Calls `each` for every chunk an owner needs, by ascending id within a row.
pub(super) fn owned(connection: &Connection, owner: i64, mut each: impl FnMut(Entry)) -> Result<()> {
    let mut statement = connection.prepare_cached("SELECT blobs FROM refs WHERE owner = ?1").map_err(sql)?;
    let mut lists = statement.query([owner]).map_err(sql)?;
    while let Some(row) = lists.next().map_err(sql)? {
        refs::decode(row.get_ref(0).and_then(|v| Ok(v.as_blob()?)).map_err(sql)?, &mut each)?;
    }
    Ok(())
}

/// The chunks of one owner or of all, read once and then only brought up to
/// date with new lists.
#[derive(Default)]
pub(super) struct Listed {
    pub ids: IdSet,
    /// The newest list that is included.
    last: i64,
}

impl Listed {
    /// Adds lists that `owner`, or anybody, has got since the last time.
    pub fn update(&mut self, connection: &Connection, owner: Option<i64>) -> Result<()> {
        let query = match owner {
            Some(_) => "SELECT id, blobs FROM refs WHERE id > ?1 AND owner = ?2 ORDER BY id",
            None => "SELECT id, blobs FROM refs WHERE id > ?1 AND ?2 IS NULL ORDER BY id",
        };
        let mut statement = connection.prepare_cached(query).map_err(sql)?;
        let mut lists = statement.query(params![self.last, owner]).map_err(sql)?;
        while let Some(row) = lists.next().map_err(sql)? {
            self.last = row.get(0).map_err(sql)?;
            refs::decode(row.get_ref(1).and_then(|v| Ok(v.as_blob()?)).map_err(sql)?, |chunk| {
                self.ids.insert(chunk.id);
            })?;
        }
        Ok(())
    }

    /// The chunks of everybody but these, and `needed`. Not to be updated
    /// afterwards.
    pub fn update_without(&mut self, connection: &Connection, released: &[Owner], needed: &[BlobRef]) -> Result<()> {
        let released = released.iter().map(|owner| row_id(connection, *owner)).collect::<Result<Vec<_>>>()?;
        for owner in rows(connection, "SELECT id FROM owners", [], |r| r.get(0))? {
            if !released.contains(&Some(owner)) {
                owned(connection, owner, |chunk| _ = self.ids.insert(chunk.id))?;
            }
        }
        for blob in needed {
            find(connection, &blob.hash)?.inspect(|found| _ = self.ids.insert(found.id));
        }
        Ok(())
    }

    /// Whether it is still true for this owner. Its lists only ever go all at
    /// once.
    fn is_current(&self, connection: &Connection, owner: i64) -> Result<bool> {
        let query = "SELECT 1 FROM refs WHERE id = ?1 AND owner = ?2";
        Ok(self.last == 0 || optional(connection, query, [self.last, owner], |_| Ok(()))?.is_some())
    }
}

impl ChunkStore {
    /// Adds references inside the caller's transaction. `had` is what the owner
    /// is known to have; it is only right afterwards if the transaction
    /// succeeds. Gives the chunks that are not stored, in order.
    fn attach(&self, tx: &Connection, owner: Owner, blobs: &[BlobRef], had: &mut Listed) -> Result<Vec<BlobRef>> {
        let (kind, key, collection) = owner.columns();
        execute(
            tx,
            "INSERT OR IGNORE INTO owners (kind, key, collection) VALUES (?1, ?2, \
             coalesce(?3, (SELECT collection FROM packages WHERE ?1 = 1 AND id = ?2)))",
            params![kind, key, collection.map(|c| c.0.into_bytes())],
        )?;
        let owner = row_id(tx, owner)?.ok_or_else(|| Error::internal("an owner vanished inside its transaction"))?;
        if !had.is_current(tx, owner)? {
            *had = Listed::default();
        }
        had.update(tx, Some(owner))?;

        // In the order of the index, which visits each of its pages once.
        let mut wanted: Vec<BlobRef> = blobs.to_vec();
        wanted.sort_unstable();
        wanted.dedup();
        let lengths = self.state.lock().lengths.clone();
        let mut entries = Vec::with_capacity(wanted.len());
        let mut missing = Vec::new();
        for blob in wanted {
            let found = find(tx, &blob.hash)?.filter(|f| !f.bad && f.record.len == blob.len);
            let Some(found) = found.filter(|f| lengths.holds(&f.record)) else {
                missing.push(blob);
                continue;
            };
            if had.ids.insert(found.id) {
                entries.push(Entry { id: found.id, stored: found.record.stored, len: blob.len });
            }
        }
        entries.sort_unstable();
        for part in entries.chunks(refs::PER_ROW) {
            execute(tx, "INSERT INTO refs (owner, blobs) VALUES (?1, ?2)", params![owner, refs::encode(part)])?;
            had.last = tx.last_insert_rowid();
        }
        Ok(missing)
    }

    /// Ownership now protects these, so the protection of new chunks can go.
    fn claimed<'a>(&self, blobs: impl IntoIterator<Item = &'a BlobRef>) {
        let mut state = self.state.lock();
        if !state.unclaimed.is_empty() {
            for blob in blobs {
                state.unclaimed.remove(&blob.hash);
            }
        }
    }

    /// Records everything put so far and, in the same step, gives `blobs` to
    /// `owner`, along with other changes by `before`.
    pub(crate) fn commit_owned(
        &self,
        owner: Owner,
        blobs: &[BlobRef],
        before: impl FnOnce(&Connection) -> Result<()>,
    ) -> Result<()> {
        self.commit_more(owner, blobs, before, Listed::default()).map(drop)
    }

    /// The same, given and returning what the owner is known to have.
    fn commit_more(
        &self,
        owner: Owner,
        blobs: &[BlobRef],
        before: impl FnOnce(&Connection) -> Result<()>,
        mut had: Listed,
    ) -> Result<Listed> {
        let _shared = self.enter()?;
        self.commit(|tx| {
            before(tx)?;
            match self.attach(tx, owner, blobs, &mut had)?.as_slice() {
                [] => Ok(()),
                _ => Err(Error::new(ErrorKind::MissingData, "data to be kept is not stored")),
            }
        })?;
        self.claimed(blobs);
        Ok(had)
    }

    /// Makes these the chunks `owner` needs, durably and all at once.
    /// [`ErrorKind::MissingData`], changing nothing, if one is not stored.
    pub fn set_owner_blobs(&self, owner: Owner, blobs: &[BlobRef]) -> Result<()> {
        self.commit_owned(owner, blobs, |tx| delete_owner(tx, owner))
    }

    /// Like [`ChunkStore::set_owner_blobs`], keeping what the owner has.
    pub fn add_owner_blobs(&self, owner: Owner, blobs: &[BlobRef]) -> Result<()> {
        self.commit_owned(owner, blobs, |_| Ok(()))
    }

    /// Adds those of `blobs` that are stored to what the owner has, and gives
    /// the others.
    pub fn add_stored_blobs(&self, owner: Owner, blobs: &[BlobRef]) -> Result<Vec<BlobRef>> {
        self.attach_stored(owner, blobs, &mut Listed::default())
    }

    /// `had` is only right afterwards if this succeeds.
    fn attach_stored(&self, owner: Owner, blobs: &[BlobRef], had: &mut Listed) -> Result<Vec<BlobRef>> {
        let _shared = self.enter()?;
        let missing = self.commit(|tx| self.attach(tx, owner, blobs, had))?;
        // One that is missing may be arriving right now, from somebody else.
        self.claimed(blobs.iter().filter(|blob| missing.binary_search(blob).is_err()));
        Ok(missing)
    }

    /// The owner needs nothing any more. Space is freed by the next
    /// [`ChunkStore::collect_garbage`].
    pub fn release_owner(&self, owner: Owner) -> Result<()> {
        self.db.write(|tx| delete_owner(tx, owner))
    }

    /// Updates that still hold data here. One that is neither running nor
    /// waiting to be continued should be released.
    pub fn transactions(&self) -> Result<Vec<TransactionId>> {
        self.db.read(|c| {
            rows(c, "SELECT key FROM owners WHERE kind = ?1 ORDER BY id", [TRANSACTION], |r| id(r, 0, TransactionId))
        })
    }

    /// A sink whose [`BlobSink::flush`] also gives everything put through it to
    /// `owner`. Use it wherever data must stay once flushed, for example as the
    /// history of an update or where a download lands: there is then no moment
    /// at which the data is durable but free to be collected.
    pub fn sink(self: &Arc<Self>, owner: Owner) -> OwnerSink {
        let held = Arc::new(Held::default());
        self.state.lock().sinks.push(held.clone());
        OwnerSink { store: self.clone(), owner, held, given: Mutex::default() }
    }
}

/// See [`ChunkStore::sink`]. Reads from the whole store. Whatever is put, or
/// found by [`BlobSource::contains`], is safe from collection at once and
/// belongs to the owner after the next flush. That needs some 80 bytes of memory
/// per chunk until then. Dropping the sink without a flush gives it up.
pub struct OwnerSink {
    store: Arc<ChunkStore>,
    owner: Owner,
    held: Arc<Held>,
    /// What the owner has, so that a flush costs as much as what is new. Taken
    /// away during a flush, which leaves nothing wrong if that fails.
    given: Mutex<Listed>,
}

impl OwnerSink {
    /// Gives those of `blobs` that are stored to the owner at once, durably, and
    /// returns the others. For a long list, call it with one part after the
    /// other: it costs as much as what is new to the owner, and a call keeps
    /// others from writing until it is done.
    pub fn claim(&self, blobs: &[BlobRef]) -> Result<Vec<BlobRef>> {
        let mut had = std::mem::take(&mut *self.given.lock());
        let missing = self.store.attach_stored(self.owner, blobs, &mut had)?;
        *self.given.lock() = had;
        Ok(missing)
    }
}

impl BlobSource for OwnerSink {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.store.enter().is_ok_and(|_shared| {
            let stored = self.store.has(blob);
            if stored {
                self.held.lock().insert(blob.hash, blob.len);
            }
            stored
        })
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        self.store.read(blob)
    }
}

impl BlobSink for OwnerSink {
    fn put(&self, blob: &BlobRef, bytes: &[u8]) -> Result<()> {
        check(blob, bytes)?;
        let _shared = self.store.enter()?;
        self.store.put_verified(blob, bytes)?;
        self.held.lock().insert(blob.hash, blob.len);
        Ok(())
    }

    fn flush(&self) -> Result<()> {
        let blobs: Vec<BlobRef> = self.held.lock().iter().map(|(&hash, &len)| BlobRef { hash, len }).collect();
        if blobs.is_empty() {
            return self.store.flush();
        }
        let given = std::mem::take(&mut *self.given.lock());
        *self.given.lock() = self.store.commit_more(self.owner, &blobs, |_| Ok(()), given)?;
        let mut held = self.held.lock();
        for blob in &blobs {
            held.remove(&blob.hash);
        }
        Ok(())
    }
}

impl Drop for OwnerSink {
    fn drop(&mut self) {
        self.store.state.lock().sinks.retain(|held| !Arc::ptr_eq(held, &self.held));
    }
}
