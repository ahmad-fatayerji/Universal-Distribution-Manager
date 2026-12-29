//! Freeing space: forgetting chunks nobody needs and rewriting packs that are
//! partly dead.
//!
//! Crash safety: a chunk is copied like a new one, to the end of the newest
//! pack. Its copy is durable before the database points at it, and the old pack
//! is deleted only after that. A crash at any moment leaves at most packs that
//! nothing refers to, which the next run removes.
//!
//! Other work goes on meanwhile. What is dead is decided while nobody else uses
//! the store, for a few thousand chunks at a time; copying needs no such pause,
//! because packs other than the newest never change.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use parking_lot::Mutex;
use rusqlite::params;
use udm_core::limits::MAX_BLOB_BYTES;
use udm_core::{BlobRef, BlobSink, ContentHash, Error, OpContext, Phase, Progress, Result};

use super::index::{self, Moved, Record, chunk_id};
use super::owners::Listed;
use super::{ChunkStore, Owner, codec, pack};
use crate::db::sql;
use crate::repo::{execute, rows};

/// A pack is rewritten when at least this fraction (1/n) of it is dead.
const DEAD_FRACTION: u64 = 4;
/// Chunks looked at in one step; others wait for at most one step.
const STEP: usize = 16 * 1024;
/// Chunks of packs being rewritten that are kept in memory at once, about
/// 60 MB. More packs than that are done in several rounds.
const MAX_LISTED: u64 = 1 << 20;
/// Neighbouring chunks are read together up to this much, across gaps of dead
/// bytes not worth skipping.
const WINDOW: u64 = 4 << 20;
const GAP: u64 = 64 << 10;
/// Verifying keeps this many threads busy at about the speed of a fast disk.
const MAX_THREADS: usize = 8;

/// What [`ChunkStore::collect_garbage`] freed, or would free.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GcReport {
    /// Disk space returned.
    pub freed_bytes: u64,
    pub removed_chunks: u64,
    pub rewritten_packs: u64,
    /// Packs deleted without anything left to copy.
    pub removed_packs: u64,
}

struct Indexed {
    hash: ContentHash,
    id: u64,
    pack: u32,
    stored: u32,
    bad: bool,
}

#[derive(Clone, Copy, Default)]
struct Live {
    chunks: u64,
    bytes: u64,
}

/// What is left of one pack.
struct Pack {
    number: u32,
    length: u64,
    live: Live,
}

impl Pack {
    /// Disk space that deleting it returns, after what is live was copied.
    /// `None` if that is not worth the work.
    fn frees(&self) -> Option<u64> {
        if self.live.chunks == 0 {
            return Some(self.length);
        }
        let dead = self.length.saturating_sub(pack::HEADER + self.live.bytes);
        (dead > 0 && dead >= self.length / DEAD_FRACTION).then_some(dead)
    }
}

/// The packs that a collection deletes.
struct Survey {
    /// The pack that new chunks are added to.
    newest: u32,
    /// Nothing in them is needed.
    empty: Vec<Pack>,
    /// What is needed has to be copied first.
    partly: Vec<Pack>,
    report: GcReport,
}

struct Chunk {
    hash: ContentHash,
    at: Record,
}

/// Splits chunks, which are in the order they lie on disk, into runs that are
/// read at once.
fn windows(chunks: &[Chunk]) -> Vec<Range<usize>> {
    let mut windows = Vec::new();
    let mut first = 0;
    for next in 1..=chunks.len() {
        let joins = chunks.get(next).is_some_and(|chunk| {
            let before = &chunks[next - 1].at;
            chunk.at.pack == before.pack
                && chunk.at.start <= before.end().saturating_add(GAP)
                && chunk.at.end().saturating_sub(chunks[first].at.start) <= WINDOW
        });
        if !joins {
            windows.push(first..next);
            first = next;
        }
    }
    windows
}

impl ChunkStore {
    /// Frees everything no owner needs. With `dry_run`, only says how much that
    /// would be. Chunks with an owner, and new ones of this run that have none
    /// yet, are never touched. Dead space in a pack that is mostly in use is
    /// left until there is more of it, and not counted.
    ///
    /// Other work can go on. Cancelling keeps what was done so far, which is
    /// consistent.
    pub fn collect_garbage(&self, dry_run: bool, ctx: &OpContext) -> Result<GcReport> {
        self.check_no_batch()?;
        let _alone = self.upkeep.lock();
        let Survey { newest, mut empty, mut partly, mut report } = self.survey(dry_run.then_some((&[], &[])), ctx)?;
        if dry_run {
            return Ok(report);
        }

        // The newest pack may have got more chunks since. It is closed, so that
        // it does not get even more, and treated like one that is in use.
        if let Some(at) = empty.iter().position(|p| p.number == newest) {
            partly.push(empty.swap_remove(at));
        }
        if partly.iter().any(|p| p.number == newest) {
            // Flushed twice, so that little is left to do during the pause.
            self.flush()?;
            let _pause = self.maintenance.write();
            self.flush_shared()?;
            self.appender.settle(&self.folder())?;
            self.appender.retire(newest);
        }

        let mut progress = Progress::new(Phase::CleaningUp);
        progress.total_bytes = Some(partly.iter().map(|p| p.live.bytes).sum());
        ctx.report(progress.clone());
        // Deleting first makes room for rewriting.
        for pack in &empty {
            ctx.check()?;
            self.delete_pack(pack, &mut report)?;
        }
        // What frees most for the least work comes first.
        partly.sort_by_key(|p| p.live.bytes);
        while !partly.is_empty() {
            let mut listed = 0;
            let fits = |p: &&Pack| {
                listed += p.live.chunks;
                listed <= MAX_LISTED
            };
            let round = partly.iter().take_while(fits).count().max(1);
            let round: Vec<Pack> = partly.drain(..round).collect();
            self.rewrite(&round, &mut report, &mut progress, ctx)?;
        }
        if let Err(error) = self.db.give_back_space() {
            tracing::warn!("could not make the database smaller: {error}");
        }
        Ok(report)
    }

    /// What [`Self::collect_garbage`] would free right after these owners are
    /// released, except for the chunks in `needed`. `None` while a collection or
    /// a move is running: those can take minutes, and somebody is waiting for
    /// this answer.
    pub fn collectable_bytes(&self, released: &[Owner], needed: &[BlobRef], ctx: &OpContext) -> Result<Option<u64>> {
        self.check_no_batch()?;
        let Some(_alone) = self.upkeep.try_lock() else { return Ok(None) };
        Ok(Some(self.survey(Some((released, needed)), ctx)?.report.freed_bytes))
    }

    /// Forgets chunks nobody needs and finds the packs that are worth deleting.
    /// A rehearsal forgets nothing, counts as if the given owners were gone but
    /// not the given chunks, and reports what a collection would do.
    fn survey(&self, rehearsal: Option<(&[Owner], &[BlobRef])>, ctx: &OpContext) -> Result<Survey> {
        let position = self.position();
        self.flush()?;
        let mut report = GcReport::default();
        let live = self.forget_dead(rehearsal, &mut report, ctx)?;
        let (mut empty, mut partly) = (Vec::new(), Vec::new());
        for (number, length) in pack::list(&self.folder())? {
            let length = if number == position.0 { position.1 } else { length };
            if number > position.0 || (number == position.0 && length <= pack::HEADER) {
                continue;
            }
            let pack = Pack { number, length, live: live.get(&number).copied().unwrap_or_default() };
            if pack.live.chunks == 0 {
                empty.push(pack);
            } else if pack.frees().is_some() {
                partly.push(pack);
            }
        }
        if rehearsal.is_some() {
            report.freed_bytes = empty.iter().chain(&partly).filter_map(Pack::frees).sum();
            report.removed_packs = empty.len() as u64;
            report.rewritten_packs = partly.len() as u64;
        }
        Ok(Survey { newest: position.0, empty, partly, report })
    }

    /// Removes chunks nobody needs from the index (unless this is a rehearsal)
    /// and adds up what is left of each pack.
    fn forget_dead(
        &self,
        rehearsal: Option<(&[Owner], &[BlobRef])>,
        report: &mut GcReport,
        ctx: &OpContext,
    ) -> Result<HashMap<u32, Live>> {
        // That somebody lets go of a chunk meanwhile is left to the next time.
        let mut referenced = Listed::default();
        self.db.read(|c| match rehearsal {
            Some((released, needed)) if !released.is_empty() => referenced.update_without(c, released, needed),
            _ => referenced.update(c, None),
        })?;
        let mut live: HashMap<u32, Live> = HashMap::new();
        let mut last = Vec::new();
        loop {
            ctx.check()?;
            let query = "SELECT hash, id, pack, stored, bad FROM blobs WHERE hash > ?1 ORDER BY hash LIMIT ?2";
            let step = self.db.read(|c| {
                rows(c, query, params![last, STEP as i64], |r| {
                    Ok(Indexed {
                        hash: ContentHash(r.get(0)?),
                        id: chunk_id(r, 1)?,
                        pack: r.get(2)?,
                        stored: r.get(3)?,
                        bad: r.get(4)?,
                    })
                })
            })?;
            let Some(end) = step.last() else { return Ok(live) };
            last = end.hash.0.to_vec();
            let (keep, unneeded): (Vec<Indexed>, _) = step.into_iter().partition(|c| referenced.ids.contains(c.id));
            let mut count = |chunk: &Indexed| {
                // The bytes of a damaged chunk are of no use to anybody.
                if !chunk.bad {
                    let of = live.entry(chunk.pack).or_default();
                    of.chunks += 1;
                    of.bytes += u64::from(chunk.stored);
                }
            };
            keep.iter().for_each(&mut count);
            if unneeded.is_empty() {
                continue;
            }
            let is_dead = |chunk: &Indexed, referenced: &Listed| {
                !referenced.ids.contains(chunk.id) && !self.state.lock().is_protected(&chunk.hash)
            };
            let (dead, saved): (Vec<Indexed>, Vec<Indexed>) = if rehearsal.is_some() {
                unneeded.into_iter().partition(|c| is_dead(c, &referenced))
            } else {
                // Nobody is between looking a chunk up and relying on it.
                let _pause = self.maintenance.write();
                self.db.write(|tx| {
                    referenced.update(tx, None)?;
                    let (dead, saved): (Vec<Indexed>, _) = unneeded.into_iter().partition(|c| is_dead(c, &referenced));
                    for chunk in &dead {
                        execute(tx, "DELETE FROM blobs WHERE hash = ?1", [chunk.hash.0])?;
                    }
                    Ok((dead, saved))
                })?
            };
            report.removed_chunks += dead.len() as u64;
            saved.iter().for_each(&mut count);
        }
    }

    /// Deletes a pack that nothing refers to any more. One that another program
    /// keeps open is left for the next collection.
    fn delete_pack(&self, pack: &Pack, report: &mut GcReport) -> Result<()> {
        self.reached("delete pack")?;
        // Waits for whoever is still reading from it.
        let _pause = self.maintenance.write();
        let location = self.location.read();
        location.readers.close(pack.number);
        let path = pack::path(&location.folder, pack.number);
        if let Err(error) = fs::remove_file(&path)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!("could not delete an old history file: {error}");
            return Ok(());
        }
        self.state.lock().lengths.forget(pack.number);
        report.freed_bytes += pack.frees().unwrap_or_default();
        if pack.live.chunks == 0 {
            report.removed_packs += 1
        } else {
            report.rewritten_packs += 1
        }
        Ok(())
    }

    /// Copies the live chunks of these packs to the newest pack and deletes them.
    fn rewrite(&self, packs: &[Pack], report: &mut GcReport, progress: &mut Progress, ctx: &OpContext) -> Result<()> {
        let mut chunks = self.chunks_of(packs)?;
        chunks.sort_unstable_by_key(|c| (c.at.pack, c.at.start));
        // Recorded, and the old packs deleted, after about one pack's worth.
        let mut waiting: Vec<&Pack> = packs.iter().collect();
        waiting.sort_unstable_by_key(|p| p.number);
        let mut rest = chunks.as_slice();
        while !waiting.is_empty() {
            let mut bytes = 0;
            let fits = |p: &&&Pack| {
                bytes += p.live.bytes;
                bytes <= self.appender.target
            };
            let group = waiting.iter().take_while(fits).count().max(1);
            let group: Vec<&Pack> = waiting.drain(..group).collect();
            let last = group[group.len() - 1].number;
            let (now, later) = rest.split_at(rest.partition_point(|c| c.at.pack <= last));
            rest = later;
            self.copy(now, progress, ctx)?;
            self.flush()?;
            for pack in group {
                self.delete_pack(pack, report)?;
            }
        }
        Ok(())
    }

    /// The usable chunks in these packs, in no particular order.
    fn chunks_of(&self, packs: &[Pack]) -> Result<Vec<Chunk>> {
        let packs: HashSet<u32> = packs.iter().map(|p| p.number).collect();
        self.db.read(|c| {
            let mut statement = c
                .prepare_cached("SELECT hash, pack, start, stored, len, codec FROM blobs WHERE bad = 0")
                .map_err(sql)?;
            let mut found = statement.query([]).map_err(sql)?;
            let mut chunks = Vec::new();
            while let Some(row) = found.next().map_err(sql)? {
                let at = index::record(row, 1).map_err(sql)?;
                if packs.contains(&at.pack) {
                    chunks.push(Chunk { hash: ContentHash(row.get(0).map_err(sql)?), at });
                }
            }
            Ok(chunks)
        })
    }

    /// Appends verified copies of the chunks. The next flush records them.
    fn copy(&self, chunks: &[Chunk], progress: &mut Progress, ctx: &OpContext) -> Result<()> {
        let windows = windows(chunks);
        let one_at_a_time = self.location.read().readers.prefers_one_at_a_time();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(MAX_THREADS);
        let threads = if one_at_a_time { 1 } else { threads.min(windows.len()) };
        let (next, done) = (AtomicUsize::new(0), AtomicU64::new(0));
        let failure = Mutex::new(None);
        let before = progress.clone();
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    let mut buffer = Vec::new();
                    while let Some(window) = windows.get(next.fetch_add(1, Ordering::Relaxed)) {
                        match self.copy_window(&chunks[window.clone()], &mut buffer, ctx) {
                            Ok(bytes) => {
                                let mut now = before.clone();
                                now.done_bytes += done.fetch_add(bytes, Ordering::Relaxed) + bytes;
                                ctx.report(now);
                            }
                            Err(error) => {
                                next.store(windows.len(), Ordering::Relaxed);
                                failure.lock().get_or_insert(error);
                            }
                        }
                    }
                });
            }
        });
        progress.done_bytes += done.into_inner();
        failure.into_inner().map_or(Ok(()), Err)
    }

    fn copy_window(&self, chunks: &[Chunk], buffer: &mut Vec<u8>, ctx: &OpContext) -> Result<u64> {
        ctx.check()?;
        let Some(first) = chunks.first() else { return Ok(0) };
        let end = chunks.iter().map(|c| c.at.end()).max().unwrap_or_default();
        // A window is small or a single chunk, and a chunk has a largest size.
        let length = end.saturating_sub(first.at.start);
        let mut complete = length <= MAX_BLOB_BYTES;
        if complete {
            let location = self.location.read();
            let path = pack::path(&location.folder, first.at.pack);
            buffer.resize(length as usize, 0);
            let read = File::open(&path).and_then(|file| pack::read_at(&file, buffer, first.at.start));
            match read {
                Ok(()) => {}
                Err(e) if matches!(e.kind(), io::ErrorKind::UnexpectedEof | io::ErrorKind::NotFound) => {
                    complete = false
                }
                Err(e) => return Err(Error::io("could not read", path)(e)),
            }
        }
        if !complete && chunks.len() > 1 {
            // Find out which ones are cut off.
            return chunks.chunks(1).map(|chunk| self.copy_window(chunk, buffer, ctx)).sum();
        }
        for chunk in chunks {
            ctx.check()?;
            let blob = BlobRef { hash: chunk.hash, len: chunk.at.len };
            let from = (chunk.at.start - first.at.start) as usize;
            let stored = &buffer[from.min(buffer.len())..];
            let stored = &stored[..stored.len().min(chunk.at.stored as usize)];
            if !complete || !codec::is_intact(&blob, chunk.at.codec, stored) {
                // It is worth nothing, so it does not keep the pack.
                tracing::warn!("stored history was found damaged while cleaning up");
                self.discard(&chunk.hash, &chunk.at);
                continue;
            }
            let unrecorded = self.append(stored, chunk.at.len, chunk.at.codec, |state, to| {
                state.moved.push(Moved { hash: chunk.hash, from: chunk.at, to });
                state.unrecorded()
            })?;
            self.flush_if_many(unrecorded)?;
        }
        Ok(chunks.iter().map(|c| u64::from(c.at.stored)).sum())
    }
}
