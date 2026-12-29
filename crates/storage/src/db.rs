//! The SQLite database: opening, migrating and sharing connections.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::{Mutex, ReentrantMutex};
use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior};
use udm_core::{Error, ErrorKind, Result};

/// Schema steps, oldest first. The database's `user_version` is the number of
/// steps applied. Released steps are never edited; add a new one instead.
const MIGRATIONS: &[&str] =
    &[include_str!("schema_v1.sql"), include_str!("schema_v2.sql"), include_str!("schema_v3.sql")];
/// Set by the first step; tells our files from other programs' databases.
const APPLICATION_ID: i64 = 0x5544_4D31;

const BUSY_TIMEOUT: Duration = Duration::from_secs(10);
/// Page cache of the writer. Holds the inner pages of a very large chunk index
/// and all of a common one.
const WRITER_CACHE_KIB: i64 = 64_000;
/// Read connections mostly look up single rows and the system caches the file,
/// so they get little each: there can be [`IDLE_READERS`] of them.
const READER_CACHE_KIB: i64 = 1_000;
/// Idle read connections kept for reuse; more than a machine's worker threads,
/// because opening one costs far more than a lookup.
const IDLE_READERS: usize = 32;
/// The write-ahead log is cut back to this after a large change.
const LOG_LIMIT_BYTES: i64 = 64 << 20;

/// The application database. Clones share the same connections.
///
/// Guarantees: every change is made in a transaction that is durable when the
/// method returns (`synchronous=FULL`); readers never block the writer (WAL);
/// an existing file is backed up before its schema is changed; a damaged or
/// newer file is reported and left exactly as it is.
#[derive(Clone)]
pub struct Database(Arc<Connections>);

struct Connections {
    path: PathBuf,
    /// Reentrant, so that changes inside [`Database::batch`] join its
    /// transaction. In a transaction means inside a batch of this thread.
    writer: ReentrantMutex<Connection>,
    readers: Mutex<Vec<Connection>>,
}

impl Database {
    /// Opens or creates the database at `path`.
    ///
    /// Fails with [`ErrorKind::Unsupported`] for a file from a newer version of
    /// the app and [`ErrorKind::Database`] for a damaged or foreign one.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, MIGRATIONS)
    }

    fn open_with(path: &Path, migrations: &[&str]) -> Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(Error::io("could not create folder", parent))?;
        }
        let writer = Connection::open(path).map_err(sql)?;
        writer.busy_timeout(BUSY_TIMEOUT).map_err(sql)?;
        // Checked before anything that could write to the file.
        let found = identify(&writer)?;
        if found < 0 || found as u64 > migrations.len() as u64 {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "the app's data was written by a newer version of this app; update the app to open it",
            ));
        }
        check_integrity(&writer)?;
        configure_writer(&writer, found == 0)?;
        let found = found as usize;
        if found > 0 && found < migrations.len() {
            back_up(&writer, path, found)?;
        }
        for (step, script) in migrations.iter().enumerate().skip(found) {
            let tx = Transaction::new_unchecked(&writer, TransactionBehavior::Immediate).map_err(sql)?;
            // The command line and the app may start at the same moment.
            if number(&tx, "PRAGMA user_version")? > step as i64 {
                continue;
            }
            tx.execute_batch(script).map_err(sql)?;
            tx.pragma_update(None, "user_version", (step + 1) as i64).map_err(sql)?;
            tx.commit().map_err(sql)?;
        }
        let connections =
            Connections { path: path.to_owned(), writer: ReentrantMutex::new(writer), readers: Mutex::new(Vec::new()) };
        Ok(Self(Arc::new(connections)))
    }

    pub fn path(&self) -> &Path {
        &self.0.path
    }

    /// Bytes the database and its write-ahead log take on disk.
    pub fn size_on_disk(&self) -> u64 {
        let mut wal = self.0.path.clone().into_os_string();
        wal.push("-wal");
        [self.0.path.as_path(), Path::new(&wal)].iter().filter_map(|p| fs::metadata(p).ok()).map(|m| m.len()).sum()
    }

    /// Makes everything `work` changes through this database one change: all of
    /// it is kept or, if `work` fails, none, and it is saved to disk once. Use
    /// it for facts that belong together and for long lists.
    ///
    /// `work` sees its own changes. Changes by other threads wait for it, so it
    /// must not wait for them, and it cannot use the [`crate::ChunkStore`].
    pub fn batch<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        self.write(|_| work())
    }

    /// Returns free pages to the system after much was deleted. A little free
    /// space is kept, because it is about to be used again.
    pub(crate) fn give_back_space(&self) -> Result<()> {
        let writer = self.0.writer.lock();
        let (free, all) = (number(&writer, "PRAGMA freelist_count")?, number(&writer, "PRAGMA page_count")?);
        if free > all / 4 {
            // Gives one page back per step.
            let mut pragma = writer.prepare("PRAGMA incremental_vacuum").map_err(sql)?;
            let mut steps = pragma.query([]).map_err(sql)?;
            while steps.next().map_err(sql)?.is_some() {}
        }
        Ok(())
    }

    /// For tests that change a lot and do not look at what a crash leaves.
    #[cfg(test)]
    pub(crate) fn save_lazily(&self) {
        self.0.writer.lock().pragma_update(None, "synchronous", "OFF").unwrap();
    }

    pub(crate) fn in_batch(&self) -> bool {
        self.0.writer.is_owned_by_current_thread()
    }

    /// Runs `work` on a read connection, inside one snapshot.
    pub(crate) fn read<T>(&self, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.lookup(|connection| {
            if !connection.is_autocommit() {
                return work(connection); // inside a batch
            }
            let tx = connection.unchecked_transaction().map_err(sql)?;
            work(&tx)
        })
    }

    /// A single statement outside an explicit transaction: the cheapest way to
    /// look one row up, for the chunk store's hot path.
    pub(crate) fn lookup<T>(&self, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        if self.in_batch() {
            return work(&self.0.writer.lock());
        }
        let idle = self.0.readers.lock().pop();
        let connection = match idle {
            Some(connection) => connection,
            None => open_reader(&self.0.path)?,
        };
        let result = work(&connection);
        let mut idle = self.0.readers.lock();
        if idle.len() < IDLE_READERS {
            idle.push(connection);
        }
        result
    }

    /// Runs `work` in one write transaction. Nothing is kept if it fails.
    pub(crate) fn write<T>(&self, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let writer = self.0.writer.lock();
        if !writer.is_autocommit() {
            return nested(&writer, work);
        }
        let tx = Transaction::new_unchecked(&writer, TransactionBehavior::Immediate).map_err(sql)?;
        let value = work(&tx)?;
        tx.commit().map_err(sql)?;
        Ok(value)
    }
}

/// One change inside a batch. If it fails it leaves nothing behind, whether or
/// not the batch goes on.
fn nested<T>(writer: &Connection, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    writer.execute_batch("SAVEPOINT step").map_err(sql)?;
    let result = work(writer);
    let end = if result.is_ok() { "RELEASE step" } else { "ROLLBACK TO step; RELEASE step" };
    writer.execute_batch(end).map_err(sql)?;
    result
}

fn number(connection: &Connection, query: &str) -> Result<i64> {
    connection.query_row(query, [], |r| r.get(0)).map_err(sql)
}

/// The schema version, 0 for a new file. An error if the file is not ours.
fn identify(connection: &Connection) -> Result<i64> {
    // One snapshot: another process may be creating the database right now.
    let tx = connection.unchecked_transaction().map_err(sql)?;
    let version = number(&tx, "PRAGMA user_version")?;
    let ours = match version {
        0 => number(&tx, "SELECT count(*) FROM sqlite_master")? == 0,
        _ => number(&tx, "PRAGMA application_id")? == APPLICATION_ID,
    };
    if ours { Ok(version) } else { Err(Error::new(ErrorKind::Database, "this file is a database of another program")) }
}

fn configure_writer(connection: &Connection, new: bool) -> Result<()> {
    if new {
        // Must come before the first table.
        connection.pragma_update(None, "auto_vacuum", "INCREMENTAL").map_err(sql)?;
    }
    let mode: String = connection.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0)).map_err(sql)?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(Error::new(ErrorKind::Database, "the app's data folder does not support safe writing"));
    }
    connection.pragma_update(None, "synchronous", "FULL").map_err(sql)?;
    connection.pragma_update(None, "foreign_keys", true).map_err(sql)?;
    connection.pragma_update(None, "cache_size", -WRITER_CACHE_KIB).map_err(sql)?;
    connection
        .query_row(&format!("PRAGMA journal_size_limit={LOG_LIMIT_BYTES}"), [], |r| r.get::<_, i64>(0))
        .map_err(sql)?;
    connection.set_prepared_statement_cache_capacity(64);
    Ok(())
}

fn open_reader(path: &Path) -> Result<Connection> {
    let connection = Connection::open(path).map_err(sql)?;
    connection.busy_timeout(BUSY_TIMEOUT).map_err(sql)?;
    connection.pragma_update(None, "query_only", true).map_err(sql)?;
    connection.pragma_update(None, "cache_size", -READER_CACHE_KIB).map_err(sql)?;
    connection.set_prepared_statement_cache_capacity(32);
    Ok(connection)
}

fn check_integrity(connection: &Connection) -> Result<()> {
    let verdict: String = connection.query_row("PRAGMA quick_check(1)", [], |r| r.get(0)).map_err(sql)?;
    if verdict == "ok" {
        Ok(())
    } else {
        Err(Error::new(ErrorKind::Database, format!("the app's data is damaged and was left untouched: {verdict}")))
    }
}

fn back_up(connection: &Connection, path: &Path, version: usize) -> Result<()> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".v{version}-{nanos}.bak"));
    let target = PathBuf::from(name);
    let text = target.to_str().ok_or_else(|| Error::new(ErrorKind::UnsafePath, "the data folder name is not valid"))?;
    let copied = connection.execute("VACUUM INTO ?1", [text]).map_err(sql).and_then(|_| {
        let file = File::options().write(true).open(&target).map_err(Error::io("could not open backup", &target))?;
        udm_platform::sync(&file, &target)
    });
    if copied.is_err() {
        // Half a backup would only pass for a whole one.
        let _ = fs::remove_file(&target);
    }
    copied
}

/// Classifies a database error.
pub(crate) fn sql(error: rusqlite::Error) -> Error {
    let kind = match error.sqlite_error_code() {
        Some(ErrorCode::DiskFull) => ErrorKind::InsufficientSpace,
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => ErrorKind::Busy,
        Some(ErrorCode::TooBig) => ErrorKind::LimitExceeded,
        _ if error
            .sqlite_error()
            .is_some_and(|e| e.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY) =>
        {
            // What the change belongs to was removed by somebody else.
            return Error::new(ErrorKind::NotFound, "the item this belongs to no longer exists");
        }
        _ => ErrorKind::Database,
    };
    Error::new(kind, format!("the app's data could not be accessed: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(result: Result<Database>) -> ErrorKind {
        result.map(|_| ()).unwrap_err().kind()
    }

    #[test]
    fn migrates_an_older_database_and_backs_it_up_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("udm.db");
        Database::open(&path).unwrap().set_setting_raw_for_test(1, "keep me");
        let newer: Vec<&str> = MIGRATIONS.iter().copied().chain(["ALTER TABLE devices ADD COLUMN note TEXT"]).collect();
        let db = Database::open_with(&path, &newer).unwrap();
        db.read(|c| {
            let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(sql)?;
            assert_eq!(version, newer.len() as i64);
            c.prepare("SELECT note FROM devices").map_err(sql)?;
            let json: String = c.query_row("SELECT json FROM settings", [], |r| r.get(0)).map_err(sql)?;
            assert_eq!(json, "keep me");
            Ok(())
        })
        .unwrap();
        let backup = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.to_string_lossy().ends_with(".bak"))
            .expect("a backup of the old schema");
        let old = Connection::open(backup).unwrap();
        let version: i64 = old.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, MIGRATIONS.len() as i64);
        assert!(old.prepare("SELECT note FROM devices").is_err());
    }

    #[test]
    fn a_failing_migration_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("udm.db");
        drop(Database::open(&path).unwrap());
        let broken: Vec<&str> =
            MIGRATIONS.iter().copied().chain(["CREATE TABLE half(a); INSERT INTO nowhere VALUES(1)"]).collect();
        assert_eq!(kind(Database::open_with(&path, &broken)), ErrorKind::Database);
        let db = Database::open(&path).unwrap();
        assert!(db.read(|c| Ok(c.prepare("SELECT * FROM half").is_err())).unwrap());
    }

    #[test]
    fn newer_foreign_and_damaged_files_are_refused_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let newer = dir.path().join("newer.db");
        drop(Database::open(&newer).unwrap());
        Connection::open(&newer).unwrap().pragma_update(None, "user_version", 99).unwrap();
        let foreign = dir.path().join("foreign.db");
        Connection::open(&foreign).unwrap().execute_batch("CREATE TABLE theirs(a)").unwrap();
        let numbered = dir.path().join("numbered.db");
        Connection::open(&numbered).unwrap().execute_batch("CREATE TABLE theirs(a); PRAGMA user_version = 1").unwrap();
        let garbage = dir.path().join("garbage.db");
        fs::write(&garbage, udm_core::testkit::random_bytes(1, 8192)).unwrap();
        let damaged = dir.path().join("damaged.db");
        drop(Database::open(&damaged).unwrap());
        let mut bytes = fs::read(&damaged).unwrap();
        bytes[4096..12288].fill(0xAB);
        fs::write(&damaged, &bytes).unwrap();

        for (path, expected) in [
            (newer, ErrorKind::Unsupported),
            (foreign, ErrorKind::Database),
            (numbered, ErrorKind::Database),
            (garbage, ErrorKind::Database),
            (damaged, ErrorKind::Database),
        ] {
            let before = fs::read(&path).unwrap();
            assert_eq!(kind(Database::open(&path)), expected, "{path:?}");
            assert_eq!(fs::read(&path).unwrap(), before, "{path:?} was modified");
        }
    }

    #[test]
    fn several_programs_can_create_it_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("udm.db");
        let slow: Vec<String> =
            MIGRATIONS.iter().map(|s| s.to_string()).chain((0..20).map(|n| format!("CREATE TABLE t{n}(a)"))).collect();
        let steps: Vec<&str> = slow.iter().map(String::as_str).collect();
        std::thread::scope(|scope| {
            let all: Vec<_> = (0..6).map(|_| scope.spawn(|| Database::open_with(&path, &steps).map(drop))).collect();
            for one in all {
                one.join().unwrap().unwrap();
            }
        });
    }

    #[test]
    fn space_of_deleted_rows_goes_back_to_the_system() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("udm.db")).unwrap();
        let run = |query: &str| db.write(|tx| tx.execute(query, []).map(drop).map_err(sql)).unwrap();
        let pages = |of: &str| number(&db.0.writer.lock(), &format!("PRAGMA {of}")).unwrap();
        run("INSERT INTO meta VALUES ('large', hex(randomblob(4000000)))");
        let large = pages("page_count");
        run("DELETE FROM meta WHERE key = 'large'");
        assert!(pages("freelist_count") > large / 2);
        db.give_back_space().unwrap();
        assert_eq!(pages("freelist_count"), 0);
        assert!(pages("page_count") < large / 2);
    }

    #[test]
    fn a_batch_is_kept_whole_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("udm.db")).unwrap();
        let set = |key: &str| db.write(|tx| tx.execute("INSERT INTO meta VALUES (?1, '')", [key]).map_err(sql));
        let count = || db.read(|c| number(c, "SELECT count(*) FROM meta")).unwrap();

        let stopped = db.batch(|| {
            set("a")?;
            assert_eq!(count(), 1, "a batch sees its own changes");
            std::thread::scope(|s| assert_eq!(s.spawn(count).join().unwrap(), 0, "and nobody else does"));
            Err::<(), _>(Error::Cancelled)
        });
        assert!(stopped.unwrap_err().is_cancelled());
        assert_eq!(count(), 0);

        db.batch(|| {
            set("a")?;
            let half = db.write(|tx| {
                tx.execute("INSERT INTO meta VALUES ('half', '')", []).map_err(sql)?;
                tx.execute("INSERT INTO meta VALUES ('a', '')", []).map_err(sql)
            });
            assert_eq!(half.unwrap_err().kind(), ErrorKind::Database);
            set("b")
        })
        .unwrap();
        assert_eq!(count(), 2, "a failed step leaves nothing, the rest of the batch stays");
    }
}
