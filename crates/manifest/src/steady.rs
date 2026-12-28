//! Content that is certain to belong to one state of a file.
//!
//! A file is read between two looks at its [`FileStamp`], and the content counts
//! only if both are equal. That is proof as long as every write changes the
//! stamp, which needs one precaution, see [`let_clock_pass`]. Not covered are
//! programs that write through memory mappings: Windows updates the stamp only
//! once it saves such changes.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use udm_core::{OpContext, RelPath, Result};
use udm_platform::FileStamp;

use crate::read::{self, Content, Job, Outcome, Request};

/// Pauses before reading changing or locked files again.
const RETRY_PAUSES: [Duration; 3] = [Duration::from_millis(50), Duration::from_millis(200), Duration::from_millis(600)];

const TICKS_PER_SECOND: u64 = 10_000_000;

/// Stamps closer than this to the moment of reading are not remembered beyond
/// the scan: a later write within the same step of the clock would leave them
/// unchanged, and the cache would then vouch for content that is gone (the
/// "racy git" problem). Generous, because network drives have clocks of their own.
const RACY_TICKS: u64 = 2 * TICKS_PER_SECOND;

/// When a file last changed in any way. Drives without change times (FAT) leave
/// that field empty.
fn last_change(stamp: &FileStamp) -> u64 {
    if stamp.changed != 0 { stamp.changed } else { stamp.modified }
}

/// Now, in the unit of [`FileStamp`]: 100 ns ticks since 1601.
pub(crate) fn now_ticks() -> u64 {
    const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    UNIX_EPOCH_TICKS + (since.as_nanos() / 100) as u64
}

/// Whether a stamp identifies content read since `started` for good.
pub(crate) fn is_lasting(stamp: &FileStamp, started: u64) -> bool {
    last_change(stamp).saturating_add(RACY_TICKS) < started
}

/// The clock of file times moves in steps. A write in the same step as the one
/// before it leaves the times as they are, so a file written a moment ago could
/// change unnoticed while it is read. Waits until the clock has moved past the
/// latest change; every later write then shows.
fn let_clock_pass<'a>(stamps: impl Iterator<Item = &'a FileStamp>) {
    let now = now_ticks();
    // Times in the future come from another clock and say nothing about now.
    let past = stamps.filter(|stamp| last_change(stamp) <= now);
    // 16 ms on NTFS, 2 s for the modification time on FAT.
    let step = |stamp: &FileStamp| if stamp.changed != 0 { TICKS_PER_SECOND / 50 } else { 2 * TICKS_PER_SECOND };
    let ready = past.map(|stamp| last_change(stamp) + step(stamp)).max().unwrap_or(0);
    if ready > now {
        std::thread::sleep(Duration::from_nanos((ready - now) * 100));
    }
}

pub(crate) struct Steady {
    /// Position, state and content of the files that were read.
    pub read: Vec<(usize, FileStamp, Content)>,
    /// Files that kept changing or stayed in use.
    pub restless: Vec<(usize, Outcome)>,
}

/// Reads the `wanted` files, given as positions in `paths` and the states they
/// are expected in. Those that change or are in use are inspected with `restamp`
/// and read again after a pause, a few times. A file for which `restamp` returns
/// `None` is dropped.
pub(crate) fn read_until_steady(
    request: &Request,
    ctx: &OpContext,
    paths: &[&RelPath],
    mut wanted: Vec<(usize, FileStamp)>,
    restamp: impl Fn(&RelPath) -> Result<Option<FileStamp>>,
) -> Result<Steady> {
    let mut steady = Steady { read: Vec::with_capacity(wanted.len()), restless: Vec::new() };
    for pause in std::iter::once(None).chain(RETRY_PAUSES.map(Some)) {
        if let Some(pause) = pause {
            std::thread::sleep(pause);
            ctx.check()?;
            wanted.clear();
            for (index, _) in std::mem::take(&mut steady.restless) {
                wanted.extend(restamp(paths[index])?.map(|stamp| (index, stamp)));
            }
        }
        let_clock_pass(wanted.iter().map(|(_, stamp)| stamp));
        let jobs: Vec<Job> = wanted.iter().map(|&(index, stamp)| Job { path: paths[index], stamp }).collect();
        for (&(index, stamp), outcome) in wanted.iter().zip(read::read_files(request, &jobs)?) {
            match outcome {
                Outcome::Read(content) => steady.read.push((index, stamp, content)),
                other => steady.restless.push((index, other)),
            }
        }
        if steady.restless.is_empty() {
            break;
        }
    }
    Ok(steady)
}

#[cfg(test)]
mod tests {
    use udm_core::Phase;
    use udm_platform::SafeRoot;

    use super::*;
    use crate::meter::Meter;

    fn stamp(modified: u64, changed: u64) -> FileStamp {
        FileStamp { size: 1, modified, changed, volume: 1, file_id: 1 }
    }

    #[test]
    fn waits_only_for_recent_changes() {
        let waited = |stamps: &[FileStamp]| {
            let start = std::time::Instant::now();
            let_clock_pass(stamps.iter());
            start.elapsed() > Duration::from_millis(15)
        };
        let now = now_ticks();
        let hour = 3600 * TICKS_PER_SECOND;
        assert!(!waited(&[]));
        assert!(!waited(&[stamp(now, now - hour), stamp(now + hour, now + hour)]), "an odd modification time is fine");
        assert!(waited(&[stamp(now - hour, now), stamp(now + hour, now + hour)]));
    }

    #[test]
    fn a_file_written_just_now_is_read_after_the_clock_has_moved() {
        let dir = tempfile::tempdir().unwrap();
        let root = SafeRoot::open(dir.path()).unwrap();
        let path = RelPath::parse("new").unwrap();
        let ctx = OpContext::detached();
        let meter = Meter::new(&ctx, Phase::Scanning, 1, 3);
        let on_read = |job: &Job, _: &Content| {
            assert!(now_ticks() >= job.stamp.changed + TICKS_PER_SECOND / 50);
        };
        std::fs::write(dir.path().join("new"), "new").unwrap();
        let wanted = vec![(0, root.stamp(&path).unwrap())];
        let request = Request { root: &root, chunking: None, threads: 1, meter: &meter, on_read: &on_read };
        let steady = read_until_steady(&request, &ctx, &[&path], wanted, |_| panic!("nothing changed")).unwrap();
        assert_eq!(steady.read.len(), 1);
    }

    #[test]
    fn only_old_stamps_last() {
        let now = now_ticks();
        assert!(is_lasting(&stamp(now, now - 3 * TICKS_PER_SECOND), now), "the change time decides");
        assert!(!is_lasting(&stamp(5, now - TICKS_PER_SECOND), now));
        assert!(!is_lasting(&stamp(5, now + TICKS_PER_SECOND), now));
        assert!(!is_lasting(&stamp(now, 0), now), "without change times the modification time does");
    }
}
