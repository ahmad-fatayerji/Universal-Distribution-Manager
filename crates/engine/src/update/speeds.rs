//! How fast this computer has written updates and downloaded their data, for
//! the estimate of a preview and the weights of the progress bar. Nothing is
//! claimed before something was measured.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{Inner, files};

/// Less says more about starting up than about the drive or the line.
const SMALLEST: u64 = 8 * 1024 * 1024;
/// How much the newest measurement counts.
const WEIGHT: f64 = 0.5;
const MAX_BYTES: u64 = 1024;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Speeds {
    /// Bytes per second.
    pub write: Option<u64>,
    pub download: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Kind {
    /// Putting an update into a folder: rebuilding, moving and checking.
    Write,
    Download,
}

fn path(engine: &Inner) -> std::path::PathBuf {
    engine.config.data_dir.join("speeds.json")
}

pub(super) fn measured(engine: &Inner) -> Speeds {
    files::read_json(&path(engine), MAX_BYTES).unwrap_or_default()
}

fn blend(before: Option<u64>, bytes: u64, took: Duration) -> Option<u64> {
    let now = bytes as f64 / took.as_secs_f64().max(0.001);
    let blended = before.map_or(now, |before| before as f64 + WEIGHT * (now - before as f64));
    Some((blended as u64).max(1))
}

/// A failure here only costs the estimate.
pub(super) fn record(engine: &Inner, kind: Kind, bytes: u64, took: Duration) {
    if bytes < SMALLEST {
        return;
    }
    let _alone = engine.update.speeds.lock();
    let mut speeds = measured(engine);
    let speed = match kind {
        Kind::Write => &mut speeds.write,
        Kind::Download => &mut speeds.download,
    };
    *speed = blend(*speed, bytes, took);
    if let Err(error) = files::write_json(&path(engine), &speeds) {
        tracing::warn!(%error, "a measured speed could not be kept");
    }
}

impl Speeds {
    /// Seconds for an update that downloads and writes this much, if both
    /// speeds that it needs have been measured.
    pub(super) fn estimate(&self, download: u64, written: u64) -> Option<u64> {
        let downloading = match download {
            0 => 0,
            bytes => bytes.div_ceil(self.download?),
        };
        let writing = match written {
            0 => 0,
            bytes => bytes.div_ceil(self.write?),
        };
        Some(downloading + writing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_estimated_from_nothing() {
        let unknown = Speeds::default();
        assert_eq!(unknown.estimate(0, 0), Some(0));
        assert_eq!(unknown.estimate(0, 1), None);
        let some = Speeds { write: Some(100), download: None };
        assert_eq!(some.estimate(0, 250), Some(3));
        assert_eq!(some.estimate(1, 250), None);
        assert_eq!(Speeds { download: Some(10), ..some }.estimate(25, 250), Some(6));
        let second = Duration::from_secs(1);
        assert_eq!(blend(None, 1000, second), Some(1000));
        assert_eq!(blend(Some(1000), 3000, second), Some(2000), "one measurement moves it part of the way");
    }
}
