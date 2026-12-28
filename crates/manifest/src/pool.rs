//! Spreading work over threads.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use udm_core::Result;

/// The most jobs handed to a thread at a time. Several, so that short ones do not
/// spend most of their time on taking turns.
const MAX_BATCH: usize = 32;

/// How many threads may read files below `root` at once: one on a hard disk,
/// which parallel reads would thrash, and otherwise one for each core.
pub(crate) fn threads(root: &Path) -> usize {
    match udm_platform::seek_penalty(root) {
        Some(true) => 1,
        Some(false) => std::thread::available_parallelism().map_or(4, usize::from),
        // Unknown drives, such as network shares.
        None => 4,
    }
}

/// Runs `work` for every job on up to `threads` threads and returns the results
/// in job order. The first failure stops the rest and is returned.
pub(crate) fn for_each<J: Sync, R: Send>(
    jobs: &[J],
    threads: usize,
    work: impl Fn(&J) -> Result<R> + Sync,
) -> Result<Vec<R>> {
    let mut results: Vec<Option<R>> = std::iter::repeat_with(|| None).take(jobs.len()).collect();
    let threads = threads.min(jobs.len());
    // Few jobs are often long ones, such as folders to be listed.
    let batch = (jobs.len() / (threads.max(1) * 4)).clamp(1, MAX_BATCH);
    let queue = Mutex::new(jobs.chunks(batch).zip(results.chunks_mut(batch)));
    let failed = AtomicBool::new(false);
    let run = || -> Result<()> {
        while !failed.load(Ordering::Relaxed) {
            let Some((jobs, results)) = queue.lock().next() else { break };
            for (job, result) in jobs.iter().zip(results) {
                *result = Some(work(job).inspect_err(|_| failed.store(true, Ordering::Relaxed))?);
            }
        }
        Ok(())
    };
    std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads).map(|_| scope.spawn(run)).collect();
        let own = run();
        let others = others.into_iter().map(|t| t.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
        std::iter::once(own).chain(others).collect::<Result<()>>()
    })?;
    Ok(results.into_iter().map(|r| r.expect("every job ran, or one failed")).collect())
}

#[cfg(test)]
mod tests {
    use udm_core::Error;

    use super::*;

    #[test]
    fn keeps_order_and_stops_at_a_failure() {
        let jobs: Vec<u32> = (0..1000).collect();
        let doubled = for_each(&jobs, 8, |j| Ok(j * 2)).unwrap();
        assert!(doubled.iter().copied().eq(jobs.iter().map(|j| j * 2)));
        let failed = for_each(&jobs, 8, |&j| if j == 500 { Err(Error::malformed("500")) } else { Ok(j) });
        assert_eq!(failed.unwrap_err().to_string(), "500");
        assert!(for_each(&[] as &[u32], 8, |_| Ok(())).unwrap().is_empty());
    }

    #[test]
    fn an_unknown_drive_gets_few_readers() {
        assert_eq!(threads(Path::new("no such folder")), 4);
    }
}
