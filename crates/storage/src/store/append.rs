//! Writing chunks to the end of the newest pack.
//!
//! Chunks are gathered in memory and written a block at a time, in order. That
//! keeps the lock that hands out places short, so that many threads can store
//! chunks at once without queueing for the disk, and it never leaves a gap
//! behind the end of the file, which NTFS would fill with zeros first.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use parking_lot::{Mutex, MutexGuard};
use udm_core::{Error, ErrorKind, Result};

use super::index::Record;
use super::pack;

const BLOCK: usize = 1 << 20;

/// Lock order: `tail`, then `writer`.
pub(super) struct Appender {
    tail: Mutex<Tail>,
    writer: Mutex<Writer>,
    /// A pack is closed once the next chunk would take it beyond this.
    pub target: u64,
}

struct Tail {
    open: Option<Open>,
    next_pack: u32,
    /// What follows the first `written` bytes of the open pack.
    block: Vec<u8>,
}

struct Open {
    pack: u32,
    file: Arc<File>,
    written: u64,
}

/// The block being written. If writing fails it stays, and is tried again
/// before anything else.
#[derive(Default)]
struct Writer {
    block: Vec<u8>,
    to: Option<(u32, Arc<File>)>,
    at: u64,
}

impl Writer {
    fn finish(&mut self, folder: &Path) -> Result<()> {
        if let Some((pack, file)) = &self.to {
            let path = pack::path(folder, *pack);
            pack::write_at(file, &self.block, self.at).map_err(Error::io("could not save", path))?;
        }
        self.to = None;
        self.block.clear();
        self.block.shrink_to(2 * BLOCK);
        Ok(())
    }
}

/// Where a chunk goes.
pub(super) struct Placed {
    pub record: Record,
    pub file: Arc<File>,
    /// The pack that is now full. Nothing will be appended to it any more, but
    /// its last block may still be on the way; see [`Appender::settle`].
    pub closed: Option<(u32, Arc<File>)>,
}

impl Appender {
    /// Continues the pack `open` (number and length) or starts with a new one.
    pub fn new(folder: &Path, open: Option<(u32, u64)>, next_pack: u32, target: u64) -> Result<Self> {
        let open = match open {
            Some((pack, written)) => Some(Open { pack, file: Arc::new(pack::open_for_append(folder, pack)?), written }),
            None => None,
        };
        Ok(Self {
            tail: Mutex::new(Tail { open, next_pack, block: Vec::new() }),
            writer: Mutex::new(Writer::default()),
            target,
        })
    }

    pub fn append(&self, folder: &Path, data: &[u8], len: u32, codec: u8) -> Result<Placed> {
        let stored = u32::try_from(data.len()).map_err(|_| Error::internal("a data block is too large to store"))?;
        let mut closed = None;
        let mut tail = self.tail.lock();
        loop {
            let full = tail.open.as_ref().is_some_and(|open| {
                let end = open.written + tail.block.len() as u64;
                end > pack::HEADER && end + u64::from(stored) > self.target
            });
            // Before adding to the block rather than after, so that memory
            // stays bounded while writing fails.
            if tail.block.len() >= BLOCK || (full && !tail.block.is_empty()) {
                self.write_out(folder, tail)?;
                tail = self.tail.lock();
            } else if full {
                closed = tail.open.take().map(|open| (open.pack, open.file));
            } else {
                break;
            }
        }
        let Tail { open, next_pack, block } = &mut *tail;
        let open = match open {
            Some(open) => open,
            None => {
                let pack = *next_pack;
                let after = pack.checked_add(1);
                let after = after.ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "the history store is full"))?;
                // Used up even if this fails and leaves a file behind.
                *next_pack = after;
                let file = Arc::new(pack::create(folder, pack)?);
                open.insert(Open { pack, file, written: pack::HEADER })
            }
        };
        let record = Record { pack: open.pack, start: open.written + block.len() as u64, stored, len, codec };
        block.extend_from_slice(data);
        Ok(Placed { record, file: open.file.clone(), closed })
    }

    /// Hands the current block to the writer and writes it, letting others fill
    /// the next one meanwhile.
    fn write_out(&self, folder: &Path, mut tail: MutexGuard<Tail>) -> Result<()> {
        // Taken before `tail` is released, which keeps the blocks in order.
        let mut writer = self.writer.lock();
        writer.finish(folder)?;
        let Tail { open, block, .. } = &mut *tail;
        if let Some(open) = open.as_mut().filter(|_| !block.is_empty()) {
            writer.to = Some((open.pack, open.file.clone()));
            writer.at = open.written;
            open.written += block.len() as u64;
            std::mem::swap(block, &mut writer.block);
        }
        drop(tail);
        writer.finish(folder)
    }

    /// Returns once everything appended so far is in the pack files, though not
    /// necessarily on the disk.
    pub fn settle(&self, folder: &Path) -> Result<()> {
        self.write_out(folder, self.tail.lock())
    }

    /// The pack that the next chunk goes to and where in it. After the next
    /// [`Appender::settle`], all packs before it are complete.
    pub fn position(&self) -> (u32, u64) {
        let tail = self.tail.lock();
        match &tail.open {
            Some(open) => (open.pack, open.written + tail.block.len() as u64),
            None => (tail.next_pack, 0),
        }
    }

    /// Appends nothing more to `pack`, which must have been settled. The next
    /// chunk starts a new pack in whatever folder it is given.
    pub fn retire(&self, pack: u32) {
        let mut tail = self.tail.lock();
        debug_assert!(tail.block.is_empty());
        if tail.open.as_ref().is_some_and(|open| open.pack == pack) {
            tail.open = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_failed_write_is_tried_again_and_loses_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let appender = Appender::new(folder, None, 1, pack::TARGET).unwrap();
        let chunk = |n: u8| vec![n; BLOCK / 2];
        let first = appender.append(folder, &chunk(1), 0, 0).unwrap().record;

        // A handle without write permission stands in for a full disk.
        let path = pack::path(folder, 1);
        let good = std::mem::replace(
            &mut appender.tail.lock().open.as_mut().unwrap().file,
            Arc::new(File::open(&path).unwrap()),
        );
        let mut accepted = vec![(first, 1)];
        for n in 2..20 {
            if let Ok(placed) = appender.append(folder, &chunk(n), 0, 0) {
                accepted.push((placed.record, n));
            }
        }
        assert!((3..=6).contains(&accepted.len()), "chunks do not pile up: {}", accepted.len());
        assert!(appender.settle(folder).is_err() && appender.settle(folder).is_err());

        appender.tail.lock().open.as_mut().unwrap().file = good.clone();
        appender.writer.lock().to.as_mut().unwrap().1 = good;
        accepted.push((appender.append(folder, &chunk(50), 0, 0).unwrap().record, 50));
        appender.settle(folder).unwrap();
        let bytes = fs::read(&path).unwrap();
        for (record, expected) in accepted {
            assert!(bytes[record.start as usize..record.end() as usize].iter().all(|b| *b == expected));
        }
        assert_eq!(appender.position(), (1, bytes.len() as u64));
    }

    #[test]
    fn numbers_never_run_over() {
        let dir = tempfile::tempdir().unwrap();
        let appender = Appender::new(dir.path(), None, u32::MAX, pack::TARGET).unwrap();
        let refused = appender.append(dir.path(), b"x", 1, 0).map(drop);
        assert_eq!(refused.unwrap_err().kind(), ErrorKind::LimitExceeded);
    }
}
