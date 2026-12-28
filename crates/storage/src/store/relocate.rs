//! Moving the store: copy, verify, switch, delete. The database records the
//! switch in one transaction, so every crash leaves one complete store, and it
//! remembers the other folder until the packs in it are gone.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use udm_core::{BlobSink, ContentHash, Error, ErrorKind, Hasher, OpContext, Phase, Progress, Result};

use super::read::Readers;
use super::{ChunkStore, LOCK_FILE, Location, lock_folder, meta, pack, set_meta, text};
use crate::repo::{execute, rows};

const COPY_BUFFER: usize = 1 << 20;

fn hash_file(path: &Path, buffer: &mut [u8], ctx: &OpContext) -> Result<ContentHash> {
    let mut file = File::open(path).map_err(Error::io("could not open", path))?;
    let mut hasher = Hasher::new();
    loop {
        ctx.check()?;
        match file.read(buffer).map_err(Error::io("could not read", path))? {
            0 => return Ok(hasher.finish()),
            read => hasher.update(&buffer[..read]),
        };
    }
}

fn copy_verified(from: &Path, to: &Path, buffer: &mut [u8], progress: &mut Progress, ctx: &OpContext) -> Result<()> {
    let mut source = File::open(from).map_err(Error::io("could not open", from))?;
    let mut target = File::create_new(to).map_err(Error::io("could not create", to))?;
    let mut hasher = Hasher::new();
    loop {
        ctx.check()?;
        let read = source.read(buffer).map_err(Error::io("could not read", from))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        target.write_all(&buffer[..read]).map_err(Error::io("could not save", to))?;
        progress.done_bytes += read as u64;
        ctx.report(progress.clone());
    }
    udm_platform::sync(&target, to)?;
    drop(target);
    if hash_file(to, buffer, ctx)? == hasher.finish() {
        Ok(())
    } else {
        Err(Error::new(ErrorKind::Corrupted, "the copy of the history does not match the original"))
    }
}

fn real(path: &Path) -> Result<PathBuf> {
    fs::canonicalize(path).map_err(Error::io("could not resolve", path))
}

/// Deletes the packs of a folder that is not in use. True once none is left.
fn remove_packs(folder: &Path) -> bool {
    let Ok(packs) = pack::list(folder) else { return false };
    let mut all = true;
    for (number, _) in packs {
        if let Err(error) = fs::remove_file(pack::path(folder, number)) {
            tracing::warn!("could not delete an old history file: {error}");
            all = false;
        }
    }
    all
}

impl ChunkStore {
    /// Moves the store to `folder`, which must not contain a store already.
    /// Until the switch nothing changes: failing or cancelling removes the
    /// copies and keeps using the old folder. The store stays usable meanwhile,
    /// except while the newest pack is copied.
    pub fn move_to(&self, folder: &Path, ctx: &OpContext) -> Result<()> {
        self.check_no_batch()?;
        let _alone = self.upkeep.lock();
        // An earlier attempt may have been interrupted, even in the same folder.
        self.remove_leftovers()?;
        fs::create_dir_all(folder).map_err(Error::io("could not create folder", folder))?;
        let old = self.folder();
        if real(&old)? == real(folder)? {
            return Ok(());
        }
        let new = std::path::absolute(folder).map_err(Error::io("could not resolve", folder))?;
        if !pack::list(&new)?.is_empty() {
            return Err(Error::new(ErrorKind::Conflict, "the chosen folder already contains stored history"));
        }
        let (new_text, old_text) = (text(&new)?, text(&old)?);
        // Recorded first, so that the copies are found again after a crash.
        self.db.write(|tx| execute(tx, "INSERT OR IGNORE INTO store_leftovers VALUES (?1)", [new_text]))?;
        let moved = self.copy_and_switch(&old, &new, ctx, || {
            self.db.write(|tx| {
                set_meta(tx, "store_folder", new_text)?;
                execute(tx, "DELETE FROM store_leftovers WHERE folder = ?1", [new_text])?;
                execute(tx, "INSERT OR IGNORE INTO store_leftovers VALUES (?1)", [old_text]).map(drop)
            })
        });
        let cleaned = self.remove_leftovers();
        moved.and(cleaned)
    }

    fn copy_and_switch(
        &self,
        old: &Path,
        new: &Path,
        ctx: &OpContext,
        switch: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let store_id = self.db.read(|c| meta(c, "store_id"))?.unwrap_or_default();
        let lock = lock_folder(new, &store_id, false)?;
        // Packs that nothing refers to stay behind and are deleted with the rest.
        let open_at_start = self.position().0;
        self.flush()?;
        let used: HashSet<u32> =
            self.db.read(|c| rows(c, "SELECT DISTINCT pack FROM blobs", [], |r| r.get(0)))?.into_iter().collect();
        let left = |copied: &HashSet<u32>| -> Result<Vec<(u32, u64)>> {
            let packs = pack::list(old)?.into_iter();
            Ok(packs.filter(|(n, _)| !copied.contains(n) && (used.contains(n) || *n >= open_at_start)).collect())
        };
        let mut copied = HashSet::new();
        let needed = left(&copied)?.iter().map(|p| p.1).sum();
        let available = udm_platform::free_space(new)?;
        if needed > available {
            return Err(Error::InsufficientSpace { needed, available });
        }
        let mut progress = Progress::new(Phase::Verifying);
        progress.total_bytes = Some(needed);
        let mut buffer = vec![0u8; COPY_BUFFER];
        let mut copy = |number: u32| -> Result<()> {
            copy_verified(&pack::path(old, number), &pack::path(new, number), &mut buffer, &mut progress, ctx)?;
            self.reached("pack copied")
        };
        // Everything but the newest pack never changes again.
        loop {
            let open = self.appender.position().0;
            // The end of the pack before may still be on its way to the file.
            self.appender.settle(old)?;
            let complete: Vec<u32> = left(&copied)?.iter().map(|p| p.0).filter(|n| *n < open).collect();
            if complete.is_empty() {
                break;
            }
            for number in complete {
                copy(number)?;
                copied.insert(number);
            }
        }
        self.flush()?;
        let _pause = self.maintenance.write();
        self.flush_shared()?;
        self.appender.settle(old)?;
        self.appender.retire(self.appender.position().0);
        for (number, _) in left(&copied)? {
            copy(number)?;
        }
        self.reached("all copied")?;
        let readers = Readers::new(new);
        switch()?;
        self.state.lock().dirty.clear();
        *self.location.write() = Location { folder: new.to_owned(), readers, _lock: lock };
        self.reached("switched")
    }

    /// Deletes what a finished or failed move left in the other folder. Also
    /// runs on opening, for a move that was interrupted. What cannot be reached
    /// or deleted now is tried again the next time.
    pub(super) fn remove_leftovers(&self) -> Result<()> {
        let folders: Vec<String> = self.db.read(|c| rows(c, "SELECT folder FROM store_leftovers", [], |r| r.get(0)))?;
        if folders.is_empty() {
            return Ok(());
        }
        let store_id = self.db.read(|c| meta(c, "store_id"))?.unwrap_or_default();
        let current = real(&self.folder())?;
        for folder in folders {
            let path = Path::new(&folder);
            // Never delete from the folder in use, however it is spelled, nor
            // from one that another installation has taken over since.
            let done = match fs::canonicalize(path) {
                Ok(found) if found == current => true,
                Ok(_) => match fs::read_to_string(path.join(LOCK_FILE)) {
                    Ok(mark) if mark == store_id => remove_packs(path) && fs::remove_file(path.join(LOCK_FILE)).is_ok(),
                    Ok(_) => true,
                    Err(e) => e.kind() == std::io::ErrorKind::NotFound,
                },
                // Deleted by somebody, rather than on a drive that is not there?
                Err(_) => path.parent().is_some_and(Path::is_dir),
            };
            if done {
                self.db.write(|tx| execute(tx, "DELETE FROM store_leftovers WHERE folder = ?1", [&folder]))?;
            }
        }
        Ok(())
    }
}
