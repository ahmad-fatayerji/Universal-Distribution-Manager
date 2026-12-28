//! Progress that several threads make together.

use std::sync::atomic::{AtomicU64, Ordering};

use udm_core::{OpContext, Phase, Progress, RelPath, Result};

/// Within a file, progress is reported every so many bytes.
const REPORT_EVERY: u64 = 4 << 20;

pub(crate) struct Tally<'a> {
    ctx: &'a OpContext,
    phase: Phase,
    bytes: AtomicU64,
    files: AtomicU64,
    total_bytes: Option<u64>,
    total_files: u64,
}

impl<'a> Tally<'a> {
    /// `total_bytes` is for phases that go through content.
    pub fn new(ctx: &'a OpContext, phase: Phase, total_bytes: Option<u64>, total_files: usize) -> Self {
        let (bytes, files) = (AtomicU64::new(0), AtomicU64::new(0));
        Self { ctx, phase, bytes, files, total_bytes, total_files: total_files as u64 }
    }

    /// Shows the phase before the first file is done, which can take a while.
    pub fn begin(&self) {
        self.report(0, None);
    }

    /// Counts a part of a file. Long files stay cancellable and visibly moving.
    pub fn add(&self, bytes: u64, current: &RelPath) -> Result<()> {
        self.ctx.check()?;
        let before = self.bytes.fetch_add(bytes, Ordering::Relaxed);
        if before / REPORT_EVERY != (before + bytes) / REPORT_EVERY {
            self.report(self.files.load(Ordering::Relaxed), Some(current));
        }
        Ok(())
    }

    pub fn file_done(&self, current: &RelPath) {
        self.report(self.files.fetch_add(1, Ordering::Relaxed) + 1, Some(current));
    }

    fn report(&self, files: u64, current: Option<&RelPath>) {
        self.ctx.report(Progress {
            done_bytes: self.bytes.load(Ordering::Relaxed),
            total_bytes: self.total_bytes,
            done_items: files,
            total_items: Some(self.total_files),
            current: current.cloned(),
            ..Progress::new(self.phase)
        });
    }
}
