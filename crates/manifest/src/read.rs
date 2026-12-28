//! Reading files: every byte once, hashed as part of its file and of its chunk.
//!
//! The files are treated as one long sequence of blocks, and every thread takes
//! the next block, whichever file it belongs to. So one large file keeps all
//! cores as busy as many files do. A file of one block is finished by the thread
//! that read it. The blocks of a larger file are read side by side, each thread
//! through a handle of its own (Windows lets a handle do one read at a time),
//! split speculatively, and then joined in order.

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::os::windows::fs::FileExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use blake3::hazmat::HasherExt;
use parking_lot::Mutex;
use udm_core::{ChunkRef, ChunkingParams, ContentHash, Error, ErrorKind, RelPath, Result};
use udm_platform::{FileStamp, SafeRoot};

use crate::buffers::{Buffers, Lent};
use crate::meter::Meter;
use crate::split::{self, Cutter, Piece, TreeHash};

/// What one thread reads of a file before taking the next block. A power of two,
/// so that a block is a complete subtree of the file's BLAKE3 tree.
pub(crate) const BLOCK: usize = 4 * 1024 * 1024;
/// Bytes read and hashed at a time when the system already holds them in memory.
/// Small enough to still be in the processor's cache for the second hash.
const STEP: usize = 512 * 1024;
/// Bytes per second below which data must be coming from the disk. The disk is
/// kept busier by asking for the rest of the block at once.
const DISK_SPEED: f64 = 300e6;
/// Chunks at the front of a guessed block that are not hashed until the block is
/// joined, because their boundaries are the ones likely to be wrong.
const UNSURE: usize = 4;
/// Ceiling for all buffers together.
const BUFFER_BUDGET: usize = 256 * 1024 * 1024;

/// A file to read, provided it is and stays in the state of its stamp.
pub(crate) struct Job<'a> {
    pub path: &'a RelPath,
    pub stamp: FileStamp,
}

pub(crate) struct Content {
    pub hash: ContentHash,
    /// Empty when no chunking was requested.
    pub chunks: Vec<ChunkRef>,
}

pub(crate) enum Outcome {
    Read(Content),
    /// The file was not in the expected state, or left it while being read.
    Changed,
    /// Another program does not let it be read.
    InUse(Error),
}

pub(crate) struct Request<'a> {
    pub root: &'a SafeRoot,
    pub chunking: Option<ChunkingParams>,
    pub threads: usize,
    pub meter: &'a Meter<'a>,
    /// Told about each file as soon as it was read, from any thread.
    pub on_read: &'a (dyn Fn(&Job, &Content) + Sync),
}

/// Reads every file and returns the outcomes in the order of `jobs`. Fails as a
/// whole when cancelled or when a file cannot be read for any other reason than
/// those in [`Outcome`].
pub(crate) fn read_files(request: &Request, jobs: &[Job]) -> Result<Vec<Outcome>> {
    let cutter = request.chunking.map(Cutter::new);
    let lead = cutter.as_ref().map_or(0, |c| c.max);
    let mut first = Vec::with_capacity(jobs.len());
    let mut blocks = 0u64;
    for job in jobs {
        first.push(blocks);
        blocks += job.stamp.size.div_ceil(BLOCK as u64).max(1);
    }
    let count = |size: u64| size.div_ceil(BLOCK as u64) as usize;
    let assembly = |size: u64| (count(size) > 1).then(|| Box::new(Mutex::new(Assembly::new(count(size)))));
    let threads = request.threads.min(usize::try_from(blocks).unwrap_or(usize::MAX)).max(1);
    // Some more than threads, because blocks may wait for one before them.
    let affordable = (BUFFER_BUDGET / (lead + BLOCK)).max(1);
    let reader = Reader {
        request,
        jobs,
        cutter,
        first,
        blocks,
        next: AtomicU64::new(0),
        large: jobs.iter().map(|job| assembly(job.stamp.size)).collect(),
        buffers: Buffers::new(lead + BLOCK, (threads + threads.div_ceil(2)).min(affordable)),
    };
    let results: Vec<_> = std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads).map(|_| scope.spawn(|| reader.work())).collect();
        let own = reader.work();
        let others = others.into_iter().map(|t| t.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
        std::iter::once(own).chain(others).collect()
    });
    let mut outcomes: Vec<Option<Outcome>> = std::iter::repeat_with(|| None).take(jobs.len()).collect();
    for result in results {
        for (job, outcome) in result? {
            outcomes[job] = Some(outcome);
        }
    }
    outcomes.into_iter().map(|o| o.ok_or_else(|| Error::internal("a file was not read"))).collect()
}

struct Reader<'a> {
    request: &'a Request<'a>,
    jobs: &'a [Job<'a>],
    cutter: Option<Cutter>,
    /// The number of each job's first block in the sequence of all blocks.
    first: Vec<u64>,
    blocks: u64,
    next: AtomicU64,
    /// Files of more than one block.
    large: Vec<Option<Box<Mutex<Assembly>>>>,
    buffers: Buffers,
}

/// What one thread keeps between blocks.
#[derive(Default)]
struct Worker {
    /// The file it read from last.
    open: Option<(usize, File)>,
    /// The last read had to wait for the disk.
    from_disk: bool,
    outcomes: Vec<(usize, Outcome)>,
}

/// Why a block came to nothing.
enum Trouble {
    /// Concerns this file only.
    File(Outcome),
    Everything(Error),
}

impl From<Error> for Trouble {
    fn from(error: Error) -> Self {
        match error.kind() {
            ErrorKind::FileInUse => Self::File(Outcome::InUse(error)),
            ErrorKind::NotFound | ErrorKind::UnsafePath => Self::File(Outcome::Changed),
            _ => Self::Everything(error),
        }
    }
}

struct Span {
    offset: u64,
    len: usize,
    /// It ends where the file ends.
    last: bool,
}

/// A block that was read, waiting to be joined to those before it.
struct Block {
    buffer: Vec<u8>,
    len: usize,
    last: bool,
    /// Its value in the file's hash tree; for a whole file, the file's hash.
    value: [u8; 32],
    /// Its chunks if one started at its front; certain for the first block.
    guess: Vec<Piece>,
}

/// Stops the other threads unless it is told that all went well.
struct StopOthers<'a>(Option<&'a Buffers>);

impl Drop for StopOthers<'_> {
    fn drop(&mut self) {
        if let Some(buffers) = self.0 {
            buffers.stop();
        }
    }
}

impl Reader<'_> {
    fn work(&self) -> Result<Vec<(usize, Outcome)>> {
        let mut worker = Worker::default();
        // Also when a progress callback panics: the others must not wait forever.
        let mut guard = StopOthers(Some(&self.buffers));
        // Taking a buffer before a block means that the earliest block that has
        // not been joined always has one, so waiting for buffers always ends.
        while let Some(buffer) = self.buffers.take() {
            let number = self.next.fetch_add(1, Ordering::Relaxed);
            if number >= self.blocks {
                self.buffers.give(buffer);
                break;
            }
            let job = self.first.partition_point(|first| *first <= number) - 1;
            self.block(&mut worker, job, number - self.first[job], buffer)?;
        }
        guard.0 = None;
        Ok(worker.outcomes)
    }

    fn block(&self, worker: &mut Worker, job: usize, index: u64, buffer: Vec<u8>) -> Result<()> {
        let mut buffer = Lent::new(buffer, &self.buffers);
        let large = self.large[job].as_deref();
        if large.is_some_and(|l| l.lock().broken) {
            return Ok(());
        }
        let size = self.jobs[job].stamp.size;
        let offset = index * BLOCK as u64;
        let len = (size - offset).min(BLOCK as u64) as usize;
        let span = Span { offset, len, last: offset + len as u64 == size };
        let mut counted = 0;
        let done =
            self.read_block(worker, job, &span, &mut buffer, &mut counted).and_then(|(value, guess)| match large {
                None => {
                    let content =
                        Content { hash: ContentHash(value), chunks: chunk_refs(&buffer[self.lead()..], &guess) };
                    self.finish(worker, job, content)
                }
                Some(large) => {
                    let block = Block { buffer: buffer.keep(), len, last: span.last, value, guess };
                    self.deliver(worker, job, large, index, block, &mut counted)
                }
            });
        let outcome = match done {
            Ok(()) => return Ok(()),
            Err(Trouble::Everything(error)) => return Err(error),
            Err(Trouble::File(outcome)) => outcome,
        };
        // The first thread to notice reports it; the others drop their blocks.
        if let Some(large) = large {
            let mut state = large.lock();
            counted += std::mem::take(&mut state.counted);
            let waiting = std::mem::take(&mut state.waiting);
            waiting.into_values().for_each(|block| self.buffers.give(block.buffer));
            if !std::mem::replace(&mut state.broken, true) {
                worker.outcomes.push((job, outcome));
            }
        } else {
            worker.outcomes.push((job, outcome));
        }
        self.request.meter.undo(counted);
        Ok(())
    }

    /// Reads a block, hashes it and splits it into chunks. `counted` receives
    /// the bytes reported as progress, also on failure.
    fn read_block(
        &self,
        worker: &mut Worker,
        job: usize,
        span: &Span,
        buffer: &mut [u8],
        counted: &mut u64,
    ) -> Result<([u8; 32], Vec<Piece>), Trouble> {
        let Job { path, stamp } = &self.jobs[job];
        let Worker { open, from_disk, .. } = worker;
        if open.as_ref().is_none_or(|(open, _)| *open != job) {
            *open = None;
            let (file, now) = self.request.root.open_to_scan(path)?;
            if now != *stamp {
                return Err(Trouble::File(Outcome::Changed));
            }
            *open = Some((job, file));
        }
        let (_, file) = open.as_ref().expect("opened above");
        let body = &mut buffer[self.lead()..][..span.len];
        let mut hasher = blake3::Hasher::new();
        hasher.set_input_offset(span.offset);
        let mut pieces: Vec<Piece> = Vec::new();
        let (mut filled, mut at) = (0, 0);
        loop {
            let from = filled;
            filled = if *from_disk { span.len } else { span.len.min(from + STEP) };
            let start = Instant::now();
            let whole = read_at(file, &mut body[from..filled], span.offset + from as u64);
            if !whole.map_err(|e| Error::io("could not read", self.request.root.native(path))(e))? {
                return Err(Trouble::File(Outcome::Changed));
            }
            *from_disk = ((filled - from) as f64) < start.elapsed().as_secs_f64() * DISK_SPEED;
            let complete = filled == span.len;
            if let Some(cutter) = &self.cutter {
                // Before the end, searching only where a whole chunk is certain
                // to be there saves searching the same bytes again.
                while (complete || filled - at >= cutter.max)
                    && let Some(len) = cutter.next(&body[at..filled], complete && span.last)
                {
                    let certain = span.offset == 0 || pieces.len() >= UNSURE;
                    let hash = certain.then(|| ContentHash::of(&body[at..at + len]));
                    at += len;
                    pieces.push(Piece { end: at, hash });
                }
            }
            // A file of one chunk has that chunk's hash: do not hash it twice.
            let single = match &pieces[..] {
                [only] if from == 0 && complete && span.offset == 0 && only.end == size_of_file(stamp) => only.hash,
                _ => None,
            };
            if single.is_none() {
                hasher.update(&body[from..filled]);
            }
            *counted += (filled - from) as u64;
            self.request.meter.add((filled - from) as u64, 0, path)?;
            if complete {
                let value = match single {
                    Some(hash) => hash.0,
                    None if span.offset == 0 && span.last => *hasher.finalize().as_bytes(),
                    None => hasher.finalize_non_root(),
                };
                return Ok((value, pieces));
            }
        }
    }

    /// Space in front of each block for the unfinished chunk before it.
    fn lead(&self) -> usize {
        self.cutter.as_ref().map_or(0, |c| c.max)
    }

    /// Hands in a block of a large file, and joins every block whose turn it is.
    /// Joining is quick and in order; hashing what is left happens outside the
    /// lock, so several threads can work on blocks of one file.
    fn deliver(
        &self,
        worker: &mut Worker,
        job: usize,
        large: &Mutex<Assembly>,
        index: u64,
        block: Block,
        counted: &mut u64,
    ) -> Result<(), Trouble> {
        let mut state = large.lock();
        if state.broken {
            self.buffers.give(block.buffer);
            return Err(Trouble::File(Outcome::Changed));
        }
        state.counted += std::mem::take(counted);
        state.waiting.insert(index, block);
        while let Some((index, mut block)) = state.next_block() {
            let (start, pieces) = state.join(self.cutter.as_ref(), &mut block);
            drop(state);
            let chunks = chunk_refs(&block.buffer[start..], &pieces);
            self.buffers.give(block.buffer);
            state = large.lock();
            state.chunks[index] = chunks;
            state.unfinished -= 1;
        }
        if state.unfinished > 0 || state.broken {
            return Ok(());
        }
        // Exactly one thread gets here: the one that completed the last block.
        let content = state.content();
        drop(state);
        self.finish(worker, job, content)
    }

    /// Accepts the content if the file is still the one that was opened.
    fn finish(&self, worker: &mut Worker, job: usize, content: Content) -> Result<(), Trouble> {
        let read = &self.jobs[job];
        if self.request.root.stamp(read.path)? != read.stamp {
            return Err(Trouble::File(Outcome::Changed));
        }
        (self.request.on_read)(read, &content);
        worker.outcomes.push((job, Outcome::Read(content)));
        self.request.meter.add(0, 1, read.path)?;
        Ok(())
    }
}

fn size_of_file(stamp: &FileStamp) -> usize {
    usize::try_from(stamp.size).unwrap_or(usize::MAX)
}

/// Fills `buffer` from `offset`. `false` if the file ends before that.
pub(crate) fn read_at(file: &File, mut buffer: &mut [u8], mut offset: u64) -> io::Result<bool> {
    while !buffer.is_empty() {
        match file.seek_read(buffer, offset) {
            Ok(0) => return Ok(false),
            Ok(read) => {
                buffer = &mut buffer[read..];
                offset += read as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

/// The chunks that `pieces` describe, hashing those not hashed yet.
fn chunk_refs(window: &[u8], pieces: &[Piece]) -> Vec<ChunkRef> {
    let mut start = 0;
    let to_ref = |piece: &Piece| {
        let bytes = &window[std::mem::replace(&mut start, piece.end)..piece.end];
        ChunkRef { hash: piece.hash.unwrap_or_else(|| ContentHash::of(bytes)), len: bytes.len() as u32 }
    };
    pieces.iter().map(to_ref).collect()
}

/// The progress of one large file.
struct Assembly {
    /// The block to join next.
    next: u64,
    /// Blocks that were read before their turn.
    waiting: BTreeMap<u64, Block>,
    /// The start of a chunk that ends in a later block.
    tail: Vec<u8>,
    tree: TreeHash,
    hash: Option<ContentHash>,
    /// By block, the chunks that end in it.
    chunks: Vec<Vec<ChunkRef>>,
    /// Blocks whose chunks are not all hashed.
    unfinished: usize,
    /// Bytes reported as progress.
    counted: u64,
    /// The file changed or is in use; its outcome has been recorded.
    broken: bool,
}

impl Assembly {
    fn new(blocks: usize) -> Self {
        Self {
            next: 0,
            waiting: BTreeMap::new(),
            tail: Vec::new(),
            tree: TreeHash::default(),
            hash: None,
            chunks: vec![Vec::new(); blocks],
            unfinished: blocks,
            counted: 0,
            broken: false,
        }
    }

    fn next_block(&mut self) -> Option<(usize, Block)> {
        let block = self.waiting.remove(&self.next)?;
        self.next += 1;
        Some((self.next as usize - 1, block))
    }

    /// Puts the unfinished chunk in front of the block and settles the chunks
    /// that end in it. Returns where in the buffer the first of them starts.
    fn join(&mut self, cutter: Option<&Cutter>, block: &mut Block) -> (usize, Vec<Piece>) {
        if block.last {
            self.hash = Some(std::mem::take(&mut self.tree).finish(block.value));
        } else {
            self.tree.push(block.value);
        }
        let Some(cutter) = cutter else { return (0, Vec::new()) };
        let lead = self.tail.len();
        let start = cutter.max - lead;
        block.buffer[start..cutter.max].copy_from_slice(&self.tail);
        let window = &block.buffer[start..cutter.max + block.len];
        let mut pieces = Vec::with_capacity(block.guess.len() + UNSURE);
        let rest = split::join(cutter, window, lead, &block.guess, block.last, &mut pieces);
        self.tail.clear();
        self.tail.extend_from_slice(&window[rest..]);
        (start, pieces)
    }

    fn content(&mut self) -> Content {
        let hash = self.hash.take().expect("the last block was joined");
        Content { hash, chunks: std::mem::take(&mut self.chunks).concat() }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use proptest::prelude::*;
    use tempfile::TempDir;
    use udm_core::testkit::random_bytes;
    use udm_core::{CancelToken, OpContext, Phase, Progress, chunk_reader};

    use super::*;

    const SMALL: ChunkingParams = ChunkingParams { min: 16 * 1024, avg: 64 * 1024, max: 256 * 1024 };

    struct Folder {
        dir: TempDir,
        root: SafeRoot,
        paths: Vec<RelPath>,
    }

    impl Folder {
        fn new(contents: &[&[u8]]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let paths = (0..contents.len()).map(|i| RelPath::parse(&format!("f{i}")).unwrap());
            let paths: Vec<_> = paths.collect();
            for (path, content) in paths.iter().zip(contents) {
                fs::write(dir.path().join(path.as_str()), content).unwrap();
            }
            Self { root: SafeRoot::open(dir.path()).unwrap(), dir, paths }
        }

        fn path(&self, index: usize) -> PathBuf {
            self.dir.path().join(self.paths[index].as_str())
        }

        fn jobs(&self) -> Vec<Job<'_>> {
            self.paths.iter().map(|path| Job { path, stamp: self.root.stamp(path).unwrap() }).collect()
        }

        fn read(
            &self,
            jobs: &[Job],
            threads: usize,
            chunking: Option<ChunkingParams>,
            ctx: &OpContext,
        ) -> Result<Vec<Outcome>> {
            let bytes = jobs.iter().map(|j| j.stamp.size).sum();
            let meter = Meter::new(ctx, Phase::Scanning, jobs.len(), bytes);
            let on_read = |_: &Job, _: &Content| {};
            read_files(&Request { root: &self.root, chunking, threads, meter: &meter, on_read: &on_read }, jobs)
        }
    }

    fn reporting_to(sink: impl Fn(Progress) + Send + Sync + 'static) -> OpContext {
        OpContext::new(Arc::new(sink), CancelToken::new())
    }

    /// What the shared chunker of the workspace says.
    fn expected(bytes: &[u8], params: ChunkingParams) -> (ContentHash, Vec<ChunkRef>) {
        let mut chunks = Vec::new();
        chunk_reader(
            bytes,
            params,
            |e| panic!("{e}"),
            |chunk, _| {
                chunks.push(chunk);
                Ok(())
            },
        )
        .unwrap();
        (ContentHash::of(bytes), chunks)
    }

    fn content(outcome: &Outcome) -> (ContentHash, Vec<ChunkRef>) {
        match outcome {
            Outcome::Read(content) => (content.hash, content.chunks.clone()),
            Outcome::Changed => panic!("reported as changed"),
            Outcome::InUse(error) => panic!("{error}"),
        }
    }

    fn assert_read_correctly(contents: &[&[u8]], params: ChunkingParams) {
        let folder = Folder::new(contents);
        for threads in [1, 3, 16] {
            let outcomes = folder.read(&folder.jobs(), threads, Some(params), &OpContext::detached()).unwrap();
            for (outcome, bytes) in outcomes.iter().zip(contents) {
                assert!(content(outcome) == expected(bytes, params), "{} bytes, {threads} threads", bytes.len());
            }
            let outcomes = folder.read(&folder.jobs(), threads, None, &OpContext::detached()).unwrap();
            for (outcome, bytes) in outcomes.iter().zip(contents) {
                assert!(content(outcome) == (ContentHash::of(bytes), Vec::new()));
            }
        }
    }

    #[test]
    fn sizes_around_every_edge() {
        let bytes = random_bytes(3, 3 * BLOCK + 1);
        let max = SMALL.max as usize;
        let edges = [0, SMALL.min as usize, max, STEP, STEP + max, BLOCK, BLOCK + STEP, 2 * BLOCK, 3 * BLOCK];
        let mut contents: Vec<&[u8]> = Vec::new();
        for edge in edges {
            contents.extend([edge.saturating_sub(1), edge, edge + 1].map(|len| &bytes[..len]));
        }
        assert_read_correctly(&contents, SMALL);
    }

    #[test]
    fn content_without_natural_boundaries() {
        // Every chunk has the largest size, so no guess is ever right by chance.
        let zeros = vec![0; 2 * BLOCK + 12_345];
        let mut mixed = random_bytes(4, 3 * BLOCK);
        mixed[BLOCK - 300_000..BLOCK + 700_000].fill(7);
        mixed[2 * BLOCK - 1..2 * BLOCK + 400_000].fill(0);
        assert_read_correctly(&[&zeros, &mixed], SMALL);
        // Chunks that are larger than a block.
        let large = ChunkingParams { min: 1 << 20, avg: 4 << 20, max: 16 << 20 };
        large.validate().unwrap();
        assert_read_correctly(&[&zeros, &mixed], large);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(12))]
        #[test]
        fn random_files(sizes in proptest::collection::vec(0..3 * BLOCK, 1..4), seed: u64, shift in 0..4u32) {
            let contents: Vec<_> = (0u64..).zip(sizes).map(|(i, size)| random_bytes(seed ^ i, size)).collect();
            let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
            assert_read_correctly(&contents, ChunkingParams::with_average((16 * 1024) << shift));
        }
    }

    #[test]
    fn a_file_in_another_state_is_reported_and_the_others_are_read() {
        let large = random_bytes(5, 3 * BLOCK);
        let folder = Folder::new(&[&large, b"small", &large, &large, b"other"]);
        let jobs = folder.jobs();
        fs::write(folder.path(0), &large[1..]).unwrap();
        fs::write(folder.path(1), b"").unwrap();
        fs::remove_file(folder.path(2)).unwrap();
        for threads in [1, 8] {
            let outcomes = folder.read(&jobs, threads, Some(SMALL), &OpContext::detached()).unwrap();
            assert!(outcomes[..3].iter().all(|o| matches!(o, Outcome::Changed)));
            assert!(content(&outcomes[3]) == expected(&large, SMALL));
            assert_eq!(content(&outcomes[4]).0, ContentHash::of(b"other"));
        }
    }

    #[test]
    fn a_change_while_a_large_file_is_read_is_noticed() {
        let large = random_bytes(6, 6 * BLOCK);
        let folder = Folder::new(&[&large]);
        let writer = fs::OpenOptions::new().write(true).open(folder.path(0)).unwrap();
        let jobs = folder.jobs();
        std::thread::sleep(std::time::Duration::from_millis(50));
        // The same size, by a writer that keeps the file open, once some of it
        // has been read.
        let written = AtomicU64::new(0);
        let ctx = reporting_to(move |progress| {
            if progress.done_bytes > 0 && written.swap(1, Ordering::Relaxed) == 0 {
                writer.seek_write(b"changed", 0).unwrap();
            }
        });
        let outcomes = folder.read(&jobs, 4, Some(SMALL), &ctx).unwrap();
        assert!(matches!(outcomes[..], [Outcome::Changed]));
    }

    #[test]
    fn a_locked_file_is_in_use_and_does_not_stop_the_others() {
        let large = random_bytes(7, 2 * BLOCK);
        let folder = Folder::new(&[&large, b"free"]);
        let jobs = folder.jobs();
        let _lock = fs::OpenOptions::new().read(true).share_mode(0).open(folder.path(0)).unwrap();
        let outcomes = folder.read(&jobs, 8, Some(SMALL), &OpContext::detached()).unwrap();
        assert!(matches!(&outcomes[0], Outcome::InUse(e) if e.kind() == ErrorKind::FileInUse));
        assert_eq!(content(&outcomes[1]).0, ContentHash::of(b"free"));
    }

    #[test]
    fn a_panic_in_a_callback_does_not_hang_the_other_threads() {
        let large = random_bytes(8, 20 * BLOCK);
        let folder = Folder::new(&[&large]);
        // Only one thread fails, and the file has more blocks than there are
        // buffers: without the first block, the others would wait forever.
        let failed = AtomicBool::new(false);
        let ctx = reporting_to(move |_| {
            assert!(failed.swap(true, Ordering::Relaxed), "on purpose");
        });
        let read = std::panic::AssertUnwindSafe(|| folder.read(&folder.jobs(), 8, Some(SMALL), &ctx).map(drop));
        assert!(std::panic::catch_unwind(read).is_err());
    }
}
