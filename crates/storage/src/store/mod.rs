//! The chunk store: historical and add-on content in pack files.
//!
//! **Durability.** `put` appends to a pack file and remembers the place in
//! memory. `flush` first makes the pack data durable and only then records the
//! places in the database, so a crash leaves at most unreferenced bytes, never a
//! record that points at missing data.
//!
//! **Lifetime.** A chunk lives while an [`Owner`] refers to it. A chunk that was
//! put by this process and has no owner yet is also safe from collection.
//!
//! **Concurrency.** Everything runs in parallel; hashing, compression, reading
//! and the flush to disk happen outside every exclusive lock. Collecting garbage
//! and moving the store go on beside other work and stop it only for moments,
//! in which nobody else holds `maintenance`:
//!
//! * A put, read or change of owners holds it, shared, from its first look at
//!   the index to its last use of what it found there, or until what it found or
//!   wrote is protected. Whoever holds it alone may therefore delete the chunks
//!   that nobody owns or protects, and packs without chunks.
//! * It is never taken twice by one thread.
//! * Lock order: `upkeep`, `maintenance`, `flushing`, then either the database
//!   and `state`, or `location`, the appender's, `saving` and `state`.

mod append;
mod codec;
#[cfg(test)]
mod copies;
#[cfg(test)]
mod faults;
mod gc;
mod index;
#[cfg(test)]
mod measure;
mod owners;
mod pack;
mod read;
mod refs;
mod relocate;
#[cfg(test)]
mod tests;
mod usage;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::{Condvar, Mutex, MutexGuard, RwLock, RwLockReadGuard};
use rusqlite::Connection;
use udm_core::blob::verify_blob;
use udm_core::limits::MAX_BLOB_BYTES;
use udm_core::{BlobRef, BlobSink, BlobSource, ContentHash, Error, ErrorKind, Result};

pub use gc::GcReport;
pub use owners::{Owner, OwnerSink};
pub(crate) use owners::{change_owner, delete_owner, move_owners};
pub use usage::{CollectionUsage, Lasting, PackageUsage, StoreUsage, VersionUsage, chunk_set};

use crate::Database;
use crate::repo::execute;
use append::Appender;
use index::{Lengths, Moved, Record, find, meta, set_meta};
use read::Readers;

const LOCK_FILE: &str = "store.lock";
/// Unrecorded chunks are flushed beyond this many, which bounds memory to some
/// 20 MB. Smaller batches would rewrite more of the index per chunk.
const MAX_PENDING: usize = 128 * 1024;

/// Chunks with their lengths.
type Held = Mutex<HashMap<ContentHash, u32>>;

#[derive(Default)]
struct State {
    /// Written to a pack, not yet recorded in the database.
    pending: HashMap<ContentHash, Record>,
    /// Copied to another pack, not yet recorded in the database.
    moved: Vec<Moved>,
    /// Being written right now; a second writer of the same chunk waits.
    writing: HashSet<ContentHash>,
    /// Packs with data that is not yet durable.
    dirty: HashMap<u32, Arc<File>>,
    /// Of what is recorded in the database.
    lengths: Lengths,
    /// Put directly and not yet given an owner.
    unclaimed: HashSet<ContentHash>,
    /// What each sink has put and not yet given to its owner.
    sinks: Vec<Arc<Held>>,
    /// A flush to disk failed, so what was written may be gone.
    failed: bool,
}

impl State {
    fn is_protected(&self, hash: &ContentHash) -> bool {
        self.unclaimed.contains(hash) || self.sinks.iter().any(|held| held.lock().contains_key(hash))
    }

    fn unrecorded(&self) -> usize {
        self.pending.len() + self.moved.len()
    }
}

struct Location {
    folder: PathBuf,
    readers: Readers,
    /// Held for as long as the store uses the folder.
    _lock: File,
}

/// Hash-addressed chunk storage; see the module documentation for guarantees.
pub struct ChunkStore {
    db: Database,
    /// One collection or move at a time.
    upkeep: Mutex<()>,
    maintenance: RwLock<()>,
    flushing: Mutex<()>,
    saving: Mutex<()>,
    location: RwLock<Location>,
    appender: Appender,
    state: Mutex<State>,
    written: Condvar,
    #[cfg(test)]
    probe: Arc<faults::Probe>,
}

fn text(folder: &Path) -> Result<&str> {
    folder.to_str().ok_or_else(|| Error::new(ErrorKind::UnsafePath, "the history folder name is not valid Unicode"))
}

fn check(blob: &BlobRef, bytes: &[u8]) -> Result<()> {
    if u64::from(blob.len) > MAX_BLOB_BYTES {
        return Err(Error::new(ErrorKind::LimitExceeded, "a data block is too large"));
    }
    verify_blob(blob, bytes)
}

fn damaged() -> Error {
    Error::new(ErrorKind::Corrupted, "stored history is damaged")
}

fn missing() -> Error {
    Error::new(ErrorKind::MissingData, "a needed data block is not available")
}

/// Takes the folder for this process and this database. Two users of one
/// folder would overwrite and collect each other's data. Packs without the
/// matching mark are somebody else's, unless `ours` says the database already
/// points here.
fn lock_folder(folder: &Path, store_id: &str, ours: bool) -> Result<File> {
    let path = folder.join(LOCK_FILE);
    let fail = || Error::io("could not open", &path);
    let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path).map_err(fail())?;
    file.try_lock().map_err(|_| Error::new(ErrorKind::Busy, "the history folder is in use by another program"))?;
    let mut found = Vec::new();
    (&file).take(64).read_to_end(&mut found).map_err(fail())?;
    if found != store_id.as_bytes() {
        if !(ours && found.is_empty()) && !pack::list(folder)?.is_empty() {
            return Err(Error::new(ErrorKind::Conflict, "the folder holds the history of another installation"));
        }
        file.set_len(0).and_then(|()| file.rewind()).map_err(fail())?;
        file.write_all(store_id.as_bytes()).and_then(|()| file.sync_all()).map_err(fail())?;
    }
    Ok(file)
}

/// The folder the database remembers, if the store is still there.
fn remembered(database: &Database) -> Result<Option<PathBuf>> {
    let Some(folder) = ChunkStore::remembered_folder(database)? else { return Ok(None) };
    // Tools that clean up lock files are no reason to give up the packs.
    if folder.join(LOCK_FILE).is_file() || (folder.is_dir() && !pack::list(&folder)?.is_empty()) {
        return Ok(Some(folder));
    }
    let nothing_stored = database.read(index::newest_pack)?.is_none();
    if nothing_stored && fs::create_dir_all(&folder).is_ok() {
        return Ok(Some(folder));
    }
    let message = format!("the history folder {} is not available", folder.display());
    Err(Error::new(ErrorKind::NotFound, message))
}

impl ChunkStore {
    /// Opens the store. `folder` is used for a new database; afterwards the
    /// database remembers where the store is, also after [`ChunkStore::move_to`].
    ///
    /// Fails with [`ErrorKind::Busy`] while another process has it open,
    /// [`ErrorKind::NotFound`] if the remembered folder is not there, for
    /// example on a disconnected drive (see [`ChunkStore::start_over`]), and
    /// [`ErrorKind::Conflict`] if `folder` holds the packs of another database.
    pub fn open(folder: &Path, database: &Database) -> Result<Self> {
        Self::open_with(folder, database, pack::TARGET)
    }

    fn open_with(folder: &Path, database: &Database, target: u64) -> Result<Self> {
        let recorded = remembered(database)?;
        let folder = match &recorded {
            Some(recorded) => recorded.clone(),
            None => {
                fs::create_dir_all(folder).map_err(Error::io("could not create folder", folder))?;
                std::path::absolute(folder).map_err(Error::io("could not resolve", folder))?
            }
        };
        let store_id = database.write(|tx| {
            if let Some(id) = meta(tx, "store_id")? {
                return Ok(id);
            }
            let id = uuid::Uuid::new_v4().to_string();
            set_meta(tx, "store_id", &id)?;
            Ok(id)
        })?;
        let lock = lock_folder(&folder, &store_id, recorded.is_some())?;
        if recorded.is_none() {
            let text = text(&folder)?;
            database.write(|tx| set_meta(tx, "store_folder", text))?;
        }

        let packs = pack::list(&folder)?;
        let newest = database.read(index::newest_pack)?;
        // Continue the newest pack rather than starting one per run, unless it
        // lost something: its old places must not be given out again.
        let open = packs.last().copied().filter(|&(pack, length)| {
            length < target && newest.is_some_and(|(known, end)| known == pack && end <= length)
        });
        let highest = packs.last().map(|p| p.0).max(newest.map(|n| n.0));
        let appender = Appender::new(&folder, open, highest.map_or(1, |pack| pack.saturating_add(1)), target)?;
        let readers = Readers::new(&folder);
        let store = Self {
            db: database.clone(),
            upkeep: Mutex::default(),
            maintenance: RwLock::default(),
            flushing: Mutex::default(),
            saving: Mutex::default(),
            location: RwLock::new(Location { folder, readers, _lock: lock }),
            appender,
            state: Mutex::new(State { lengths: Lengths::of(&packs), ..State::default() }),
            written: Condvar::new(),
            #[cfg(test)]
            probe: Arc::default(),
        };
        store.remove_leftovers()?;
        Ok(store)
    }

    /// Forgets everything stored and begins an empty store in `folder`: the way
    /// out when the remembered folder is gone for good. Versions and add-ons
    /// stay listed, but their content is no longer available on this device.
    /// Deletes no files.
    pub fn start_over(folder: &Path, database: &Database) -> Result<Self> {
        if folder.is_dir() && !pack::list(folder)?.is_empty() {
            return Err(Error::new(ErrorKind::Conflict, "the chosen folder already contains stored history"));
        }
        if let Ok(Some(old)) = remembered(database) {
            // Not while somebody uses it.
            let id = database.read(|c| meta(c, "store_id"))?.unwrap_or_default();
            drop(lock_folder(&old, &id, true)?);
        }
        database.write(|tx| {
            for query in [
                "DELETE FROM owners",
                "DELETE FROM blobs",
                "DELETE FROM store_leftovers",
                "DELETE FROM meta WHERE key IN ('store_folder', 'store_id', 'newest_pack')",
                // Safety copies are to be made again.
                "UPDATE collections SET copied = NULL, copied_before = NULL, gathered = NULL, gathered_by = NULL",
            ] {
                execute(tx, query, [])?;
            }
            Ok(())
        })?;
        Self::open(folder, database)
    }

    /// The folder a database says its store is in, whether or not it is there.
    /// `None` before the first use.
    pub fn remembered_folder(database: &Database) -> Result<Option<PathBuf>> {
        Ok(database.read(|c| meta(c, "store_folder"))?.map(PathBuf::from))
    }

    /// Where the pack files are.
    pub fn folder(&self) -> PathBuf {
        self.location.read().folder.clone()
    }

    fn usable(&self, state: &State) -> Result<()> {
        if state.failed {
            return Err(Error::new(ErrorKind::Io, "saving history failed earlier; restart the app and try again"));
        }
        Ok(())
    }

    /// The store cannot be used inside [`Database::batch`]: this thread would
    /// hold the database while waiting for somebody who waits for the database.
    fn check_no_batch(&self) -> Result<()> {
        if self.db.in_batch() {
            return Err(Error::internal("the history store cannot be used inside a batch of changes"));
        }
        Ok(())
    }

    /// Keeps chunks and packs from being deleted; see the module documentation.
    fn enter(&self) -> Result<RwLockReadGuard<'_, ()>> {
        self.check_no_batch()?;
        Ok(self.maintenance.read())
    }

    /// Where the newest pack ends. After the next flush, the index has every
    /// chunk that was put before that place.
    fn position(&self) -> (u32, u64) {
        // Nobody is between writing a chunk and announcing it.
        let _pause = self.maintenance.write();
        self.appender.position()
    }

    /// Tests stop, fail or look around at these places.
    #[inline(always)]
    fn reached(&self, _place: &'static str) -> Result<()> {
        #[cfg(test)]
        self.probe.reached(_place)?;
        Ok(())
    }

    /// Writes one chunk unless it is stored already. The caller has verified it,
    /// and holds `maintenance` until it has protected it.
    fn put_verified(&self, blob: &BlobRef, bytes: &[u8]) -> Result<()> {
        {
            let mut state = self.state.lock();
            self.usable(&state)?;
            loop {
                if state.pending.contains_key(&blob.hash) {
                    return Ok(());
                }
                if state.writing.insert(blob.hash) {
                    break;
                }
                self.written.wait(&mut state);
            }
        }
        let claim = Claim { store: self, hash: blob.hash };
        if self.recorded(&blob.hash)?.is_some_and(|found| found.len == blob.len) {
            return Ok(());
        }
        let unrecorded = codec::encode(bytes, |codec, data| {
            self.append(data, blob.len, codec, |state, record| {
                state.pending.insert(blob.hash, record);
                state.unrecorded()
            })
        })?;
        drop(claim);
        self.flush_if_many(unrecorded)
    }

    /// Appends stored bytes to the packs. `register` must add the record to
    /// what the next flush records.
    fn append<T>(&self, data: &[u8], len: u32, codec: u8, register: impl FnOnce(&mut State, Record) -> T) -> Result<T> {
        let location = self.location.read();
        let placed = self.appender.append(&location.folder, data, len, codec)?;
        let registered = {
            let mut state = self.state.lock();
            state.dirty.entry(placed.record.pack).or_insert(placed.file);
            register(&mut state, placed.record)
        };
        if let Some((number, file)) = placed.closed {
            // Saving a full pack now, while others fill the next one, keeps the
            // flush at the end short.
            self.appender.settle(&location.folder)?;
            self.save_pack(&location.folder, number, &file)?;
        }
        Ok(registered)
    }

    /// Makes a pack durable. The system reports lost data to only one caller, so
    /// they take turns and the others are told by `failed`.
    fn save_pack(&self, folder: &Path, number: u32, file: &File) -> Result<()> {
        let _turn = self.saving.lock();
        self.usable(&self.state.lock())?;
        #[cfg(test)]
        let length = file.metadata().unwrap().len();
        let saved = self
            .reached("save pack")
            .and_then(|()| file.sync_data().map_err(Error::io("could not save", pack::path(folder, number))));
        if saved.is_err() {
            self.state.lock().failed = true;
        }
        #[cfg(test)]
        self.probe.saved(number, length);
        saved
    }

    /// The database's record of a chunk, if its content should be there.
    fn recorded(&self, hash: &ContentHash) -> Result<Option<Record>> {
        let found = self.db.lookup(|c| find(c, hash))?;
        Ok(found.filter(|f| !f.bad && self.state.lock().lengths.holds(&f.record)).map(|f| f.record))
    }

    /// Where a chunk is, and whether it may not have been written out yet.
    fn locate(&self, hash: &ContentHash) -> Result<Option<(Record, bool)>> {
        let pending = self.state.lock().pending.get(hash).copied();
        match pending {
            Some(record) => Ok(Some((record, true))),
            None => Ok(self.recorded(hash)?.map(|record| (record, false))),
        }
    }

    fn has(&self, blob: &BlobRef) -> bool {
        self.locate(&blob.hash).is_ok_and(|found| found.is_some_and(|(record, _)| record.len == blob.len))
    }

    /// The chunk's bytes from this place, or `None` if they are not intact.
    fn read_at(&self, blob: &BlobRef, record: &Record, fresh: bool) -> Result<Option<Vec<u8>>> {
        if u64::from(record.stored) > MAX_BLOB_BYTES {
            return Ok(None);
        }
        let location = self.location.read();
        if fresh {
            self.appender.settle(&location.folder)?;
        }
        let read = codec::decode_with(record.codec, record.stored as usize, record.len as usize, |buffer| {
            location.readers.read(&location.folder, record.pack, record.start, buffer)
        });
        match read {
            Ok(bytes) => Ok(bytes.filter(|bytes| verify_blob(blob, bytes).is_ok())),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // The whole pack is gone, not only this chunk.
                self.state.lock().lengths.forget(record.pack);
                Err(missing())
            }
            Err(e) => Err(Error::io("could not read", pack::path(&location.folder, record.pack))(e)),
        }
    }

    /// Whoever gets here first flushes for everybody. The others go on until
    /// there is twice as much.
    fn flush_if_many(&self, unrecorded: usize) -> Result<()> {
        if unrecorded < MAX_PENDING {
            return Ok(());
        }
        let turn = if unrecorded < 2 * MAX_PENDING { self.flushing.try_lock() } else { Some(self.flushing.lock()) };
        // While waiting, somebody else may have done it.
        match turn.filter(|_| self.state.lock().unrecorded() >= MAX_PENDING) {
            Some(turn) => self.commit_in_turn(turn, |_| Ok(())),
            None => Ok(()),
        }
    }

    /// Makes everything put so far durable and recorded, together with what
    /// `work` changes in the database. If either fails, nothing is recorded and
    /// what was put stays for the next attempt.
    fn commit<T>(&self, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.commit_in_turn(self.flushing.lock(), work)
    }

    fn commit_in_turn<T>(&self, _turn: MutexGuard<()>, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let (mut pending, moved, dirty) = {
            let mut state = self.state.lock();
            self.usable(&state)?;
            let pending: Vec<_> = state.pending.iter().map(|(h, r)| (*h, *r)).collect();
            (pending, std::mem::take(&mut state.moved), std::mem::take(&mut state.dirty))
        };
        let nothing_new = pending.is_empty() && moved.is_empty();
        let saved = if nothing_new { Ok(()) } else { self.save(&dirty) };
        let result = saved.and_then(|()| {
            let mut ends = BTreeMap::new();
            for record in pending.iter().map(|(_, r)| r).chain(moved.iter().map(|m| &m.to)) {
                let end = ends.entry(record.pack).or_insert(0);
                *end = record.end().max(*end);
            }
            {
                let mut state = self.state.lock();
                ends.iter().for_each(|(pack, end)| state.lengths.grow(*pack, *end));
            }
            pending.sort_unstable_by_key(|(hash, _)| *hash);
            self.db.write(|tx| {
                if !nothing_new {
                    index::insert(tx, &pending, &ends)?;
                    index::relocate(tx, &moved)?;
                }
                work(tx)
            })
        });
        let mut state = self.state.lock();
        match &result {
            Ok(_) => {
                for (hash, record) in &pending {
                    // It may have been found damaged and written again.
                    if state.pending.get(hash) == Some(record) {
                        state.pending.remove(hash);
                    }
                }
            }
            Err(_) => {
                for (number, file) in dirty {
                    state.dirty.entry(number).or_insert(file);
                }
                state.moved.extend(moved);
            }
        }
        drop(state);
        result.and_then(|value| self.reached("recorded").map(|()| value))
    }

    /// Everything appended so far survives a power loss.
    fn save(&self, dirty: &HashMap<u32, Arc<File>>) -> Result<()> {
        let location = self.location.read();
        self.appender.settle(&location.folder)?;
        self.reached("written")?;
        dirty.iter().try_for_each(|(number, file)| self.save_pack(&location.folder, *number, file))?;
        self.reached("saved")
    }

    fn flush_shared(&self) -> Result<()> {
        let turn = self.flushing.lock();
        let nothing = {
            let state = self.state.lock();
            self.usable(&state)?;
            state.unrecorded() == 0
        };
        if nothing { Ok(()) } else { self.commit_in_turn(turn, |_| Ok(())) }
    }

    /// Takes a chunk that failed verification at this place out of use, so that
    /// it is not reported as available and the next `put` writes it again.
    fn discard(&self, hash: &ContentHash, at: &Record) {
        {
            let mut state = self.state.lock();
            if state.pending.get(hash) == Some(at) {
                state.pending.remove(hash);
            }
        }
        if let Err(error) = self.db.write(|tx| index::mark_bad(tx, hash, at)) {
            tracing::warn!("could not mark a damaged data block: {error}");
        }
    }
}

/// Releases the right to write a chunk, also when writing failed.
struct Claim<'a> {
    store: &'a ChunkStore,
    hash: ContentHash,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.store.state.lock().writing.remove(&self.hash);
        self.store.written.notify_all();
    }
}

impl BlobSource for ChunkStore {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.enter().is_ok_and(|_shared| self.has(blob))
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        if u64::from(blob.len) > MAX_BLOB_BYTES {
            return Err(Error::new(ErrorKind::LimitExceeded, "a data block is too large"));
        }
        let _shared = self.enter()?;
        let (record, fresh) = self.locate(&blob.hash)?.filter(|(r, _)| r.len == blob.len).ok_or_else(missing)?;
        match self.read_at(blob, &record, fresh)? {
            Some(bytes) => Ok(bytes),
            None => {
                self.discard(&blob.hash, &record);
                Err(damaged())
            }
        }
    }
}

impl BlobSink for ChunkStore {
    /// Stores a chunk that belongs to nobody yet. It is safe from collection
    /// until an owner gets it or the process ends, which takes some 50 bytes of
    /// memory. See [`ChunkStore::sink`] for data that should have an owner at
    /// once.
    fn put(&self, blob: &BlobRef, bytes: &[u8]) -> Result<()> {
        check(blob, bytes)?;
        let _shared = self.enter()?;
        self.put_verified(blob, bytes)?;
        self.state.lock().unclaimed.insert(blob.hash);
        Ok(())
    }

    fn flush(&self) -> Result<()> {
        let _shared = self.enter()?;
        self.flush_shared()
    }
}
