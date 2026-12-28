//! Swapping rebuilt files into place, and taking it back.
//!
//! Every step is one rename, folder creation or folder removal, and each can
//! tell from the filesystem whether it has already happened, so going forward
//! and going back are both safe to repeat after a crash at any point. No rename
//! ever replaces anything.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::fs::{self, Metadata, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use udm_core::{ContentHash, Error, ErrorKind, OpContext, Phase, RelPath, Result};
use udm_platform::{FileStamp, SafeRoot, file_stamp, set_read_only};

use crate::batch::{for_each_by_folder, look_at};
use crate::env::{Drive, Env};
use crate::fsutil::{self, Moved, copy_name, entry, exists, name_in_use, source_changed};
use crate::journal::{Original, Park, Record, State, Transaction, shard_of, shards};
use crate::pool;
use crate::progress::Tally;
use crate::source::{hash_of, open, read_failed};
use crate::stage::Proofs;

pub(crate) struct Install<'a> {
    root: &'a SafeRoot,
    transaction: &'a Transaction,
    record: &'a Record<'a>,
    env: &'a Env,
    drive: Drive,
    /// What this process knows about the files from staging them. Without it,
    /// content is recognised by reading it.
    proofs: Option<&'a Proofs>,
    /// Parent folders already seen to lie inside the root.
    checked: Mutex<HashSet<RelPath>>,
}

/// Size and modification time of a file. Moving it and changing its attributes
/// keep both.
type Look = (u64, u64);

fn look(metadata: &Metadata) -> Option<Look> {
    metadata.is_file().then(|| (metadata.len(), metadata.last_write_time()))
}

/// Which of the `files` numbered files of a work folder are there. Listing them
/// is far cheaper than asking about them one by one.
fn numbered(folder: &Path, files: usize) -> Result<Vec<Option<Look>>> {
    let mut found = vec![None; files];
    for shard in 0..shards(files) {
        let folder = folder.join(shard.to_string());
        let items = match fs::read_dir(&folder) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            items => items.map_err(Error::io("could not list", &folder))?,
        };
        for item in items {
            let item = item.map_err(Error::io("could not list", &folder))?;
            let index = item.file_name().to_str().and_then(|name| name.parse::<usize>().ok());
            if let Some(index) = index.filter(|index| shard_of(*index) == shard)
                && let Some(slot) = found.get_mut(index)
            {
                *slot = look(&item.metadata().map_err(Error::io("could not inspect", &folder))?);
            }
        }
    }
    Ok(found)
}

impl<'a> Install<'a> {
    pub fn new(
        root: &'a SafeRoot,
        transaction: &'a Transaction,
        record: &'a Record<'a>,
        env: &'a Env,
        drive: Drive,
        proofs: Option<&'a Proofs>,
    ) -> Self {
        Self { root, transaction, record, env, drive, proofs, checked: Mutex::default() }
    }

    /// Refuses to start if an original changed after it was read, or if another
    /// program would keep it from being moved.
    pub fn check_unchanged(&self) -> Result<()> {
        /// The right a rename needs. Asking for it finds programs that allow
        /// others to read a file but not to move it.
        const DELETE: u32 = 0x0001_0000;
        const FILE_READ_ATTRIBUTES: u32 = 0x0080;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let current = |original: &Original| -> Result<FileStamp> {
            let native = self.root.native(&original.path);
            let file = OpenOptions::new()
                .access_mode(DELETE | FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&native)
                .map_err(|e| match e.kind() {
                    io::ErrorKind::NotFound => source_changed(&original.path),
                    _ => name_in_use(Error::io("could not open", &native)(e), &original.path),
                })?;
            file_stamp(&file).map_err(Error::io("could not inspect", &native))
        };
        let Some(proofs) = self.proofs else { return Ok(()) };
        pool::for_each(self.drive.threads, self.record.originals.len(), |index, _: &mut ()| {
            let original = &self.record.originals[index];
            // The stamp includes the identity of the file, so this is the one
            // that was opened safely before.
            match proofs.original(index) {
                Some(stamp) if current(original)? != *stamp => Err(source_changed(&original.path)),
                _ => Ok(()),
            }
        })
    }

    fn parked_at(&self, index: usize) -> PathBuf {
        match &self.record.originals[index].park {
            Park::Stash => self.transaction.stashed(index),
            Park::Copy(copy) => self.root.native(copy),
            Park::Staged(job) => self.transaction.staged(*job as usize),
        }
    }

    fn check_parent(&self, path: &RelPath) -> Result<()> {
        let Some(parent) = path.parent() else { return Ok(()) };
        let checked = || self.checked.lock().unwrap_or_else(|e| e.into_inner());
        if checked().contains(&parent) {
            return Ok(());
        }
        self.root.check_parent(path)?;
        checked().insert(parent);
        Ok(())
    }

    /// Moves a file or folder without replacing anything. `path` is the end of
    /// the move that lies in the user's folder.
    ///
    /// Where the file system keeps changes in order, the rename is not flushed
    /// by itself: writing the next state, which is flushed, makes every rename
    /// before it durable. One flush then does for all files.
    fn rename(&self, from: &Path, to: &Path, path: &RelPath) -> Result<Moved> {
        match self.check_parent(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Moved::NothingThere),
            result => result?,
        }
        self.env.step()?;
        fsutil::rename(from, to, !self.drive.ordered).map_err(|e| name_in_use(e, path))
    }

    /// [`Self::rename`] where the caller has seen that there is something to
    /// move and room for it.
    fn rename_now(&self, from: &Path, to: &Path, path: &RelPath) -> Result<()> {
        match self.rename(from, to, path)? {
            Moved::Done => Ok(()),
            Moved::NothingThere => Err(source_changed(path)),
            Moved::Occupied => Err(appeared(path)),
        }
    }

    /// Whether the file or folder at `path` still has to go to `away`.
    fn still_to_move(&self, path: &RelPath, away: &Path) -> Result<bool> {
        let here = entry(&self.root.native(path))?;
        match (here, entry(away)?) {
            (_, None) => Ok(true),
            (None, Some(_)) => Ok(false),
            // A folder where a file used to be is one this update created.
            (Some(here), Some(gone)) if here.is_dir() && !gone.is_dir() => Ok(false),
            (Some(_), Some(_)) => Err(appeared(path)),
        }
    }

    /// Moves the file or folder at `path` to `away`, unless that is done.
    /// `optional` if it does not matter when it is gone altogether.
    fn move_out(&self, path: &RelPath, away: &Path, optional: bool) -> Result<()> {
        if self.proofs.is_none() && !self.still_to_move(path, away)? {
            return Ok(());
        }
        match self.rename(&self.root.native(path), away, path)? {
            Moved::Done => Ok(()),
            Moved::NothingThere if optional => Ok(()),
            Moved::NothingThere => Err(source_changed(path)),
            Moved::Occupied => Err(appeared(path)),
        }
    }

    fn has_content(
        &self,
        path: &RelPath,
        expected: (ContentHash, u64),
        block: &mut Vec<u8>,
        each: impl FnMut(u64) -> Result<()>,
    ) -> Result<bool> {
        let (file, stamp) = open(self.root, path)?;
        self.is_content(&file, stamp, path, expected, block, each)
    }

    fn is_content(
        &self,
        file: &fs::File,
        stamp: FileStamp,
        path: &RelPath,
        (hash, size): (ContentHash, u64),
        block: &mut Vec<u8>,
        each: impl FnMut(u64) -> Result<()>,
    ) -> Result<bool> {
        Ok(stamp.size == size && hash_of(file, size, self.drive, block, read_failed(self.root, path), each)? == hash)
    }

    /// Goes from `state` to the verified target state. Returns what
    /// [`Self::verify`] does.
    pub fn forward(&self, state: State, ctx: &OpContext) -> Result<Vec<(RelPath, FileStamp)>> {
        let files = self.record.originals.len() + self.record.jobs.len();
        let tally = Tally::new(ctx, Phase::Installing, None, files);
        if state != State::Placing {
            self.transaction.set_state(State::MovingOut, self.env, self.drive)?;
            self.move_originals(ctx, &tally)?;
            self.check_stash(ctx)?;
            self.settle_folders(ctx)?;
            self.transaction.set_state(State::Placing, self.env, self.drive)?;
        }
        self.place(ctx, &tally)?;
        let verified = self.verify(ctx)?;
        self.transaction.set_state(State::Committed, self.env, self.drive)?;
        Ok(verified)
    }

    fn original_paths(&self) -> Vec<&RelPath> {
        self.record.originals.iter().map(|o| &o.path).collect()
    }

    fn job_paths(&self) -> Vec<&RelPath> {
        self.record.jobs.iter().map(|j| j.plan.path()).collect()
    }

    fn move_originals(&self, ctx: &OpContext, tally: &Tally) -> Result<()> {
        for_each_by_folder(self.drive.threads, &self.original_paths(), |index| {
            ctx.check()?;
            let original = &self.record.originals[index];
            self.move_out(&original.path, &self.parked_at(index), original.expected.is_none())?;
            tally.file_done(&original.path);
            Ok(())
        })
    }

    /// Proves that what was moved aside is what the update was made for. A
    /// program could have saved a file between its last check and its move, and
    /// the stash is going to be deleted.
    fn check_stash(&self, ctx: &OpContext) -> Result<()> {
        let stashed = numbered(&self.transaction.stash(), self.record.originals.len())?;
        let staged = numbered(&self.transaction.staging(), self.record.jobs.len())?;
        pool::for_each(self.drive.threads, self.record.originals.len(), |index, block: &mut Vec<u8>| {
            ctx.check()?;
            let original = &self.record.originals[index];
            let Some((hash, size)) = original.expected else { return Ok(()) };
            let found = match original.park {
                Park::Stash => stashed[index],
                Park::Staged(job) => staged[job as usize],
                // The user keeps this one, whatever is in it.
                Park::Copy(_) => return Ok(()),
            };
            let proven = self.proofs.and_then(|proofs| proofs.original(index)).map(|stamp| (size, stamp.modified));
            if proven.is_some() && found == proven {
                return Ok(());
            }
            // A listing can lag behind the file, so its content decides.
            let parked = self.parked_at(index);
            let failed = |e| name_in_use(Error::io("could not read", &parked)(e), &original.path);
            let file = fs::File::open(&parked).map_err(failed)?;
            let len = file.metadata().map_err(failed)?.len();
            if len == size && hash_of(&file, size, self.drive, block, failed, |_| ctx.check())? == hash {
                Ok(())
            } else {
                Err(source_changed(&original.path))
            }
        })
    }

    fn settle_folders(&self, ctx: &OpContext) -> Result<()> {
        for dir in &self.record.remove_dirs {
            ctx.check()?;
            match self.check_parent(dir) {
                // Gone already when resuming, together with its parents.
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                result => result?,
            }
            self.env.step()?;
            let native = self.root.native(dir);
            match fs::remove_dir(&native) {
                Ok(()) => {}
                // Something the update does not own is in it: it stays.
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotADirectory
                    ) => {}
                Err(e) => return Err(name_in_use(Error::io("could not remove", &native)(e), dir)),
            }
        }
        // A folder that went may come back as something else.
        self.checked.lock().unwrap_or_else(|e| e.into_inner()).clear();
        for (dir, copy) in &self.record.displaced_dirs {
            ctx.check()?;
            self.move_out(dir, &self.root.native(copy), true)?;
        }
        for dir in &self.record.create_dirs {
            ctx.check()?;
            self.make_dir(dir)?;
        }
        Ok(())
    }

    /// Creates a folder, or gives an existing one exactly this spelling: files
    /// that no version knows can keep a folder alive whose name changes case.
    fn make_dir(&self, dir: &RelPath) -> Result<()> {
        self.env.step()?;
        let native = self.root.native(dir);
        match self.check_parent(dir) {
            Ok(()) if fs::create_dir(&native).is_ok() => return Ok(()),
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            // It exists, or the folder it belongs in does not. This tells.
            _ => self.root.create_dir(dir)?,
        }
        let actual = fs::canonicalize(&native).map_err(Error::io("could not inspect", &native))?;
        if actual.file_name().is_some_and(|name| name != dir.file_name()) {
            self.rename_now(&native, &native, dir)?;
        }
        Ok(())
    }

    fn place(&self, ctx: &OpContext, tally: &Tally) -> Result<()> {
        let waiting = numbered(&self.transaction.staging(), self.record.jobs.len())?;
        for_each_by_folder(self.drive.threads, &self.job_paths(), |index| {
            ctx.check()?;
            // Placed before a crash. Verification will tell.
            if waiting[index].is_none() {
                return Ok(());
            }
            let job = &self.record.jobs[index];
            let staged = self.transaction.staged(index);
            let path = job.plan.path();
            if let Some(original) = job.moved {
                let known = self.proofs.is_some().then(|| self.record.originals[original as usize].read_only);
                let wanted = job.attributes.is_read_only();
                if known != Some(wanted) {
                    self.env.step()?;
                    set_read_only(&staged, wanted)?;
                }
            }
            self.move_in(&staged, path)?;
            tally.file_done(path);
            Ok(())
        })
    }

    /// Moves a file of the work folder to `path`.
    fn move_in(&self, from: &Path, path: &RelPath) -> Result<()> {
        let native = self.root.native(path);
        match self.rename(from, &native, path)? {
            Moved::Done => Ok(()),
            Moved::Occupied => Err(appeared(path)),
            // Someone removed the folder it belongs in.
            Moved::NothingThere => {
                self.root.prepare_parent(path)?;
                self.rename_now(from, &native, path)
            }
        }
    }

    /// Every written file has its content and every removed one is gone. Returns
    /// the written files with the state in which they were read, see
    /// [`crate::ApplyReport::verified`].
    fn verify(&self, ctx: &OpContext) -> Result<Vec<(RelPath, FileStamp)>> {
        let jobs = &self.record.jobs;
        let moved = self.still_moved()?;
        let mut order: Vec<usize> = (0..jobs.len()).collect();
        if self.drive.threads > 1 {
            order.sort_by_key(|&index| Reverse(jobs[index].size));
        }
        let total = jobs.iter().map(|j| j.size).sum();
        let tally = Tally::new(ctx, Phase::Verifying, Some(total), jobs.len());
        tally.begin();
        let read = Mutex::new(Vec::new());
        pool::for_each(self.drive.threads, jobs.len(), |at, block: &mut Vec<u8>| {
            ctx.check()?;
            let index = order[at];
            let job = &jobs[index];
            let path = job.plan.path();
            if moved.contains(&index) {
                tally.add(job.size, path)?;
            } else {
                let (file, stamp) = open(self.root, path)?;
                stamp.let_clock_pass();
                let each = |bytes| tally.add(bytes, path);
                if !self.is_content(&file, stamp, path, (job.hash, job.size), block, each)? {
                    return Err(Error::new(ErrorKind::Corrupted, format!("{path} is not correct after installing")));
                }
                read.lock().unwrap_or_else(|e| e.into_inner()).push((path.clone(), stamp));
            }
            tally.file_done(path);
            Ok(())
        })?;

        let present: HashSet<String> =
            jobs.iter().map(|j| j.plan.path()).chain(&self.record.create_dirs).map(RelPath::collision_key).collect();
        let mut gone = self.original_paths();
        gone.retain(|path| !present.contains(&path.collision_key()));
        let back = look_at(self.root, self.drive.threads, &gone)?;
        match gone.iter().zip(back).find(|(_, found)| found.is_some()) {
            Some((path, _)) => Err(appeared(path)),
            // Known of NTFS only, whose times the waiting above is made for.
            None if self.drive.ordered => Ok(read.into_inner().unwrap_or_else(|e| e.into_inner())),
            None => Ok(Vec::new()),
        }
    }

    /// Jobs whose file was only moved, was read before that and is the same
    /// file still, which spares reading it again.
    fn still_moved(&self) -> Result<HashSet<usize>> {
        let Some(proofs) = self.proofs else { return Ok(HashSet::new()) };
        let jobs = self.record.jobs.iter().enumerate();
        let known = jobs.filter_map(|(index, job)| {
            let stamp = proofs.original(job.moved? as usize)?;
            Some((index, (job.size, stamp.modified)))
        });
        let known: Vec<(usize, Look)> = known.collect();
        let paths: Vec<_> = known.iter().map(|(index, _)| self.record.jobs[*index].plan.path()).collect();
        let found = look_at(self.root, self.drive.threads, &paths)?;
        let same = known
            .into_iter()
            .zip(found)
            .filter(|((_, expected), found)| found.as_ref().and_then(look).as_ref() == Some(expected));
        Ok(same.map(|((index, _), _)| index).collect())
    }

    /// Moves something the user made out of the way, to a `(your copy)` name.
    fn set_aside(&self, path: &RelPath) -> Result<()> {
        for number in 1.. {
            let name = copy_name(path, false, number)?;
            match self.rename(&self.root.native(path), &self.root.native(&name), path)? {
                Moved::Done | Moved::NothingThere => return Ok(()),
                Moved::Occupied => {}
            }
        }
        Err(Error::new(ErrorKind::Conflict, format!("no free name for a copy of {path}")))
    }

    /// Returns the folder to how it was. Never deletes anything it did not
    /// write itself: a file the user changed or created meanwhile is kept
    /// under a `(your copy)` name.
    pub fn backward(&self, state: State) -> Result<()> {
        if state == State::Staging {
            return Ok(());
        }
        if state == State::Placing {
            self.unplace()?;
            self.transaction.set_state(State::MovingOut, self.env, self.drive)?;
        }
        for dir in self.record.create_dirs.iter().rev() {
            self.env.step()?;
            // Fails for a folder that is not empty, which then stays.
            _ = fs::remove_dir(self.root.native(dir));
        }
        for (dir, copy) in self.record.displaced_dirs.iter().rev() {
            let away = self.root.native(copy);
            if exists(&away)? && !exists(&self.root.native(dir))? {
                self.rename_now(&away, &self.root.native(dir), dir)?;
            }
        }
        for dir in self.record.remove_dirs.iter().rev() {
            self.make_dir(dir)?;
        }
        for_each_by_folder(self.drive.threads, &self.original_paths(), |index| self.bring_back(index))
    }

    fn bring_back(&self, index: usize) -> Result<()> {
        let original = &self.record.originals[index];
        let path = &original.path;
        let away = self.parked_at(index);
        if !exists(&away)? {
            return Ok(());
        }
        // Before the rename, so that a repeat after a crash cannot skip it.
        if matches!(original.park, Park::Staged(_)) {
            self.env.step()?;
            set_read_only(&away, original.read_only)?;
        }
        if exists(&self.root.native(path))? {
            // Never moved if it is a copy of ours that still has no place.
            if matches!(original.park, Park::Copy(_)) && self.is_original(original)? {
                return Ok(());
            }
            self.set_aside(path)?;
        }
        self.move_in(&away, path)
    }

    fn is_original(&self, original: &Original) -> Result<bool> {
        match original.expected {
            Some(expected) => self.has_content(&original.path, expected, &mut Vec::new(), |_| Ok(())),
            None => Ok(false),
        }
    }

    fn unplace(&self) -> Result<()> {
        let waiting = numbered(&self.transaction.staging(), self.record.jobs.len())?;
        for_each_by_folder(self.drive.threads, &self.job_paths(), |index| {
            if waiting[index].is_some() {
                return Ok(());
            }
            let job = &self.record.jobs[index];
            let path = job.plan.path();
            let native = self.root.native(path);
            let Some(found) = entry(&native)?.as_ref().and_then(look) else { return Ok(()) };
            // A moved file is the user's original: it goes back whatever it
            // contains. A rebuilt one that was edited since is the user's too.
            let ours = job.moved.is_some()
                || self.proofs.and_then(|p| p.staged(index)).is_some_and(|modified| found == (job.size, modified))
                || self.has_content(path, (job.hash, job.size), &mut Vec::new(), |_| Ok(()))?;
            if ours { self.rename_now(&native, &self.transaction.staged(index), path) } else { self.set_aside(path) }
        })
    }
}

fn appeared(path: &RelPath) -> Error {
    Error::new(ErrorKind::Conflict, format!("{path} was created while it was being updated"))
}
