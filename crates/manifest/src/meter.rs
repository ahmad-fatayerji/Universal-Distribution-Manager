//! Progress shared by the reading threads.

use parking_lot::Mutex;
use udm_core::{OpContext, Phase, Progress, RelPath, Result};

pub(crate) struct Meter<'a> {
    ctx: &'a OpContext,
    phase: Phase,
    total_bytes: u64,
    total_items: u64,
    /// Bytes and items. Under one lock, so that whoever adds the last of either
    /// is certain to report both totals.
    done: Mutex<(u64, u64)>,
}

impl<'a> Meter<'a> {
    pub fn new(ctx: &'a OpContext, phase: Phase, total_items: usize, total_bytes: u64) -> Self {
        Self { ctx, phase, total_bytes, total_items: total_items as u64, done: Mutex::default() }
    }

    /// Reports the new totals, then stops the caller if the user cancelled.
    pub fn add(&self, bytes: u64, items: u64, current: &RelPath) -> Result<()> {
        let (done_bytes, done_items) = {
            let mut done = self.done.lock();
            done.0 += bytes;
            done.1 += items;
            *done
        };
        self.ctx.report(Progress {
            done_bytes,
            done_items,
            total_bytes: Some(self.total_bytes),
            total_items: Some(self.total_items),
            current: Some(current.clone()),
            ..Progress::new(self.phase)
        });
        self.ctx.check()
    }

    /// Takes back the bytes of a read that has to be repeated.
    pub fn undo(&self, bytes: u64) {
        self.done.lock().0 -= bytes;
    }
}
