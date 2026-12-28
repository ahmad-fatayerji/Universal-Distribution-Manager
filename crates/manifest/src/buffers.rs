//! Reusing a bounded amount of memory among threads.

use std::ops::{Deref, DerefMut};

use parking_lot::{Condvar, Mutex};

/// A fixed number of equal buffers, made when first needed.
pub(crate) struct Buffers {
    len: usize,
    state: Mutex<BufferState>,
    returned: Condvar,
}

struct BufferState {
    free: Vec<Vec<u8>>,
    unmade: usize,
    stopped: bool,
}

impl Buffers {
    pub fn new(len: usize, count: usize) -> Self {
        let state = BufferState { free: Vec::new(), unmade: count, stopped: false };
        Self { len, state: Mutex::new(state), returned: Condvar::new() }
    }

    /// Waits for a buffer. `None` once reading has been stopped.
    pub fn take(&self) -> Option<Vec<u8>> {
        let mut state = self.state.lock();
        loop {
            if state.stopped {
                return None;
            }
            // The one returned last is the most likely to still be cached.
            if let Some(buffer) = state.free.pop() {
                return Some(buffer);
            }
            if state.unmade > 0 {
                state.unmade -= 1;
                drop(state);
                return Some(vec![0; self.len]);
            }
            self.returned.wait(&mut state);
        }
    }

    pub fn give(&self, buffer: Vec<u8>) {
        self.state.lock().free.push(buffer);
        self.returned.notify_one();
    }

    pub fn stop(&self) {
        self.state.lock().stopped = true;
        self.returned.notify_all();
    }
}

/// A buffer that goes back unless it is kept.
pub(crate) struct Lent<'a> {
    data: Vec<u8>,
    home: &'a Buffers,
}

impl<'a> Lent<'a> {
    pub fn new(data: Vec<u8>, home: &'a Buffers) -> Self {
        Self { data, home }
    }

    pub fn keep(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.data)
    }
}

impl Deref for Lent<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.data
    }
}

impl DerefMut for Lent<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        if !self.data.is_empty() {
            self.home.give(std::mem::take(&mut self.data));
        }
    }
}
