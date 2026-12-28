//! The process dies, or a write fails, at every numbered step in turn.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use udm_core::testkit::TEST_CHUNKING;
use udm_core::{BlobSink, BlobSource, ContentHash, MemoryBlobs, OpContext};

use super::{Case, Version, faulty, plan, rich_case, unlock};
use crate::engine::{apply_in, restore_in, resume_in};
use crate::env::Env;
use crate::interrupted;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recovery {
    Resume,
    Restore,
}

const BOTH: [Recovery; 2] = [Recovery::Resume, Recovery::Restore];

/// Runs one recovery and says whether it got through.
fn recover(case: &Case, root: &Path, how: Recovery, env: &Env) -> bool {
    let ctx = OpContext::detached();
    let history = MemoryBlobs::new();
    let result = match how {
        Recovery::Resume => resume_in(root, &case.blobs, Some(&history), env, &ctx).map(drop),
        Recovery::Restore => restore_in(root, env, &ctx),
    };
    match result {
        Ok(()) => true,
        Err(error) => {
            assert!(env.dead(), "{how:?} failed without a crash: {error}");
            false
        }
    }
}

/// After recovery the folder is wholly one version. With a journal present the
/// chosen recovery decides which; without one it was never changed or the
/// update had completed.
fn finish(case: &Case, root: &Path, how: Recovery, context: &str) {
    let pending = interrupted(root).unwrap().is_some();
    assert!(recover(case, root, how, &Env::real()));
    assert!(interrupted(root).unwrap().is_none(), "{context}");
    if pending {
        match how {
            Recovery::Resume => case.assert_new(root, context),
            Recovery::Restore => case.assert_old(root, context),
        }
    } else {
        let now = Version::read(root);
        assert!(
            now == case.old.with(&case.untracked) || now == case.new.with(&case.untracked),
            "neither version: {context}"
        );
    }
    // Recovering again changes nothing.
    let settled = Version::read(root);
    assert!(recover(case, root, how, &Env::real()));
    assert_eq!(Version::read(root), settled, "{context}");
}

/// Applies with a simulated death at `step`. `None` once the update has fewer
/// steps than that.
fn crashed_at(case: &Case, step: u64) -> Option<tempfile::TempDir> {
    let dir = case.folder();
    let (env, _) = faulty(None, Some(step));
    let history = MemoryBlobs::new();
    let result = apply_in(case.request(dir.path(), Some(&history)), &env, &OpContext::detached());
    if env.dead() {
        assert!(result.is_err());
        return Some(dir);
    }
    result.unwrap();
    case.assert_new(dir.path(), "the run without a crash");
    unlock(dir.path());
    None
}

/// Runs `scenario` for steps `0, stride, 2 * stride, ...` until it says there
/// are no more, on several threads: each works in folders of its own. Returns
/// the number of steps that existed.
fn for_each_step(stride: u64, scenario: impl Fn(&Case, u64) -> bool + Sync) -> u64 {
    let next = AtomicU64::new(0);
    let done = AtomicU64::new(0);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let case = rich_case();
                while scenario(&case, next.fetch_add(stride, Ordering::SeqCst)) {
                    done.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
    });
    done.into_inner()
}

#[test]
fn every_crash_point_can_be_resumed_or_restored() {
    let stages = Mutex::new(HashSet::new());
    let steps = for_each_step(1, |case, step| {
        let Some(dir) = crashed_at(case, step) else { return false };
        stages.lock().unwrap().insert(interrupted(dir.path()).unwrap().map(|i| i.stage as u8));
        unlock(dir.path());
        for how in BOTH {
            let dir = crashed_at(case, step).unwrap();
            finish(case, dir.path(), how, &format!("crash at {step}, then {how:?}"));
            unlock(dir.path());
        }
        true
    });
    assert!(steps > 60, "only {steps} steps were exercised");
    assert_eq!(stages.into_inner().unwrap().len(), 3, "no journal, preparing and installing must all occur");
}

/// A second death during recovery, then either recovery again.
fn double_crashes(first_stride: u64, second_stride: u64) {
    for_each_step(first_stride, |case, step| {
        let Some(dir) = crashed_at(case, step) else { return false };
        unlock(dir.path());
        for first in BOTH {
            let mut second = step % second_stride;
            loop {
                let dir = crashed_at(case, step).unwrap();
                let (env, _) = faulty(None, Some(second));
                let through = recover(case, dir.path(), first, &env);
                if !through {
                    // Alternate, so that each recovery also follows the other.
                    let then = BOTH[(second / second_stride % 2) as usize];
                    let context = format!("crash at {step}, {first:?} crashed at {second}, then {then:?}");
                    finish(case, dir.path(), then, &context);
                }
                unlock(dir.path());
                if through {
                    break;
                }
                second += second_stride;
            }
        }
        true
    });
}

#[test]
fn a_crash_during_recovery_also_recovers() {
    double_crashes(13, 17);
}

#[test]
#[ignore = "every pair of crash points; takes several minutes"]
fn every_pair_of_crash_points_recovers() {
    double_crashes(1, 1);
}

#[test]
fn every_write_failure_leaves_one_version_without_a_journal() {
    let steps = for_each_step(1, |case, step| {
        let dir = case.folder();
        let (env, fault) = faulty(Some(step), None);
        let history = MemoryBlobs::new();
        let result = apply_in(case.request(dir.path(), Some(&history)), &env, &OpContext::detached());
        assert!(interrupted(dir.path()).unwrap().is_none(), "step {step}");
        match result {
            Ok(_) => case.assert_new(dir.path(), &format!("failure at {step}")),
            Err(_) => case.assert_old(dir.path(), &format!("failure at {step}")),
        }
        unlock(dir.path());
        fault.steps() > step
    });
    assert!(steps > 60, "only {steps} steps were exercised");
}

#[test]
fn a_crash_during_rollback_recovers() {
    let case = rich_case();
    let (env, fault) = faulty(None, None);
    let dir = case.folder();
    apply_in(case.request(dir.path(), None), &env, &OpContext::detached()).unwrap();
    unlock(dir.path());
    let total = fault.steps();
    // Fail late, while files are moving, then die while taking it back.
    for failure in [total - 4, total * 2 / 3] {
        for_each_step(3, |case, step| {
            let crash = failure + 1 + step;
            let dir = case.folder();
            let (env, _) = faulty(Some(failure), Some(crash));
            let result = apply_in(case.request(dir.path(), None), &env, &OpContext::detached());
            assert!(result.is_err());
            if !env.dead() {
                case.assert_old(dir.path(), "rollback completed");
                unlock(dir.path());
                return false;
            }
            let how = BOTH[(step / 3 % 2) as usize];
            finish(case, dir.path(), how, &format!("failure at {failure}, crash at {crash}, then {how:?}"));
            unlock(dir.path());
            true
        });
    }
}

/// With several threads a step is not the same one in every run, but whatever
/// had been done by then, both recoveries work.
#[test]
fn a_crash_while_several_threads_work_recovers() {
    for_each_step(5, |case, step| {
        for how in BOTH {
            let dir = case.folder();
            let (env, _) = faulty(None, Some(step));
            let env = Env { workers: Some(4), ..env };
            let result = apply_in(case.request(dir.path(), None), &env, &OpContext::detached());
            if !env.dead() {
                result.unwrap();
                case.assert_new(dir.path(), "applied");
                unlock(dir.path());
                return false;
            }
            let (env, _) = faulty(None, Some(step % 23));
            let env = Env { workers: Some(4), ..env };
            recover(case, dir.path(), how, &env);
            finish(case, dir.path(), how, &format!("crash at {step}, then {how:?}"));
            unlock(dir.path());
        }
        true
    });
}

#[test]
fn history_is_enough_to_return_to_the_old_version() {
    let case = rich_case();
    let dir = case.folder();
    let history = MemoryBlobs::new();
    crate::apply(case.request(dir.path(), Some(&history)), &OpContext::detached()).unwrap();

    // Only what history kept and what the new version holds may be used.
    let back = plan(&case.target, &case.base);
    let needed = back.needed_blobs();
    assert!(!needed.is_empty());
    for blob in &needed {
        assert!(history.contains(blob), "{blob:?} was lost");
    }
    // Data still present in the new version was not stored twice.
    let kept: std::collections::HashSet<ContentHash> =
        case.target.files.iter().flat_map(|f| &f.chunks).map(|c| c.hash).collect();
    let new_blobs = case.new.tree.blobs(TEST_CHUNKING);
    for file in &case.base.files {
        for chunk in &file.chunks {
            let blob = udm_core::BlobRef { hash: chunk.hash, len: chunk.len };
            assert_eq!(history.contains(&blob), !kept.contains(&chunk.hash), "{}", file.path);
            assert!(history.contains(&blob) || new_blobs.contains(&blob));
        }
    }

    let reverse = Case::new(case.new.clone(), case.old.clone(), case.untracked.clone());
    let request = crate::Apply { blobs: &history, ..reverse.request(dir.path(), None) };
    crate::apply(request, &OpContext::detached()).unwrap();
    reverse.assert_new(dir.path(), "returned from history");
    unlock(dir.path());
}

#[test]
fn a_resumed_update_still_captures_history() {
    let case = rich_case();
    let dir = case.folder();
    let history = MemoryBlobs::new();
    // Die part way through staging.
    let (env, _) = faulty(None, Some(20));
    apply_in(case.request(dir.path(), Some(&history)), &env, &OpContext::detached()).unwrap_err();
    let pending = interrupted(dir.path()).unwrap().unwrap();
    assert!(pending.needs_history);
    let ctx = OpContext::detached();
    let error = crate::resume(dir.path(), &case.blobs, None, &ctx).unwrap_err();
    assert_eq!(error.kind(), udm_core::ErrorKind::MissingData);

    let history = MemoryBlobs::new();
    crate::resume(dir.path(), &case.blobs, Some(&history as &dyn BlobSink), &ctx).unwrap();
    case.assert_new(dir.path(), "resumed");
    for blob in plan(&case.target, &case.base).needed_blobs() {
        assert!(history.contains(&blob));
    }
    unlock(dir.path());
}
