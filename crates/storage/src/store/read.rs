//! Reading from pack files.

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::path::Path;

use parking_lot::Mutex;

use super::pack;

/// Open handles kept for reuse.
const MAX_IDLE: usize = 128;

/// Read handles of one folder. Each serves one thread at a time, because
/// Windows works through the reads on one handle one after the other, however
/// many threads issue them.
pub(super) struct Readers {
    idle: Mutex<VecDeque<(u32, File)>>,
    /// Set for a hard disk: threads take turns instead of making the disk move
    /// between them.
    turn: Option<Mutex<()>>,
}

impl Readers {
    pub fn new(folder: &Path) -> Self {
        let slow = udm_platform::seek_penalty(folder) == Some(true);
        Self { idle: Mutex::default(), turn: slow.then(Mutex::default) }
    }

    pub fn prefers_one_at_a_time(&self) -> bool {
        self.turn.is_some()
    }

    /// Fills `buffer` from this place. `UnexpectedEof` if the pack ends before,
    /// `NotFound` if there is no such pack.
    pub fn read(&self, folder: &Path, pack: u32, start: u64, buffer: &mut [u8]) -> io::Result<()> {
        let _turn = self.turn.as_ref().map(|turn| turn.lock());
        let ready = {
            let mut idle = self.idle.lock();
            let found = idle.iter().rposition(|(number, _)| *number == pack);
            found.and_then(|at| idle.swap_remove_back(at))
        };
        let file = match ready {
            Some((_, file)) => file,
            None => File::open(pack::path(folder, pack))?,
        };
        let result = pack::read_at(&file, buffer, start);
        let mut idle = self.idle.lock();
        idle.push_back((pack, file));
        // Closed after the lock is released.
        let _surplus = if idle.len() > MAX_IDLE { idle.pop_front() } else { None };
        drop(idle);
        result
    }

    /// Closes every handle of a pack, so that it can be deleted. Nobody may be
    /// reading from it.
    pub fn close(&self, pack: u32) {
        self.idle.lock().retain(|(number, _)| *number != pack);
    }
}
