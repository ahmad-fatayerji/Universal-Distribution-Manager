//! Reading originals and writing rebuilt files.
//!
//! An original that is replaced or removed must be proven unchanged, and its
//! disappearing data may have to be kept. A [`SourcePass`] does both in one
//! sequential read, and hands the ranges a rebuilt file reuses to its output on
//! the way.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::thread::JoinHandle;

use udm_core::{BlobRef, BlobSink, ChunkRef, ContentHash, Error, Hasher, OpContext, RelPath, Result};
use udm_platform::{FileStamp, SafeRoot, file_stamp};

use crate::env::{Drive, Env};
use crate::fsutil::{name_in_use, source_changed};
use crate::journal::Original;
use crate::pool;

/// Tests work with files that are smaller by this factor, so that they too
/// consist of many blocks.
const SCALE: usize = if cfg!(test) { 1024 } else { 1 };
/// Size of the sequential reads and writes.
const BLOCK: usize = (1 << 20) / SCALE;
/// Files from this size on get larger blocks, hashed on all cores, so that one
/// large file does not run on a single core.
const LARGE_FILE: u64 = ((32 << 20) / SCALE) as u64;
const LARGE_BLOCK: usize = (8 << 20) / SCALE;
/// Threads that read the parts of a large block from a solid-state drive.
const READERS: usize = 4;
/// Threads that store the data to be kept of a large block, which includes
/// compressing it.
const KEEPERS: usize = 8;
/// Blocks a large file is written in, and how many of them exist.
const WRITE_BLOCK: usize = (2 << 20) / SCALE;
const WRITE_BLOCKS: usize = 3;
/// Below this, spreading a hash over the cores costs more than it gains.
const PARALLEL_HASH: usize = (256 << 10) / SCALE;

/// NTFS keeps the content of files below about this size in its own tables.
/// Handing such content to the drive means a flush of the log for every file,
/// which takes milliseconds each.
const TINY_FILE: u64 = 1024;
/// A file that is made this long first gets space of its own instead, and
/// keeps it.
const OWN_SPACE: u64 = 4096;

/// How to go through a file: small ones are handled by one thread each, large
/// ones by several.
#[derive(Clone, Copy)]
pub(crate) struct Pace {
    large: bool,
    /// Whether the drive likes several requests at a time.
    parallel_io: bool,
}

impl Pace {
    pub fn new(drive: Drive, size: u64) -> Self {
        let large = size >= LARGE_FILE;
        Self { large, parallel_io: large && drive.threads > 1 }
    }

    /// Grows `block` to the size that suits the file.
    fn fit(self, block: &mut Vec<u8>) -> &mut [u8] {
        let wanted = if self.large { LARGE_BLOCK } else { BLOCK };
        if block.len() < wanted {
            block.resize(wanted, 0);
        }
        &mut block[..wanted]
    }

    /// Creates a file to write this way at `path`, where nothing may be.
    pub fn create(self, path: &Path) -> io::Result<File> {
        const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;
        // Keeps the drive busy from the start instead of leaving a large file
        // in memory until the flush at the end.
        let flags = if self.parallel_io { FILE_FLAG_WRITE_THROUGH } else { 0 };
        OpenOptions::new().write(true).create_new(true).custom_flags(flags).open(path)
    }

    fn feed(self, hasher: &mut Hasher, data: &[u8]) {
        if self.large && data.len() >= PARALLEL_HASH {
            hasher.update_parallel(data);
        } else {
            hasher.update(data);
        }
    }

    fn read_at(self, file: &File, at: u64, into: &mut [u8]) -> io::Result<()> {
        if !self.parallel_io || into.len() < LARGE_BLOCK / READERS {
            return read_at(file, at, into);
        }
        let part = into.len().div_ceil(READERS);
        std::thread::scope(|scope| {
            let parts: Vec<_> = (0u64..)
                .zip(into.chunks_mut(part))
                .map(|(index, slice)| scope.spawn(move || read_at(file, at + index * part as u64, slice)))
                .collect();
            parts.into_iter().try_for_each(|part| part.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
        })
    }
}

/// Opens a file below the root and records which state of it that was.
pub(crate) fn open(root: &SafeRoot, path: &RelPath) -> Result<(File, FileStamp)> {
    root.open_to_scan(path).map_err(|e| name_in_use(e, path))
}

/// Describes a failed read of a file below the root. One that ends early has
/// changed since its size was read.
pub(crate) fn read_failed<'a>(root: &'a SafeRoot, path: &'a RelPath) -> impl Fn(io::Error) -> Error + 'a {
    move |error| match error.kind() {
        io::ErrorKind::UnexpectedEof => source_changed(path),
        _ => name_in_use(Error::io("could not read", root.native(path))(error), path),
    }
}

fn read_at(file: &File, mut at: u64, mut into: &mut [u8]) -> io::Result<()> {
    while !into.is_empty() {
        match file.seek_read(into, at) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(read) => {
                at += read as u64;
                into = &mut into[read..];
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Reads `from..to` of an open file, calling `each` with every block.
pub(crate) fn read_range(
    file: &File,
    from: u64,
    to: u64,
    pace: Pace,
    block: &mut Vec<u8>,
    failed: impl Fn(io::Error) -> Error,
    mut each: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let block = pace.fit(block);
    let mut at = from;
    while at < to {
        let len = (to - at).min(block.len() as u64) as usize;
        pace.read_at(file, at, &mut block[..len]).map_err(&failed)?;
        each(&block[..len])?;
        at += len as u64;
    }
    Ok(())
}

/// Hashes the first `size` bytes of an open file, telling `each` the length of
/// every block.
pub(crate) fn hash_of(
    file: &File,
    size: u64,
    drive: Drive,
    block: &mut Vec<u8>,
    failed: impl Fn(io::Error) -> Error,
    mut each: impl FnMut(u64) -> Result<()>,
) -> Result<ContentHash> {
    let pace = Pace::new(drive, size);
    let mut hasher = Hasher::new();
    read_range(file, 0, size, pace, block, failed, |data| {
        pace.feed(&mut hasher, data);
        each(data.len() as u64)
    })?;
    Ok(hasher.finish())
}

/// Writes blocks on a thread of its own and straight to the drive, so that a
/// large file is written while the next part of it is read and hashed.
struct Writer {
    full: Option<SyncSender<Vec<u8>>>,
    empty: Receiver<Vec<u8>>,
    thread: Option<JoinHandle<io::Result<File>>>,
}

impl Writer {
    fn start(file: File) -> io::Result<Self> {
        let (full, blocks) = sync_channel::<Vec<u8>>(WRITE_BLOCKS);
        let (written, empty): (Sender<Vec<u8>>, _) = channel();
        for _ in 1..WRITE_BLOCKS {
            _ = written.send(Vec::with_capacity(WRITE_BLOCK));
        }
        let work = move || {
            let mut file = file;
            for mut block in blocks {
                file.write_all(&block)?;
                block.clear();
                // Nobody waits for the last ones.
                _ = written.send(block);
            }
            Ok(file)
        };
        let thread = std::thread::Builder::new().name("udm-write".into()).spawn(work)?;
        Ok(Self { full: Some(full), empty, thread: Some(thread) })
    }

    /// Hands over a full block and returns an empty one.
    fn write(&mut self, block: Vec<u8>) -> io::Result<Vec<u8>> {
        let sent = self.full.as_ref().is_some_and(|full| full.send(block).is_ok());
        match sent.then(|| self.empty.recv()) {
            Some(Ok(empty)) => Ok(empty),
            // The thread only stops early when a write failed.
            _ => Err(self.finish().err().unwrap_or_else(|| io::ErrorKind::BrokenPipe.into())),
        }
    }

    /// Waits until everything is written.
    fn finish(&mut self) -> io::Result<File> {
        self.full = None;
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(result)) => result,
            _ => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
}

/// The file must be closed before anyone deletes it.
impl Drop for Writer {
    fn drop(&mut self) {
        _ = self.finish();
    }
}

enum Sink {
    Here(File),
    Thread(Writer),
}

/// A rebuilt file that hashes what it writes, in large blocks.
pub(crate) struct Output<'a> {
    sink: Sink,
    hasher: Hasher,
    buffer: &'a mut Vec<u8>,
    written: u64,
    pace: Pace,
}

impl<'a> Output<'a> {
    /// Fills `file`, which is new. `buffer` is reused between files to avoid an
    /// allocation per file.
    pub fn new(file: File, size: u64, pace: Pace, buffer: &'a mut Vec<u8>) -> io::Result<Self> {
        if size >= BLOCK as u64 {
            // Keeps the file in one piece, and finds out early that it fits.
            file.set_len(size)?;
        } else if (1..TINY_FILE).contains(&size) {
            file.set_len(OWN_SPACE)?;
        }
        let sink = if pace.parallel_io { Sink::Thread(Writer::start(file)?) } else { Sink::Here(file) };
        buffer.clear();
        Ok(Self { sink, hasher: Hasher::new(), buffer, written: 0, pace })
    }

    pub fn push(&mut self, mut data: &[u8]) -> io::Result<()> {
        let long = data.len() >= PARALLEL_HASH;
        let block = match self.sink {
            Sink::Here(_) => BLOCK,
            Sink::Thread(_) => WRITE_BLOCK,
        };
        if long && matches!(self.sink, Sink::Here(_)) {
            self.drain()?;
        }
        if long && let Sink::Here(file) = &mut self.sink {
            // Long pieces go straight through without being copied.
            self.written += data.len() as u64;
            self.pace.feed(&mut self.hasher, data);
            return file.write_all(data);
        }
        while !data.is_empty() {
            let (now, later) = data.split_at(data.len().min(block - self.buffer.len()));
            self.buffer.extend_from_slice(now);
            if self.buffer.len() == block {
                self.drain()?;
            }
            data = later;
        }
        Ok(())
    }

    fn drain(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        self.written += self.buffer.len() as u64;
        self.pace.feed(&mut self.hasher, self.buffer);
        match &mut self.sink {
            Sink::Here(file) => file.write_all(self.buffer)?,
            Sink::Thread(writer) => *self.buffer = writer.write(std::mem::take(self.buffer))?,
        }
        self.buffer.clear();
        Ok(())
    }

    /// The file, the hash of its content and the number of bytes written.
    pub fn finish(mut self) -> io::Result<(File, ContentHash, u64)> {
        self.drain()?;
        let file = match self.sink {
            Sink::Here(file) => file,
            Sink::Thread(mut writer) => writer.finish()?,
        };
        if (1..TINY_FILE).contains(&self.written) {
            file.set_len(self.written)?;
        }
        Ok((file, self.hasher.finish(), self.written))
    }
}

impl Write for Output<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.push(data)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.drain()
    }
}

/// One sequential read of an original.
pub(crate) struct SourcePass<'a> {
    root: &'a SafeRoot,
    pub original: &'a Original<'a>,
    pub file: File,
    stamp: FileStamp,
    /// Everything before this has been read and hashed.
    pub position: u64,
    hasher: Hasher,
    /// Receives the data to keep, if there is any.
    history: Option<&'a dyn BlobSink>,
    chunk: usize,
    chunk_start: u64,
    /// Next entry of `original.keep`.
    wanted: usize,
    partial: Vec<u8>,
    env: &'a Env,
    pub pace: Pace,
    ctx: &'a OpContext,
}

impl<'a> SourcePass<'a> {
    /// Fails if the original does not even have the expected size.
    pub fn open(
        root: &'a SafeRoot,
        original: &'a Original<'a>,
        history: Option<&'a dyn BlobSink>,
        env: &'a Env,
        drive: Drive,
        ctx: &'a OpContext,
    ) -> Result<Self> {
        let (file, stamp) = open(root, &original.path)?;
        if original.expected.map(|(_, size)| size) != Some(stamp.size) {
            return Err(source_changed(&original.path));
        }
        Ok(Self {
            root,
            original,
            file,
            stamp,
            position: 0,
            hasher: Hasher::new(),
            history: history.filter(|_| !original.keep.is_empty()),
            chunk: 0,
            chunk_start: 0,
            wanted: 0,
            partial: Vec::new(),
            env,
            pace: Pace::new(drive, stamp.size),
            ctx,
        })
    }

    /// Reads up to `end`, passing each block to `each`.
    pub fn advance(&mut self, end: u64, block: &mut Vec<u8>, mut each: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let end = end.min(self.stamp.size);
        let block = self.pace.fit(block);
        while self.position < end {
            self.ctx.check()?;
            let at = self.position;
            let len = (end - at).min(block.len() as u64) as usize;
            let data = &mut block[..len];
            self.pace.read_at(&self.file, at, data).map_err(read_failed(self.root, &self.original.path))?;
            self.pace.feed(&mut self.hasher, data);
            self.keep(at, data)?;
            self.position = at + len as u64;
            each(data)?;
        }
        Ok(())
    }

    /// Stores the parts of this block that belong to data to be kept.
    fn keep(&mut self, mut at: u64, mut data: &[u8]) -> Result<()> {
        let Some(history) = self.history else { return Ok(()) };
        let (original, env) = (self.original, self.env);
        let store = |chunk: &ChunkRef, bytes: &[u8]| {
            if ContentHash::of(bytes) != chunk.hash {
                return Err(source_changed(&original.path));
            }
            env.step()?;
            history.put(&BlobRef { hash: chunk.hash, len: chunk.len }, bytes)
        };
        // Those that lie in this block as a whole need no copy.
        let mut whole = Vec::new();
        while !data.is_empty() {
            let Some(chunk) = original.chunks.get(self.chunk) else { break };
            let end = self.chunk_start + u64::from(chunk.len);
            let (now, later) = data.split_at((end - at).min(data.len() as u64) as usize);
            at += now.len() as u64;
            data = later;
            let wanted = original.keep.get(self.wanted).is_some_and(|&w| w as usize == self.chunk);
            if wanted && now.len() == chunk.len as usize {
                whole.push((chunk, now));
            } else if wanted {
                self.partial.extend_from_slice(now);
            }
            if at == end {
                if !self.partial.is_empty() {
                    store(chunk, &self.partial)?;
                    self.partial.clear();
                }
                self.wanted += usize::from(wanted);
                self.chunk += 1;
                self.chunk_start = end;
            }
        }
        let threads = if self.pace.parallel_io { KEEPERS } else { 1 };
        pool::for_each(threads, whole.len(), |index, _: &mut ()| {
            let (chunk, bytes) = whole[index];
            store(chunk, bytes)
        })
    }

    /// Reads the rest and checks the content. Returns the state that was read.
    pub fn finish(mut self, block: &mut Vec<u8>) -> Result<FileStamp> {
        self.advance(self.stamp.size, block, |_| Ok(()))?;
        let path = &self.original.path;
        let now = file_stamp(&self.file).map_err(Error::io("could not inspect", self.root.native(path)))?;
        if Some(self.hasher.finish()) != self.original.expected.map(|(hash, _)| hash) || now != self.stamp {
            return Err(source_changed(path));
        }
        Ok(self.stamp)
    }
}
