//! The on-disk record of a transaction.
//!
//! `<root>/.udm/tx/<id>/record` is written once, before anything else happens.
//! It holds relative paths only and is read as untrusted input. After that,
//! each phase that begins leaves a file of its own, so that how far the update
//! got is told by which of them exist, not by content that could be damaged.
//! No progress is logged per file: every rename moves a file into or out of a
//! name that is used by exactly one step, so the filesystem itself says what has
//! been done.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use udm_core::codec::{decode_framed, encode_framed};
use udm_core::limits::{MAX_BLOB_BYTES, MAX_CHUNKS, MAX_FILE_BYTES, MAX_FILES, MAX_MANIFEST_BYTES};
use udm_core::path::WORK_DIR;
use udm_core::{
    BuildId, ChunkRef, ContentHash, Error, ErrorKind, FileAttributes, FilePlan, RelPath, Result, Segment, TransactionId,
};
use udm_platform::is_link;

use crate::env::{Drive, Env};
use crate::fsutil::{entry, exists, remove_tree};
use crate::pool;

const RECORD_MAGIC: [u8; 8] = *b"UDMTXREC";
const FORMAT: u16 = 1;
/// Rebuilt files and originals set aside are spread over this many folders.
/// Threads that create or rename files in the same one wait for each other.
const SHARDS: usize = 64;
/// The first files share a folder: for a small update, creating the others
/// would cost more than they save.
const TOGETHER: usize = 32;

/// How many folders `files` files take.
pub(crate) fn shards(files: usize) -> usize {
    if files <= TOGETHER { 1 } else { SHARDS }
}

/// The folder that holds file `index`.
pub(crate) fn shard_of(index: usize) -> usize {
    if index < TOGETHER { 0 } else { index % SHARDS }
}

/// How far a transaction got. In `Staging` nothing outside the work folder has
/// changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Staging,
    /// Originals are leaving their places.
    MovingOut,
    /// All originals have left; rebuilt files are moving in.
    Placing,
    /// The new state is verified. Only clean-up is left.
    Committed,
}

/// The file that marks the beginning of each phase, last phase first.
const MARKS: [(State, &str); 3] =
    [(State::Committed, "committed"), (State::Placing, "placing"), (State::MovingOut, "moving")];

/// Where an original goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Park {
    /// The stash, which is deleted after the commit.
    Stash,
    /// A visible copy that stays.
    Copy(RelPath),
    /// Among the rebuilt files: this one is only changing its path.
    Staged(u32),
}

/// A file that leaves its place.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Original<'a> {
    pub path: RelPath,
    /// Hash and size it must have; `None` for an untracked file in the way.
    pub expected: Option<(ContentHash, u64)>,
    pub park: Park,
    pub read_only: bool,
    /// Filled only when data must be kept for going back.
    pub chunks: Cow<'a, [ChunkRef]>,
    /// Ascending indices into `chunks` of the data to keep.
    pub keep: Vec<u32>,
}

/// A file of the target version that has to appear.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Job<'a> {
    pub plan: Cow<'a, FilePlan>,
    pub size: u64,
    pub hash: ContentHash,
    pub attributes: FileAttributes,
    /// The original that is renamed into this file instead of rebuilding it.
    pub moved: Option<u32>,
}

/// Everything needed to finish or undo the transaction without the manifests
/// and the plan it was made from, which it borrows while they are there.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Record<'a> {
    pub id: TransactionId,
    pub target: BuildId,
    pub keeps_history: bool,
    pub originals: Vec<Original<'a>>,
    pub jobs: Vec<Job<'a>>,
    /// Untracked folders in the way of a file, and where they go.
    pub displaced_dirs: Vec<(RelPath, RelPath)>,
    /// Folders to remove if they are empty by then, children before parents.
    pub remove_dirs: Vec<RelPath>,
    /// Folders to create, or to spell this way, parents before children.
    pub create_dirs: Vec<RelPath>,
    /// Expected content of files that are read but stay where they are.
    pub sources: BTreeMap<RelPath, ContentHash>,
}

/// Checks the arithmetic of a plan read from disk, so that later steps can rely
/// on it. What a file must contain is checked by its hash.
fn check_plan(job: &Job) -> Option<()> {
    if job.size > MAX_FILE_BYTES {
        return None;
    }
    match job.plan.as_ref() {
        FilePlan::Assemble { segments, .. } => {
            let mut total = 0u64;
            for segment in segments {
                match segment {
                    Segment::Local { offset, len, .. } => _ = offset.checked_add(*len)?,
                    Segment::Blob(blob) if u64::from(blob.len) > MAX_BLOB_BYTES => return None,
                    Segment::Blob(_) => {}
                }
                total = total.checked_add(segment.len())?;
            }
            (total == job.size).then_some(())
        }
        FilePlan::Delta { delta, .. } => (u64::from(delta.len) <= MAX_BLOB_BYTES).then_some(()),
        FilePlan::CopyOf { .. } => Some(()),
    }
}

impl Record<'_> {
    fn validate(&self) -> Result<()> {
        let count = self.originals.len() + self.jobs.len();
        let dirs = self.displaced_dirs.len() + self.remove_dirs.len() + self.create_dirs.len();
        if count > 2 * MAX_FILES
            || dirs > 3 * MAX_FILES
            || self.originals.iter().map(|o| o.chunks.len()).sum::<usize>() > MAX_CHUNKS
        {
            return Err(Error::new(ErrorKind::LimitExceeded, "the update journal is too large"));
        }
        let bad = || Error::malformed("the update journal is inconsistent");
        if self.displaced_dirs.iter().any(|(dir, copy)| dir.parent() != copy.parent()) {
            return Err(bad());
        }
        for (index, original) in self.originals.iter().enumerate() {
            let total: u64 = original.chunks.iter().map(|c| u64::from(c.len)).sum();
            let chunks_fit = original.chunks.is_empty() || original.expected.is_some_and(|(_, size)| size == total);
            let keep_fits = original.keep.is_sorted_by(|a, b| a < b)
                && original.keep.last().is_none_or(|&last| (last as usize) < original.chunks.len());
            let park_fits = match &original.park {
                // Renames check one parent folder, so a copy must share it.
                Park::Copy(copy) => copy.parent() == original.path.parent(),
                &Park::Staged(job) => self.jobs.get(job as usize).is_some_and(|job| job.moved == Some(index as u32)),
                Park::Stash => true,
            };
            if !chunks_fit || !keep_fits || !park_fits {
                return Err(bad());
            }
        }
        if self.jobs.iter().try_fold(0u64, |sum, job| sum.checked_add(job.size)).is_none() {
            return Err(bad());
        }
        for (index, job) in self.jobs.iter().enumerate() {
            check_plan(job).ok_or_else(bad)?;
            let fits = job.moved.is_none_or(|original| {
                self.originals.get(original as usize).is_some_and(|o| o.park == Park::Staged(index as u32))
            });
            if !fits {
                return Err(bad());
            }
        }
        Ok(())
    }
}

/// The work folder of one managed root, locked against other operations for as
/// long as this value lives. The operating system releases the lock when a
/// process dies, so a stale lock cannot block.
pub(crate) struct WorkDir {
    path: PathBuf,
    _lock: File,
}

/// Makes sure that `path` is a folder and not a link to one.
fn real_folder(path: &Path) -> Result<()> {
    if let Err(e) = fs::create_dir(path)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(Error::io("could not create folder", path)(e));
    }
    let metadata = fs::symlink_metadata(path).map_err(Error::io("could not inspect", path))?;
    if is_link(&metadata) || !metadata.is_dir() {
        return Err(Error::new(ErrorKind::UnsafePath, format!("{} is not an ordinary folder", path.display())));
    }
    Ok(())
}

impl WorkDir {
    /// Whether `root` has ever had a transaction that might need attention.
    pub fn has_transactions(root: &Path) -> Result<bool> {
        exists(&root.join(WORK_DIR).join("tx"))
    }

    pub fn lock(root: &Path) -> Result<Self> {
        let path = root.join(WORK_DIR);
        let lock = path.join("lock");
        let mut attempt = 0;
        let file = loop {
            attempt += 1;
            let opened = real_folder(&path).and_then(|()| {
                let mut options = OpenOptions::new();
                options.write(true).create(true).truncate(false).share_mode(0);
                options.open(&lock).map_err(Error::io("could not lock", &lock))
            });
            match opened {
                Ok(file) => break file,
                // Whoever tidies up is removing it at this moment. Windows calls
                // what is just going either missing or refused.
                Err(e) if attempt < 10 && matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied) => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) if e.kind() == ErrorKind::FileInUse => {
                    return Err(Error::new(ErrorKind::Busy, "another operation is already working on this folder"));
                }
                Err(e) => return Err(e),
            }
        };
        // Under the lock, so that nobody takes it away again.
        real_folder(&path.join("tx"))?;
        Ok(Self { path, _lock: file })
    }

    /// The unfinished transaction, after clearing away finished and
    /// never-started ones.
    pub fn pending(&self) -> Result<Option<Transaction>> {
        self.empty_trash(1);
        let folder = self.path.join("tx");
        for item in fs::read_dir(&folder).map_err(Error::io("could not list", &folder))? {
            let item = item.map_err(Error::io("could not list", &folder))?;
            let kind = item.file_type().map_err(Error::io("could not inspect", item.path()))?;
            let Some(id) = item.file_name().to_str().and_then(|name| name.parse::<TransactionId>().ok()) else {
                continue;
            };
            if !kind.is_dir() {
                continue;
            }
            let transaction = self.transaction(id);
            transaction.refuse_links()?;
            if !exists(&transaction.dir.join("record"))? || transaction.state()? == State::Committed {
                self.discard(&transaction, &Env::real(), 1)?;
                continue;
            }
            return Ok(Some(transaction));
        }
        Ok(None)
    }

    pub fn transaction(&self, id: TransactionId) -> Transaction {
        Transaction { id, dir: self.path.join("tx").join(id.to_string()) }
    }

    pub fn create(&self, record: &Record<'_>, env: &Env) -> Result<Transaction> {
        let transaction = self.transaction(record.id);
        env.step()?;
        fs::create_dir(&transaction.dir).map_err(Error::io("could not create folder", &transaction.dir))?;
        transaction.make_folders(record)?;
        transaction.write_record(record, env)?;
        Ok(transaction)
    }

    /// Removes a transaction folder. It disappears in one rename, so a crash
    /// while deleting cannot leave a half transaction behind.
    pub fn discard(&self, transaction: &Transaction, env: &Env, threads: usize) -> Result<()> {
        if !exists(&transaction.dir)? {
            return Ok(());
        }
        let trash = self.path.join("trash");
        real_folder(&trash)?;
        let doomed = trash.join(TransactionId::new().to_string());
        env.step()?;
        fs::rename(&transaction.dir, &doomed).map_err(Error::io("could not remove", &transaction.dir))?;
        env.step()?;
        self.empty_trash(threads);
        Ok(())
    }

    /// Best effort: whatever stays is retried by the next operation.
    fn empty_trash(&self, threads: usize) {
        let trash = self.path.join("trash");
        if entry(&trash).ok().flatten().is_none_or(|m| is_link(&m) || !m.is_dir()) {
            return;
        }
        // Nearly everything lies in folders three levels down.
        let shards = folders_in(&trash).flat_map(|t| folders_in(&t)).flat_map(|f| folders_in(&f));
        let shards: Vec<PathBuf> = shards.collect();
        let emptied = pool::for_each(threads, shards.len(), |index, _: &mut ()| remove_tree(&shards[index]));
        if let Err(error) = emptied.and_then(|()| remove_tree(&trash)) {
            tracing::warn!("could not clean up: {error}");
        }
    }
}

/// The folders directly in `path`, without links to any. Empty if it cannot be
/// read.
fn folders_in(path: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let items = fs::read_dir(path).into_iter().flatten().flatten();
    items.filter(|item| item.file_type().is_ok_and(|kind| kind.is_dir())).map(|item| item.path())
}

/// One transaction folder.
pub(crate) struct Transaction {
    pub id: TransactionId,
    dir: PathBuf,
}

impl Transaction {
    /// Everything set aside for the commit, at [`Self::stashed`].
    pub fn stash(&self) -> PathBuf {
        self.dir.join("old")
    }

    /// Everything about to be placed, at [`Self::staged`].
    pub fn staging(&self) -> PathBuf {
        self.dir.join("new")
    }

    /// Where job `index` is rebuilt.
    pub fn staged(&self, index: usize) -> PathBuf {
        numbered_file(self.staging(), index)
    }

    /// Where original `index` waits for the commit.
    pub fn stashed(&self, index: usize) -> PathBuf {
        numbered_file(self.stash(), index)
    }

    /// Creates the folders that `record` needs, as far as they are missing.
    pub fn make_folders(&self, record: &Record) -> Result<()> {
        for (folder, files) in [(self.staging(), record.jobs.len()), (self.stash(), record.originals.len())] {
            real_folder(&folder)?;
            for shard in 0..shards(files) {
                real_folder(&folder.join(shard.to_string()))?;
            }
        }
        Ok(())
    }

    /// A link planted in the work folder would send files elsewhere.
    fn refuse_links(&self) -> Result<()> {
        let refuse = || Err(Error::new(ErrorKind::UnsafePath, "the update work folder contains a link"));
        for folder in [self.staging(), self.stash()] {
            match entry(&folder)? {
                None => continue,
                Some(metadata) if is_link(&metadata) => return refuse(),
                Some(_) => {}
            }
            let failed = Error::io("could not list", &folder);
            let items =
                fs::read_dir(&folder).and_then(|items| items.map(|i| i?.metadata()).collect::<Result<Vec<_>, _>>());
            if items.map_err(failed)?.iter().any(is_link) {
                return refuse();
            }
        }
        Ok(())
    }

    /// Durable when it returns. Appears whole or not at all.
    fn write_record(&self, record: &Record, env: &Env) -> Result<()> {
        let (path, temporary) = (self.dir.join("record"), self.dir.join("record.tmp"));
        let bytes = encode_framed(RECORD_MAGIC, FORMAT, record)?;
        env.step()?;
        let mut file = File::create(&temporary).map_err(Error::io("could not create", &temporary))?;
        file.write_all(&bytes).map_err(Error::io("could not write", &temporary))?;
        env.step()?;
        udm_platform::sync(&file, &temporary)?;
        drop(file);
        env.step()?;
        udm_platform::replace_file(&temporary, &path)
    }

    pub fn record(&self) -> Result<Record<'static>> {
        const WHAT: &str = "the update journal";
        let path = self.dir.join("record");
        let mut bytes = Vec::new();
        File::open(&path)
            .and_then(|file| file.take(MAX_MANIFEST_BYTES + 1).read_to_end(&mut bytes))
            .map_err(Error::io("could not read", &path))?;
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(Error::new(ErrorKind::LimitExceeded, format!("{WHAT} is too large")));
        }
        let record: Record = decode_framed(RECORD_MAGIC, FORMAT, &bytes, WHAT)?;
        record.validate()?;
        if record.id != self.id {
            return Err(Error::malformed("the update journal belongs to another update"));
        }
        Ok(record)
    }

    pub fn state(&self) -> Result<State> {
        for (state, mark) in MARKS {
            if exists(&self.dir.join(mark))? {
                return Ok(state);
            }
        }
        Ok(State::Staging)
    }

    /// Goes to `state` from an earlier one, or back to it from a later one.
    ///
    /// Everything written to the drive before is durable when this returns,
    /// including the renames. `Placing` is the exception where the file system
    /// keeps changes in order: the renames that follow cannot survive a power
    /// failure without it, and until the commit nothing is deleted.
    pub fn set_state(&self, state: State, env: &Env, drive: Drive) -> Result<()> {
        for (_, later) in MARKS.iter().take_while(|(other, _)| *other != state) {
            let mark = self.dir.join(later);
            if exists(&mark)? {
                env.step()?;
                fs::remove_file(&mark).map_err(Error::io("could not remove", &mark))?;
            }
        }
        let Some((_, mark)) = MARKS.iter().find(|(other, _)| *other == state) else { return Ok(()) };
        let mark = self.dir.join(mark);
        env.step()?;
        let mut file = File::create(&mark).map_err(Error::io("could not create", &mark))?;
        // Flushing an empty file does not make NTFS write its log, on which
        // everything promised above depends.
        file.write_all(b"1").map_err(Error::io("could not write", &mark))?;
        if state == State::Placing && drive.ordered {
            return Ok(());
        }
        env.step()?;
        udm_platform::sync(&file, &mark)
    }
}

fn numbered_file(folder: PathBuf, index: usize) -> PathBuf {
    let mut path = folder;
    path.push(shard_of(index).to_string());
    path.push(index.to_string());
    path
}
