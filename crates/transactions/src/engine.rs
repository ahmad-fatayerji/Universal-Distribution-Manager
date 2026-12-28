//! The public operations.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use udm_core::path::WORK_DIR;
use udm_core::{
    BlobSink, BlobSource, BuildId, Error, ErrorKind, Manifest, OpContext, Phase, Progress, RelPath, Result,
    TransactionId, UpdatePlan,
};
use udm_platform::{FileStamp, SafeRoot};

use crate::analyze::{Analysis, ConflictPolicy, analyze, space_needed};
use crate::env::{Drive, Env};
use crate::fsutil::entry;
use crate::fsutil::exists;
use crate::install::Install;
use crate::journal::{Park, Record, State, Transaction, WorkDir};
use crate::stage::{Proofs, Staging};

/// One update of one folder.
pub struct Apply<'a> {
    pub id: TransactionId,
    pub root: &'a Path,
    /// The version recorded at the last update, to detect the user's changes.
    pub installed: Option<&'a Manifest>,
    /// What is on disk now; see [`crate::managed_base`].
    pub base: &'a Manifest,
    pub target: &'a Manifest,
    /// Made from `base` and `target`.
    pub plan: &'a UpdatePlan,
    pub blobs: &'a dyn BlobSource,
    /// Receives the data needed to return to `base`.
    pub history: Option<&'a dyn BlobSink>,
    pub conflicts: ConflictPolicy,
}

/// What a completed update did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub id: Option<TransactionId>,
    /// Files rebuilt and put in place.
    pub files_written: u64,
    pub bytes_written: u64,
    /// Files renamed to a new path without rewriting them.
    pub files_moved: u64,
    pub files_removed: u64,
    /// The user's files that were kept beside the new ones.
    pub kept_copies: Vec<RelPath>,
    /// Files written, each in the state in which it was read again in its place
    /// and found correct. As long as a file has that stamp it has the content of
    /// the target, so a scan need not read it once more. Empty where file times
    /// are too coarse to say so.
    pub verified: Vec<(RelPath, FileStamp)>,
}

/// An update that did not finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interrupted {
    pub id: TransactionId,
    pub stage: InterruptedStage,
    pub target: BuildId,
    /// Files the update changes, adds or removes.
    pub files: u64,
    /// Whether [`resume`] needs a history store.
    pub needs_history: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterruptedStage {
    /// The folder is unchanged.
    Preparing,
    /// Some files are old and some new.
    Installing,
}

/// Makes the folder match `request.target`.
///
/// On any error, including cancellation, the folder is left as it was. Only if
/// it cannot be put back (a file is held open) does the journal stay, so that
/// [`interrupted`] reports it.
pub fn apply(request: Apply, ctx: &OpContext) -> Result<ApplyReport> {
    apply_in(request, &Env::real(), ctx)
}

/// The unfinished update of this folder, if any.
pub fn interrupted(root: &Path) -> Result<Option<Interrupted>> {
    if !WorkDir::has_transactions(root)? {
        return Ok(None);
    }
    let work = WorkDir::lock(root)?;
    let Some(transaction) = work.pending()? else { return Ok(None) };
    let record = transaction.record()?;
    let stage = match transaction.state()? {
        State::Staging => InterruptedStage::Preparing,
        _ => InterruptedStage::Installing,
    };
    let removed = report_of(&record).files_removed;
    Ok(Some(Interrupted {
        id: record.id,
        stage,
        target: record.target,
        files: record.jobs.len() as u64 + removed,
        needs_history: record.keeps_history,
    }))
}

/// Finishes an interrupted update. Does nothing if there is none.
pub fn resume(
    root: &Path,
    blobs: &dyn BlobSource,
    history: Option<&dyn BlobSink>,
    ctx: &OpContext,
) -> Result<ApplyReport> {
    resume_in(root, blobs, history, &Env::real(), ctx)
}

/// Undoes an interrupted update. Does nothing if there is none. It cannot be
/// cancelled once files are moving back.
pub fn restore(root: &Path, ctx: &OpContext) -> Result<()> {
    restore_in(root, &Env::real(), ctx)
}

/// Removes the work folder if nothing in it is of use any more, so that an
/// update that failed leaves no trace in a folder that it was the first to touch.
///
/// Somebody may start to work on the folder at any moment: the transactions go
/// while the lock is held, the lock only if nobody has taken it by then, and a
/// folder only if it is empty.
pub fn tidy(root: &Path) -> Result<()> {
    let folder = root.join(WORK_DIR);
    if !exists(&folder)? {
        return Ok(());
    }
    let work = WorkDir::lock(root)?;
    if work.pending()?.is_some() {
        return Ok(());
    }
    // Whatever is not empty stays; then there is something in it after all.
    let _ = fs::remove_dir(folder.join("tx"));
    drop(work);
    // Refused while somebody holds it, which ours shares with nobody.
    let _ = fs::remove_file(folder.join("lock"));
    let _ = fs::remove_dir(folder);
    Ok(())
}

fn report_of(record: &Record) -> ApplyReport {
    let written = record.jobs.iter().filter(|j| j.moved.is_none());
    let rebuilt: HashSet<String> = record.jobs.iter().map(|j| j.plan.path().collision_key()).collect();
    let displaced: HashMap<&RelPath, &RelPath> = record.displaced_dirs.iter().map(|(dir, copy)| (dir, copy)).collect();
    ApplyReport {
        id: Some(record.id),
        files_written: written.clone().count() as u64,
        bytes_written: written.map(|j| j.size).sum(),
        files_moved: record.jobs.iter().filter(|j| j.moved.is_some()).count() as u64,
        files_removed: record
            .originals
            .iter()
            .filter(|o| !matches!(o.park, Park::Staged(_)) && !rebuilt.contains(&o.path.collision_key()))
            .count() as u64,
        kept_copies: record
            .originals
            .iter()
            .filter_map(|o| match &o.park {
                Park::Copy(copy) => Some(final_place(copy, &displaced)),
                _ => None,
            })
            .chain(record.displaced_dirs.iter().map(|(_, copy)| copy.clone()))
            .collect(),
        verified: Vec::new(),
    }
}

/// Where a copy ends up if the folder it was made in was moved as a whole.
fn final_place(copy: &RelPath, displaced: &HashMap<&RelPath, &RelPath>) -> RelPath {
    copy.ancestors()
        .find_map(|dir| {
            let inner = copy.as_str().strip_prefix(dir.as_str())?.strip_prefix('/')?;
            displaced.get(&dir)?.join(inner).ok()
        })
        .unwrap_or_else(|| copy.clone())
}

fn conflict_error(analysis: &Analysis) -> Error {
    let names: Vec<&str> = analysis.conflicts.iter().take(3).map(|c| c.path.as_str()).collect();
    let more = analysis.conflicts.len().saturating_sub(names.len());
    let rest = if more == 0 { String::new() } else { format!(" and {more} more") };
    Error::new(ErrorKind::Conflict, format!("your changes would be overwritten: {}{rest}", names.join(", ")))
}

pub(crate) fn apply_in(request: Apply, env: &Env, ctx: &OpContext) -> Result<ApplyReport> {
    let Apply { id, root, installed, base, target, plan, blobs, history, conflicts } = request;
    plan.validate(base, target)?;
    let safe = SafeRoot::open(root)?;
    let work = WorkDir::lock(root)?;
    if work.pending()?.is_some() {
        return Err(Error::new(ErrorKind::RecoveryRequired, "an interrupted update must be finished or undone first"));
    }
    ctx.check()?;
    let drive = env.drive(root);
    let analysis = analyze(&safe, installed, base, target, plan, conflicts, history.is_some(), drive.threads)?;
    if conflicts == ConflictPolicy::Stop && !analysis.conflicts.is_empty() {
        return Err(conflict_error(&analysis));
    }
    if analysis.is_empty() {
        return Ok(ApplyReport { id: Some(id), ..ApplyReport::default() });
    }
    check_space(root, space_needed(analysis.staging_bytes(), analysis.jobs.len()), env)?;
    blobs.prepare(&plan.needed_blobs(), ctx)?;

    let record = Record {
        id,
        target: plan.target,
        keeps_history: history.is_some(),
        originals: analysis.originals,
        jobs: analysis.jobs,
        displaced_dirs: analysis.displaced_dirs,
        remove_dirs: analysis.remove_dirs,
        create_dirs: analysis.create_dirs,
        sources: analysis.sources,
    };
    let transaction = match work.create(&record, env) {
        Ok(transaction) => transaction,
        Err(error) => {
            if !env.dead() {
                log_failure(work.discard(&work.transaction(id), env, drive.threads));
            }
            return Err(error);
        }
    };
    let proofs = Proofs::new(&record);
    let run = Run { root: &safe, transaction: &transaction, record: &record, env, drive };
    if let Err(error) = run.stage(blobs, history, &proofs, ctx) {
        if !env.dead() {
            log_failure(work.discard(&transaction, env, drive.threads));
        }
        return Err(error);
    }
    run.commit(&work, State::Staging, Some(&proofs), ctx)
}

fn check_space(root: &Path, needed: u64, env: &Env) -> Result<()> {
    let available = (env.free_space)(root)?;
    if available < needed { Err(Error::InsufficientSpace { needed, available }) } else { Ok(()) }
}

pub(crate) fn resume_in(
    root: &Path,
    blobs: &dyn BlobSource,
    history: Option<&dyn BlobSink>,
    env: &Env,
    ctx: &OpContext,
) -> Result<ApplyReport> {
    if !WorkDir::has_transactions(root)? {
        return Ok(ApplyReport::default());
    }
    let safe = SafeRoot::open(root)?;
    let work = WorkDir::lock(root)?;
    let Some(transaction) = work.pending()? else { return Ok(ApplyReport::default()) };
    let record = transaction.record()?;
    let run = Run { root: &safe, transaction: &transaction, record: &record, env, drive: env.drive(root) };
    let state = transaction.state()?;
    if state == State::Staging {
        if record.keeps_history && history.is_none() {
            return Err(Error::new(ErrorKind::MissingData, "the store for older versions is needed to finish"));
        }
        // A failure while staging keeps the journal: the user can retry or undo.
        let proofs = Proofs::new(&record);
        run.finish_staging(root, blobs, history.filter(|_| record.keeps_history), &proofs, ctx)?;
        return run.commit(&work, state, Some(&proofs), ctx);
    }
    if state == State::MovingOut {
        // Before anything has been placed, every rebuilt file must be there.
        for (index, job) in record.jobs.iter().enumerate() {
            if job.moved.is_none() && entry(&transaction.staged(index))?.is_none() {
                return Err(Error::new(
                    ErrorKind::MissingData,
                    "rebuilt files are missing; undo the update and start it again",
                ));
            }
        }
    }
    run.commit(&work, state, None, ctx)
}

fn needed_blobs(plan: &udm_core::FilePlan) -> Vec<udm_core::BlobRef> {
    match plan {
        udm_core::FilePlan::Assemble { segments, .. } => segments
            .iter()
            .filter_map(|s| match s {
                udm_core::Segment::Blob(blob) => Some(*blob),
                udm_core::Segment::Local { .. } => None,
            })
            .collect(),
        udm_core::FilePlan::Delta { delta, .. } => vec![*delta],
        udm_core::FilePlan::CopyOf { .. } => Vec::new(),
    }
}

pub(crate) fn restore_in(root: &Path, env: &Env, ctx: &OpContext) -> Result<()> {
    if !WorkDir::has_transactions(root)? {
        return Ok(());
    }
    let safe = SafeRoot::open(root)?;
    let work = WorkDir::lock(root)?;
    let Some(transaction) = work.pending()? else { return Ok(()) };
    ctx.check()?;
    let (state, drive) = (transaction.state()?, env.drive(root));
    if state != State::Staging {
        let record = transaction.record()?;
        Install::new(&safe, &transaction, &record, env, drive, None).backward(state)?;
    }
    work.discard(&transaction, env, drive.threads)
}

fn log_failure(result: Result<()>) {
    if let Err(error) = result {
        tracing::warn!("could not clean up after a failed update: {error}");
    }
}

struct Run<'a> {
    root: &'a SafeRoot,
    transaction: &'a Transaction,
    record: &'a Record<'a>,
    env: &'a Env,
    drive: Drive,
}

impl<'a> Run<'a> {
    fn install(&self, proofs: Option<&'a Proofs>) -> Install<'a> {
        Install::new(self.root, self.transaction, self.record, self.env, self.drive, proofs)
    }

    fn staging(&self, blobs: &'a dyn BlobSource, history: Option<&'a dyn BlobSink>, ctx: &'a OpContext) -> Staging<'a> {
        let Self { root, transaction, record, env, drive } = *self;
        Staging { root, transaction, record, blobs, history, env, drive, ctx }
    }

    /// Rebuilds everything that `proofs` does not list yet, makes kept data
    /// durable and has a last look at the originals.
    fn stage(
        &self,
        blobs: &'a dyn BlobSource,
        history: Option<&'a dyn BlobSink>,
        proofs: &'a Proofs,
        ctx: &'a OpContext,
    ) -> Result<()> {
        self.staging(blobs, history, ctx).run(proofs)?;
        if let Some(history) = history {
            ctx.report(Progress::new(Phase::KeepingHistory));
            self.env.step()?;
            history.flush()?;
        }
        self.install(Some(proofs)).check_unchanged()?;
        ctx.check()
    }

    /// [`Self::stage`] after an interruption: asks only for what is missing.
    fn finish_staging(
        &self,
        root: &Path,
        blobs: &'a dyn BlobSource,
        history: Option<&'a dyn BlobSink>,
        proofs: &'a Proofs,
        ctx: &'a OpContext,
    ) -> Result<()> {
        self.transaction.make_folders(self.record)?;
        self.staging(blobs, history, ctx).recover(proofs)?;
        let open = || {
            let jobs = self.record.jobs.iter().enumerate();
            jobs.filter(|(index, job)| job.moved.is_none() && proofs.staged(*index).is_none()).map(|(_, job)| job)
        };
        check_space(root, space_needed(open().map(|job| job.size).sum(), open().count()), self.env)?;
        let mut needed: Vec<_> = open().flat_map(|job| needed_blobs(&job.plan)).collect();
        needed.sort_unstable();
        needed.dedup();
        blobs.prepare(&needed, ctx)?;
        self.stage(blobs, history, proofs, ctx)
    }

    /// Installs, verifies and cleans up, rolling back if that fails.
    fn commit(&self, work: &WorkDir, state: State, proofs: Option<&'a Proofs>, ctx: &OpContext) -> Result<ApplyReport> {
        let install = self.install(proofs);
        let discard = || work.discard(self.transaction, self.env, self.drive.threads);
        let mut verified = Vec::new();
        if let Err(error) = install.forward(state, ctx).map(|files| verified = files) {
            if self.env.dead() {
                return Err(error);
            }
            match self.transaction.state() {
                // Only the flush of the last mark failed. The new state is
                // verified, so taking it back would gain nothing.
                Ok(State::Committed) => {}
                Ok(reached) => {
                    log_failure(install.backward(reached).and_then(|()| discard()));
                    return Err(error);
                }
                Err(unknown) => {
                    log_failure(Err(unknown));
                    return Err(error);
                }
            }
        }
        ctx.report(Progress::new(Phase::CleaningUp));
        // The update is complete; whatever is left over is removed next time.
        log_failure(discard());
        if self.env.dead() {
            return Err(Error::internal("simulated crash"));
        }
        Ok(ApplyReport { verified, ..report_of(self.record) })
    }
}
