//! How much space things take, and whether a version can be restored offline.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, params};
use udm_core::{BlobRef, BuildId, CollectionId, ContentHash, Error, ErrorKind, Manifest, PackageId, Result};

use super::index::Lengths;
use super::owners::{CACHE, Listed, PACKAGE, PROFILE_ORIGINALS, TRANSACTION, VERSION, owned, row_id};
use super::refs::IdSet;
use super::{ChunkStore, Owner, find, pack};
use crate::repo::rows;

/// What a collection holds for good, see [`ChunkStore::lasting`].
pub struct Lasting(IdSet);

/// Space one kept version takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionUsage {
    pub build: BuildId,
    /// Uncompressed size of the chunks kept for it.
    pub logical_bytes: u64,
    /// Their size on disk, including ones shared with others.
    pub stored_bytes: u64,
    /// Size on disk of what only this version needs: freed by removing it.
    pub unique_bytes: u64,
}

/// Space one add-on takes on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageUsage {
    pub package: PackageId,
    /// Including what is shared with others.
    pub stored_bytes: u64,
    /// What only this add-on needs: freed by removing it.
    pub unique_bytes: u64,
}

/// Space one collection takes. Every chunk counts once in each total.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollectionUsage {
    /// Sum over kept versions, as if nothing were shared or compressed.
    pub logical_bytes: u64,
    /// On disk, for everything of this collection.
    pub stored_bytes: u64,
    /// On disk, for kept versions.
    pub history_bytes: u64,
    /// On disk, for add-ons and originals that kept versions do not need.
    pub profile_bytes: u64,
    pub versions: Vec<VersionUsage>,
    pub packages: Vec<PackageUsage>,
}

/// Space the whole store takes, by what it is for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreUsage {
    /// Only collections that have something stored.
    pub collections: HashMap<CollectionId, CollectionUsage>,
    /// On disk, for unfinished updates and cached downloads alone.
    pub temporary_bytes: u64,
}

/// The chunks of a manifest, for [`ChunkStore::missing_blobs`].
pub fn chunk_set(manifest: &Manifest) -> HashSet<ContentHash> {
    let mut set = HashSet::with_capacity(manifest.chunk_count());
    set.extend(manifest.files.iter().flat_map(|f| f.chunks.iter().map(|c| c.hash)));
    set
}

struct OwnerRow {
    id: i64,
    kind: u8,
    key: Vec<u8>,
    collection: Option<CollectionId>,
}

fn damaged() -> Error {
    Error::new(ErrorKind::Database, "the app's data about stored history is damaged")
}

impl OwnerRow {
    fn is_temporary(&self) -> bool {
        matches!(self.kind, TRANSACTION | CACHE)
    }

    /// By collection, versions before the rest.
    fn all(connection: &Connection) -> Result<Vec<Self>> {
        rows(connection, "SELECT id, kind, key, collection FROM owners ORDER BY collection, kind, key", [], |r| {
            let collection: Option<[u8; 16]> = r.get(3)?;
            Ok(Self {
                id: r.get(0)?,
                kind: r.get(1)?,
                key: r.get(2)?,
                collection: collection.map(|c| CollectionId(uuid::Uuid::from_bytes(c))),
            })
        })
    }
}

fn usage(connection: &Connection) -> Result<StoreUsage> {
    let owners = OwnerRow::all(connection)?;
    let (mut once, mut shared, mut lasting) = (IdSet::default(), IdSet::default(), IdSet::default());
    for owner in &owners {
        owned(connection, owner.id, |chunk| {
            if !once.insert(chunk.id) {
                shared.insert(chunk.id);
            }
            if !owner.is_temporary() {
                lasting.insert(chunk.id);
            }
        })?;
    }
    drop(once);

    let mut result = StoreUsage::default();
    for group in owners.chunk_by(|a, b| a.collection == b.collection) {
        let mut counted = IdSet::default();
        let mut of = CollectionUsage::default();
        for owner in group {
            let (mut logical, mut stored, mut unique, mut added) = (0u64, 0u64, 0u64, 0u64);
            owned(connection, owner.id, |chunk| {
                let size = u64::from(chunk.stored);
                logical += u64::from(chunk.len);
                stored += size;
                unique += if shared.contains(chunk.id) { 0 } else { size };
                let counts = !(owner.is_temporary() && lasting.contains(chunk.id));
                added += if counts && counted.insert(chunk.id) { size } else { 0 };
            })?;
            match owner.kind {
                _ if owner.is_temporary() => result.temporary_bytes += added,
                VERSION => {
                    let build = owner.key.get(16..).and_then(|b| b.try_into().ok()).map(BuildId).ok_or_else(damaged)?;
                    of.logical_bytes += logical;
                    of.history_bytes += added;
                    of.versions.push(VersionUsage {
                        build,
                        logical_bytes: logical,
                        stored_bytes: stored,
                        unique_bytes: unique,
                    });
                }
                kind => {
                    of.profile_bytes += added;
                    if kind == PACKAGE {
                        let key = uuid::Uuid::from_slice(&owner.key).map_err(|_| damaged())?;
                        let package = PackageId(key);
                        of.packages.push(PackageUsage { package, stored_bytes: stored, unique_bytes: unique });
                    }
                }
            }
        }
        of.stored_bytes = of.history_bytes + of.profile_bytes;
        if let Some(collection) = group[0].collection {
            result.collections.insert(collection, of);
        }
    }
    Ok(result)
}

impl ChunkStore {
    /// Bytes of all pack files.
    pub fn total_bytes(&self) -> Result<u64> {
        Ok(pack::list(&self.folder())?.iter().map(|p| p.1).sum())
    }

    /// Space by collection, version and add-on, from the index alone. Takes
    /// some 20 ms per million chunks.
    pub fn usage(&self) -> Result<StoreUsage> {
        self.db.read(usage)
    }

    /// What releasing all of these owners would free on disk, given that chunks
    /// may be shared among them and with others, and that those in `needed` stay.
    pub fn freed_by_releasing(&self, owners: &[Owner], needed: &[BlobRef]) -> Result<u64> {
        self.db.read(|c| {
            let ids = owners.iter().map(|owner| row_id(c, *owner)).collect::<Result<Vec<_>>>()?;
            let going: HashSet<i64> = ids.into_iter().flatten().collect();
            let mut staying = Listed::default();
            staying.update_without(c, owners, needed)?;
            let mut freed = 0;
            for owner in going {
                owned(c, owner, |chunk| {
                    freed += if staying.ids.insert(chunk.id) { u64::from(chunk.stored) } else { 0 };
                })?;
            }
            Ok(freed)
        })
    }

    /// What an owner has on disk, shared with others or not.
    pub fn owned_bytes(&self, owner: Owner) -> Result<u64> {
        self.db.read(|c| {
            let mut bytes = 0;
            if let Some(owner) = row_id(c, owner)? {
                owned(c, owner, |chunk| bytes += u64::from(chunk.stored))?;
            }
            Ok(bytes)
        })
    }

    /// What each version takes on disk beyond the ones before it in `builds`.
    /// With [`crate::retention::cost_order`] this makes budgets exact.
    pub fn added_bytes(&self, collection: CollectionId, builds: &[BuildId]) -> Result<Vec<u64>> {
        self.db.read(|c| {
            let mut counted = IdSet::default();
            let of = |build: &BuildId| {
                let mut added = 0;
                if let Some(owner) = row_id(c, Owner::Version { collection, build: *build })? {
                    owned(c, owner, |chunk| {
                        added += if counted.insert(chunk.id) { u64::from(chunk.stored) } else { 0 };
                    })?;
                }
                Ok(added)
            };
            builds.iter().map(of).collect()
        })
    }

    /// The chunks of `target` that are neither in the store nor in
    /// `available` (for example the [`chunk_set`] of the installed version), in
    /// the order of the file list. Empty means the version can be installed
    /// offline. A chunk whose pack file is gone or cut short counts as missing;
    /// damage inside a file is only found by reading it.
    pub fn missing_blobs(&self, target: &Manifest, available: &HashSet<ContentHash>) -> Result<Vec<BlobRef>> {
        let chunks = target.files.iter().flat_map(|f| &f.chunks).filter(|chunk| !available.contains(&chunk.hash));
        let chunks = chunks.map(|chunk| BlobRef { hash: chunk.hash, len: chunk.len });
        let mut missing: HashSet<BlobRef> = self.missing(chunks.clone().collect())?.into_iter().collect();
        Ok(if missing.is_empty() { Vec::new() } else { chunks.filter(|blob| missing.remove(blob)).collect() })
    }

    /// The chunks that stay until somebody decides something about this very
    /// collection: those of its kept versions, its add-ons and the original
    /// files behind them. What only another collection keeps goes when that one
    /// no longer needs it. For [`ChunkStore::passing`]; it reads every list of
    /// those owners, so ask once for many questions.
    pub fn lasting(&self, collection: CollectionId) -> Result<Lasting> {
        self.db.read(|c| {
            let mut ids = IdSet::default();
            let query = "SELECT id FROM owners WHERE collection = ?1 AND kind IN (?2, ?3, ?4)";
            let wanted = params![collection.0.as_bytes(), VERSION, PACKAGE, PROFILE_ORIGINALS];
            for owner in rows(c, query, wanted, |r| r.get(0))? {
                owned(c, owner, |chunk| _ = ids.insert(chunk.id))?;
            }
            Ok(Lasting(ids))
        })
    }

    /// Those of `wanted` that nothing holds for good, stored or not. A block
    /// that only an unfinished download has, or nobody, can be collected at any
    /// moment, so nothing that relies on it may be promised.
    pub fn passing(&self, lasting: &Lasting, mut wanted: Vec<BlobRef>) -> Result<Vec<BlobRef>> {
        wanted.sort_unstable();
        wanted.dedup();
        self.db.read(|c| {
            let mut passing = Vec::new();
            for blob in wanted {
                if find(c, &blob.hash)?.is_none_or(|found| !lasting.0.contains(found.id)) {
                    passing.push(blob);
                }
            }
            Ok(passing)
        })
    }

    /// Those of `wanted` that are not in the store, each once and by hash. See
    /// [`ChunkStore::missing_blobs`]. Much faster than asking for one at a time.
    pub fn missing(&self, mut wanted: Vec<BlobRef>) -> Result<Vec<BlobRef>> {
        let _shared = self.enter()?;
        self.flush_shared()?;
        // Looked up in the order of the index, each chunk once.
        wanted.sort_unstable();
        wanted.dedup();
        let mut missing = Vec::new();
        // Where the index has those that the packs do not show. That is not yet
        // a loss: a collection may have moved one since the packs were listed.
        let mut doubtful: HashMap<BlobRef, (u32, u64)> = HashMap::new();
        while !wanted.is_empty() {
            // What is really there now, not what was there at the start.
            let lengths = Lengths::of(&pack::list(&self.folder())?);
            self.reached("packs listed")?;
            wanted = self.db.read(|c| {
                let mut again = Vec::new();
                for blob in wanted {
                    match find(c, &blob.hash)?.filter(|f| !f.bad && f.record.len == blob.len) {
                        None => missing.push(blob),
                        Some(found) if lengths.holds(&found.record) => {}
                        Some(found) => {
                            let at = (found.record.pack, found.record.start);
                            // Lost, if it is still said to be where it is not.
                            if doubtful.insert(blob, at) == Some(at) {
                                missing.push(blob);
                            } else {
                                again.push(blob);
                            }
                        }
                    }
                }
                Ok(again)
            })?;
        }
        missing.sort_unstable();
        Ok(missing)
    }
}
