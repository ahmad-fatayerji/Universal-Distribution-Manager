//! Remembering what was read, so that an unchanged file is not read again.
//!
//! Cached content is a hint about a file in one exact state: path, size, both
//! timestamps at full precision, volume, file id and chunking must all match.
//! Every row is checksummed. Losing the cache only costs time, so nothing is
//! ever flushed to disk for its sake, and a damaged one is thrown away.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use rusqlite::{Connection, ErrorCode, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use udm_core::{ChunkRef, ChunkingParams, ContentHash, Error, ErrorKind, RelPath, Result};
use udm_platform::FileStamp;

const SCHEMA_VERSION: i64 = 2;
const PAGE_BYTES: i64 = 8192;
/// Room for about 7 TB of files in chunks of 64 KiB, or for well over ten
/// million small files. Beyond it the folders scanned longest ago are forgotten.
const MAX_BYTES: i64 = 4 * 1024 * 1024 * 1024;

/// One file to remember.
#[derive(Debug, Clone)]
pub struct CacheEntry {
    pub path: RelPath,
    pub stamp: FileStamp,
    pub hash: ContentHash,
    pub chunks: Vec<ChunkRef>,
}

/// The content of a file as last read.
#[derive(Debug, Clone, Copy)]
pub struct Remembered<'a> {
    pub hash: ContentHash,
    /// Encoded, because not every caller needs them.
    chunks: &'a [u8],
}

impl Remembered<'_> {
    pub fn chunks(&self) -> Vec<ChunkRef> {
        let chunk = |bytes: &[u8; CHUNK]| {
            let (hash, len) = bytes.split_at(32);
            ChunkRef {
                hash: ContentHash(hash.try_into().expect("split at 32")),
                len: u32::from_le_bytes(len.try_into().expect("4 of 36 bytes are left")),
            }
        };
        self.chunks.as_chunks().0.iter().map(chunk).collect()
    }
}

/// What a finished scan saw besides the content of its files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanRecord {
    /// The scope named individual files.
    pub only: bool,
    /// Named files that were not there.
    pub absent: Vec<RelPath>,
    /// Excluded and unsupported paths.
    pub ignored: Vec<String>,
}

/// Calls may come from several threads. A cache only ever saves work:
/// implementations leave out what they are not sure of.
pub trait ScanCache: Send + Sync {
    /// Calls `found` with the position and content of each of the `files`,
    /// which are sorted by path, that was stored in exactly this state.
    fn recall(
        &self,
        root: &Path,
        chunking: ChunkingParams,
        files: &[(&RelPath, FileStamp)],
        found: &mut dyn FnMut(usize, Remembered),
    );
    /// Stores a batch of files as one unit.
    fn store(&self, root: &Path, chunking: ChunkingParams, entries: &[CacheEntry]) -> Result<()>;
    /// Ends a scan: keeps only `present` (sorted) for this folder.
    fn finish(&self, root: &Path, present: &[&RelPath], record: &ScanRecord) -> Result<()>;
    /// What the last finished scan of the folder recorded.
    fn record(&self, root: &Path) -> Option<ScanRecord>;
}

// A row is `state | hash | chunks | checksum`. The checksum ties it to its path.
const STATE: usize = 12 + 36;
const CHUNK: usize = 36;
const CHECKSUM: usize = 16;

fn checksum(key: &str, body: &[u8]) -> [u8; CHECKSUM] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&(key.len() as u64).to_le_bytes()).update(key.as_bytes()).update(body);
    hasher.finalize().as_bytes()[..CHECKSUM].try_into().expect("a hash is longer than the checksum")
}

fn unseal<'a>(key: &str, data: &'a [u8]) -> Option<&'a [u8]> {
    let (body, sum) = data.split_at_checked(data.len().checked_sub(CHECKSUM)?)?;
    (checksum(key, body) == sum).then_some(body)
}

fn state(chunking: ChunkingParams, stamp: &FileStamp) -> [u8; STATE] {
    let mut out = [0; STATE];
    let mut at = 0;
    let mut put = |bytes: &[u8]| {
        out[at..at + bytes.len()].copy_from_slice(bytes);
        at += bytes.len();
    };
    for number in [chunking.min, chunking.avg, chunking.max, stamp.volume] {
        put(&number.to_le_bytes());
    }
    for number in [stamp.size, stamp.modified, stamp.changed, stamp.file_id] {
        put(&number.to_le_bytes());
    }
    out
}

fn encode(chunking: ChunkingParams, entry: &CacheEntry) -> Vec<u8> {
    let mut row = Vec::with_capacity(STATE + 32 + entry.chunks.len() * CHUNK + CHECKSUM);
    row.extend_from_slice(&state(chunking, &entry.stamp));
    row.extend_from_slice(&entry.hash.0);
    for chunk in &entry.chunks {
        row.extend_from_slice(&chunk.hash.0);
        row.extend_from_slice(&chunk.len.to_le_bytes());
    }
    let sum = checksum(entry.path.as_str(), &row);
    row.extend_from_slice(&sum);
    row
}

fn decode<'a>(path: &str, expected: &[u8; STATE], row: &'a [u8]) -> Option<Remembered<'a>> {
    // Cheap first: most rows that do not apply are about an earlier state.
    let content = row.strip_prefix(expected)?;
    unseal(path, row)?;
    let (hash, chunks) = content[..content.len() - CHECKSUM].split_first_chunk::<32>()?;
    chunks.len().is_multiple_of(CHUNK).then_some(Remembered { hash: ContentHash(*hash), chunks })
}

fn database(error: rusqlite::Error) -> Error {
    Error::new(ErrorKind::Database, format!("the scan cache failed: {error}"))
}

fn is_damage(error: &rusqlite::Error) -> bool {
    matches!(error.sqlite_error_code(), Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase))
}

/// Two spellings of a folder must find the same rows.
fn root_key(root: &Path) -> String {
    let real = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_owned());
    real.to_string_lossy().to_lowercase()
}

/// One SQLite database shared by all folders.
pub struct SqliteScanCache {
    path: PathBuf,
    limit: i64,
    /// Separate connections, so that lookups do not wait for a batch to commit.
    /// Whoever needs both takes the reader first.
    reader: Mutex<Connection>,
    writer: Mutex<Connection>,
}

impl SqliteScanCache {
    /// Opens or creates the cache. An unreadable or outdated file is replaced by
    /// an empty one, now or when the damage is found; a file that is merely in
    /// use is an error and left alone.
    pub fn open(path: &Path) -> Result<Self> {
        Self::with_limit(path, MAX_BYTES)
    }

    fn with_limit(path: &Path, limit: i64) -> Result<Self> {
        let connections = match connect(path, limit) {
            Ok(connections) => connections,
            Err(error)
                if matches!(error.sqlite_error_code(), Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)) =>
            {
                return Err(database(error));
            }
            Err(error) => {
                tracing::warn!(%error, "discarding an unreadable scan cache");
                delete(path)?;
                connect(path, limit).map_err(database)?
            }
        };
        let (reader, writer) = connections;
        Ok(Self { path: path.to_owned(), limit, reader: Mutex::new(reader), writer: Mutex::new(writer) })
    }

    /// Replaces a database that turned out to be damaged by an empty one.
    fn start_over(&self) -> Result<()> {
        let (mut reader, mut writer) = (self.reader.lock(), self.writer.lock());
        // Closes the files, which could not be deleted otherwise.
        *reader = Connection::open_in_memory().map_err(database)?;
        *writer = Connection::open_in_memory().map_err(database)?;
        delete(&self.path)?;
        (*reader, *writer) = connect(&self.path, self.limit).map_err(database)?;
        Ok(())
    }

    /// Turns the outcome of a database call into ours. Damage is repaired by
    /// starting over. No lock may be held.
    fn settle<T>(&self, result: rusqlite::Result<T>) -> Result<T> {
        result.map_err(|error| {
            if is_damage(&error) {
                tracing::warn!(%error, "discarding a damaged scan cache");
                if let Err(error) = self.start_over() {
                    tracing::warn!(%error, "the scan cache could not be replaced");
                }
            }
            database(error)
        })
    }

    /// Runs one write transaction.
    fn write<T>(&self, run: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        let result = (|| {
            let mut writer = self.writer.lock();
            let transaction = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let value = run(&transaction)?;
            transaction.commit()?;
            Ok(value)
        })();
        self.settle(result)
    }

    /// Forgets every folder not in `keep`, and returns how many files were
    /// dropped. Call with the folders the user still has.
    pub fn prune(&self, keep: &[PathBuf]) -> Result<u64> {
        let keep: Vec<String> = keep.iter().map(|p| root_key(p)).collect();
        self.write(|db| {
            let mut statement = db.prepare("SELECT id, root FROM roots")?;
            let stored: Vec<(i64, String)> =
                statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            let gone = stored.iter().filter(|(_, root)| !keep.contains(root));
            gone.map(|(id, _)| forget(db, *id)).sum()
        })
    }
}

fn delete(path: &Path) -> Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match std::fs::remove_file(&name) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Error::io("could not remove", &name)(e)),
            _ => {}
        }
    }
    Ok(())
}

/// The connections to read and to write with.
fn connect(path: &Path, limit: i64) -> rusqlite::Result<(Connection, Connection)> {
    let open = || -> rusqlite::Result<Connection> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        // Survives a crash of this program. After a power failure the file may
        // be damaged, which is noticed like any other damage.
        connection.pragma_update(None, "synchronous", "OFF")?;
        Ok(connection)
    };
    let writer = open()?;
    let version: i64 = writer.pragma_query_value(None, "user_version", |r| r.get(0))?;
    // Zero with tables present would be somebody else's database.
    let tables: i64 = writer.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
    if version != SCHEMA_VERSION {
        if version != 0 || tables != 0 {
            return Err(rusqlite::Error::InvalidQuery);
        }
        writer.pragma_update(None, "page_size", PAGE_BYTES)?;
    }
    writer.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
    // Room beyond the limit for the scan that exceeds it, then writes fail.
    writer.pragma_update_and_check(None, "max_page_count", limit / PAGE_BYTES * 2, |_| Ok(()))?;
    if version != SCHEMA_VERSION {
        writer.execute_batch(&format!(
            "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS roots (
                 id INTEGER PRIMARY KEY, root TEXT NOT NULL UNIQUE, record BLOB, used INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS files (
                 root INTEGER NOT NULL, path TEXT NOT NULL, data BLOB NOT NULL, PRIMARY KEY (root, path)
             ) WITHOUT ROWID;
             PRAGMA user_version = {SCHEMA_VERSION};
             COMMIT;"
        ))?;
    }
    Ok((open()?, writer))
}

fn root_id(db: &Connection, root: &str) -> rusqlite::Result<Option<i64>> {
    db.query_row("SELECT id FROM roots WHERE root = ?1", [root], |r| r.get(0)).optional()
}

fn root_id_or_new(db: &Connection, root: &str) -> rusqlite::Result<i64> {
    if let Some(id) = root_id(db, root)? {
        return Ok(id);
    }
    db.execute("INSERT INTO roots (root, used) VALUES (?1, ?2)", params![root, unix_millis()])?;
    Ok(db.last_insert_rowid())
}

fn unix_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}

fn forget(db: &Connection, root: i64) -> rusqlite::Result<u64> {
    let dropped = db.execute("DELETE FROM files WHERE root = ?1", [root])?;
    db.execute("DELETE FROM roots WHERE id = ?1", [root])?;
    Ok(dropped as u64)
}

/// Deletes the rows of a folder that are not in `present`, which is sorted.
fn retain(db: &Connection, root: i64, present: &[&RelPath]) -> rusqlite::Result<()> {
    let mut gone: Vec<String> = Vec::new();
    let mut statement = db.prepare("SELECT path FROM files WHERE root = ?1 ORDER BY path")?;
    let mut rows = statement.query([root])?;
    let mut present = present.iter().map(|p| p.as_str()).peekable();
    while let Some(row) = rows.next()? {
        let path = row.get_ref(0)?.as_str()?;
        while present.next_if(|p| *p < path).is_some() {}
        if present.peek() != Some(&path) {
            gone.push(path.to_owned());
        }
    }
    let mut delete = db.prepare("DELETE FROM files WHERE root = ?1 AND path = ?2")?;
    gone.iter().try_for_each(|path| delete.execute(params![root, path]).map(drop))
}

/// Forgets folders, the one scanned longest ago first, until the rest fits.
fn make_room(db: &Connection, limit: i64, current: i64) -> rusqlite::Result<()> {
    let pragma = |name: &str| -> rusqlite::Result<i64> { db.pragma_query_value(None, name, |r| r.get(0)) };
    while (pragma("page_count")? - pragma("freelist_count")?) * pragma("page_size")? > limit {
        let oldest: Option<i64> = db
            .query_row("SELECT id FROM roots WHERE id <> ?1 ORDER BY used LIMIT 1", [current], |r| r.get(0))
            .optional()?;
        let Some(oldest) = oldest else { break };
        forget(db, oldest)?;
    }
    Ok(())
}

fn recall(
    db: &Connection,
    root: &str,
    chunking: ChunkingParams,
    files: &[(&RelPath, FileStamp)],
    found: &mut dyn FnMut(usize, Remembered),
) -> rusqlite::Result<()> {
    let ([(first, _), ..], [.., (last, _)]) = (files, files) else { return Ok(()) };
    let Some(root) = root_id(db, root)? else { return Ok(()) };
    // One pass over both sorted lists, instead of a search for each file.
    let mut statement =
        db.prepare("SELECT path, data FROM files WHERE root = ?1 AND path BETWEEN ?2 AND ?3 ORDER BY path")?;
    let mut rows = statement.query(params![root, first.as_str(), last.as_str()])?;
    let mut files = files.iter().enumerate().peekable();
    while let Some(row) = rows.next()? {
        let (Ok(path), Ok(data)) = (row.get_ref(0)?.as_str(), row.get_ref(1)?.as_blob()) else { continue };
        while files.next_if(|(_, (file, _))| file.as_str() < path).is_some() {}
        if let Some((index, (_, stamp))) = files.next_if(|(_, (file, _))| file.as_str() == path)
            && let Some(content) = decode(path, &state(chunking, stamp), data)
        {
            found(index, content);
        }
    }
    Ok(())
}

impl ScanCache for SqliteScanCache {
    fn recall(
        &self,
        root: &Path,
        chunking: ChunkingParams,
        files: &[(&RelPath, FileStamp)],
        found: &mut dyn FnMut(usize, Remembered),
    ) {
        let result = recall(&self.reader.lock(), &root_key(root), chunking, files, found);
        if let Err(error) = self.settle(result) {
            tracing::warn!(%error, "the scan cache could not be used");
        }
    }

    fn store(&self, root: &Path, chunking: ChunkingParams, entries: &[CacheEntry]) -> Result<()> {
        let root = root_key(root);
        // Encoded before the database is locked.
        let rows: Vec<_> = entries.iter().map(|e| (e.path.as_str(), encode(chunking, e))).collect();
        self.write(|db| {
            let root = root_id_or_new(db, &root)?;
            let mut statement =
                db.prepare_cached("INSERT OR REPLACE INTO files (root, path, data) VALUES (?1, ?2, ?3)")?;
            rows.iter().try_for_each(|(path, data)| statement.execute(params![root, path, data]).map(drop))
        })
    }

    fn finish(&self, root: &Path, present: &[&RelPath], record: &ScanRecord) -> Result<()> {
        let root = root_key(root);
        let mut data =
            postcard::to_stdvec(record).map_err(|e| Error::internal(format!("could not encode the scan: {e}")))?;
        let sum = checksum(&root, &data);
        data.extend_from_slice(&sum);
        self.write(|db| {
            let root = root_id_or_new(db, &root)?;
            retain(db, root, present)?;
            db.execute("UPDATE roots SET record = ?2, used = ?3 WHERE id = ?1", params![root, data, unix_millis()])?;
            make_room(db, self.limit, root)
        })
    }

    fn record(&self, root: &Path) -> Option<ScanRecord> {
        let root = root_key(root);
        let read = |db: &Connection| -> rusqlite::Result<Option<Vec<u8>>> {
            Ok(db.query_row("SELECT record FROM roots WHERE root = ?1", [&root], |r| r.get(0)).optional()?.flatten())
        };
        let result = read(&self.reader.lock());
        let data = self.settle(result).ok()??;
        postcard::from_bytes(unseal(&root, &data)?).ok()
    }
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::random_bytes;

    use super::*;

    fn entry(path: &str, chunks: usize) -> CacheEntry {
        let hash = ContentHash::of(path.as_bytes());
        CacheEntry {
            path: RelPath::parse(path).unwrap(),
            stamp: FileStamp { size: chunks as u64, modified: 2, changed: 3, volume: 4, file_id: 5 },
            hash,
            chunks: vec![ChunkRef { hash, len: 1 }; chunks],
        }
    }

    /// Paths found when asking for exactly these entries.
    fn known(cache: &SqliteScanCache, root: &Path, entries: &[CacheEntry]) -> Vec<String> {
        let files: Vec<_> = entries.iter().map(|e| (&e.path, e.stamp)).collect();
        let mut found = Vec::new();
        cache.recall(root, ChunkingParams::DEFAULT, &files, &mut |index, content| {
            assert_eq!((content.hash, content.chunks()), (entries[index].hash, entries[index].chunks.clone()));
            found.push(entries[index].path.to_string());
        });
        found
    }

    fn save(cache: &SqliteScanCache, root: &Path, entries: &[CacheEntry]) -> Result<()> {
        cache.store(root, ChunkingParams::DEFAULT, entries)?;
        let present: Vec<&RelPath> = entries.iter().map(|e| &e.path).collect();
        cache.finish(root, &present, &ScanRecord::default())
    }

    #[test]
    fn every_part_of_the_state_must_match() {
        let dir = tempfile::tempdir().unwrap();
        let cache = SqliteScanCache::open(&dir.path().join("c.db")).unwrap();
        let stored = [entry("a", 0), entry("b/c", 3), entry("b/d", 1), entry("z", 20_000)];
        save(&cache, dir.path(), &stored).unwrap();
        assert_eq!(known(&cache, dir.path(), &stored), ["a", "b/c", "b/d", "z"]);
        assert_eq!(known(&cache, dir.path(), &[entry("aa", 1), entry("b/d", 1), entry("zz", 1)]), ["b/d"]);
        assert!(known(&cache, Path::new("elsewhere"), &stored).is_empty());
        let changes: [fn(&mut FileStamp); 5] =
            [|s| s.size += 1, |s| s.modified += 1, |s| s.changed += 1, |s| s.volume += 1, |s| s.file_id += 1];
        for change in changes {
            let mut other = stored[1].clone();
            change(&mut other.stamp);
            assert!(known(&cache, dir.path(), &[other]).is_empty());
        }
        let files = [(&stored[1].path, stored[1].stamp)];
        let other = ChunkingParams::with_average(8192);
        cache.recall(dir.path(), other, &files, &mut |_, _| panic!("split differently"));
    }

    #[test]
    fn the_folder_scanned_longest_ago_makes_room() {
        let dir = tempfile::tempdir().unwrap();
        let cache = SqliteScanCache::with_limit(&dir.path().join("c.db"), 2 << 20).unwrap();
        // About 0.7 MB each.
        let large = [entry("large", 20_000)];
        for root in ["one", "two", "one", "three"] {
            save(&cache, Path::new(root), &large).unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        let kept = ["one", "two", "three"].map(|root| known(&cache, Path::new(root), &large).len());
        assert_eq!(kept, [1, 0, 1]);
        // More than there is room for fails, and leaves the rest usable.
        assert!(save(&cache, Path::new("huge"), &[entry("huge", 200_000)]).is_err());
        assert_eq!(known(&cache, Path::new("three"), &large).len(), 1);
    }

    #[test]
    fn damage_found_later_is_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.db");
        let entries: Vec<_> = (100..999).map(|i| entry(&format!("f{i}"), 3)).collect();
        save(&SqliteScanCache::open(&path).unwrap(), dir.path(), &entries).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        // The first page, which holds the schema, stays readable.
        let end = bytes.len();
        bytes[PAGE_BYTES as usize..].copy_from_slice(&random_bytes(1, end - PAGE_BYTES as usize));
        std::fs::write(&path, bytes).unwrap();

        let cache = SqliteScanCache::open(&path).unwrap();
        assert!(known(&cache, dir.path(), &entries).is_empty());
        save(&cache, dir.path(), &entries).unwrap();
        assert_eq!(known(&cache, dir.path(), &entries).len(), entries.len());
    }

    #[test]
    fn a_cache_in_use_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.db");
        let entries = [entry("a", 1)];
        let cache = SqliteScanCache::open(&path).unwrap();
        save(&cache, dir.path(), &entries).unwrap();
        cache.writer.lock().busy_timeout(Duration::from_millis(50)).unwrap();
        let other = Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert_eq!(save(&cache, dir.path(), &entries).unwrap_err().kind(), ErrorKind::Database);
        assert_eq!(known(&cache, dir.path(), &entries), ["a"], "reading goes on");
        other.execute_batch("COMMIT").unwrap();
        save(&cache, dir.path(), &entries).unwrap();
        drop(cache);
        // Another program that keeps everybody out.
        other.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE").unwrap();
        assert_eq!(SqliteScanCache::open(&path).err().map(|e| e.kind()), Some(ErrorKind::Database));
        drop(other);
        assert_eq!(known(&SqliteScanCache::open(&path).unwrap(), dir.path(), &entries), ["a"]);
    }
}
