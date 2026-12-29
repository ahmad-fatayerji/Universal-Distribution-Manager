//! Preview, install, recovery and following a publisher; see "Installing" in
//! `docs/ARCHITECTURE.md`.
//!
//! The lock of [`State`] is a leaf: nothing is called while it is held.

mod disk;
mod following;
mod install;
mod intent;
mod preview;
mod recovery;
mod sources;
mod speeds;
#[cfg(test)]
mod tests;

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use parking_lot::Mutex;
use udm_api::{
    ConflictChoice, InstallRequest, InterruptedUpdate, JobKind, JobOutcome, PreviewId, RecoveryAction, UpdateSource,
};
use udm_core::{BuildId, CollectionId, Error, ErrorKind, JobId, Phase, ProfileId, Result, TransactionId};

use crate::jobs::{self, JobContext, JobSpec, Step};
use crate::{Inner, items, versions};

pub(crate) use following::{follow, release_arrived};
use preview::{Computed, Prepared};
pub(crate) use recovery::{is_beyond_recovery, settle_pending};

/// Previews hold file lists and a plan, so only the newest are kept.
const MAX_PREVIEWS: usize = 8;

/// Previews waiting to be installed.
#[derive(Default)]
pub(crate) struct State {
    previews: Mutex<Previews>,
    /// Transactions that hold data in the chunk store without an intent.
    busy: Mutex<HashSet<TransactionId>>,
    /// Held while the measured speeds are read and written again. A leaf lock:
    /// only that small file is touched under it.
    speeds: Mutex<()>,
}

#[derive(Default)]
struct Previews {
    last_id: u64,
    waiting: VecDeque<Arc<Prepared>>,
}

impl State {
    /// Gives the preview its number and keeps it.
    fn keep(&self, mut prepared: Prepared) -> udm_api::UpdatePreview {
        let mut previews = self.previews.lock();
        previews.last_id += 1;
        prepared.preview.id = PreviewId(previews.last_id);
        let preview = prepared.preview.clone();
        previews.waiting.push_back(Arc::new(prepared));
        if previews.waiting.len() > MAX_PREVIEWS {
            previews.waiting.pop_front();
        }
        preview
    }

    fn number(&self) -> PreviewId {
        let mut previews = self.previews.lock();
        previews.last_id += 1;
        PreviewId(previews.last_id)
    }

    /// The preview to install. It stays when the request cannot go ahead as it
    /// is.
    fn take(&self, request: &InstallRequest) -> Result<Arc<Prepared>> {
        let mut previews = self.previews.lock();
        let at = previews.waiting.iter().position(|p| p.preview.id == request.preview).ok_or_else(|| {
            Error::new(ErrorKind::SourceChanged, "this preview is no longer current; check the update again")
        })?;
        if !previews.waiting[at].conflicts.is_empty() && request.conflicts == ConflictChoice::Stop {
            return Err(Error::new(ErrorKind::Conflict, "choose what happens to the files you changed"));
        }
        Ok(previews.waiting.remove(at).unwrap_or_else(|| unreachable!("the position was just found")))
    }

    fn of_item(&self, id: CollectionId) -> Vec<Arc<Prepared>> {
        let previews = self.previews.lock();
        previews.waiting.iter().filter(|p| p.target.collection() == Some(id)).cloned().collect()
    }

    fn drop_previews(&self, outdated: &[PreviewId]) {
        self.previews.lock().waiting.retain(|p| !outdated.contains(&p.preview.id));
    }

    /// Lists a transaction in [`transactions_in_use`] while the guard lives.
    pub(crate) fn claim(&self, transaction: TransactionId) -> Claim<'_> {
        self.busy.lock().insert(transaction);
        Claim { state: self, transaction }
    }
}

/// See [`State::claim`].
pub(crate) struct Claim<'a> {
    state: &'a State,
    transaction: TransactionId,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.state.busy.lock().remove(&self.transaction);
    }
}

/// Runs while the engine opens, before watching and networking: settles intents
/// left without an interrupted transaction. Must return quickly, so start a job
/// for whatever has to read a folder. A failure is logged and does not keep the
/// app from opening.
pub(crate) fn on_open(engine: &Arc<Inner>) -> Result<()> {
    recovery::on_open(engine)
}

/// Makes a preview and keeps it for installing.
fn make(engine: &Arc<Inner>, source: &UpdateSource, job: &JobContext) -> Result<udm_api::UpdatePreview> {
    Ok(match preview::compute(engine, source, job)? {
        Computed::Same(mut preview) => {
            preview.id = engine.update.number();
            *preview
        }
        Computed::Changes(prepared) => engine.update.keep(*prepared),
    })
}

pub(crate) fn preview(engine: &Arc<Inner>, source: UpdateSource) -> Result<JobId> {
    let spec = match &source {
        UpdateSource::Version { item, .. } | UpdateSource::Profile { item, .. } | UpdateSource::Restore { item } => {
            let item = items::find(engine, *item)?;
            JobSpec::new(JobKind::Preview, &item.collection.name).about(item.id()).folder(item.root())
        }
        UpdateSource::Patch { folder, .. } => match items::at(engine, folder)? {
            Some(item) => JobSpec::new(JobKind::Preview, &item.collection.name).about(item.id()).folder(item.root()),
            None => JobSpec::new(JobKind::Preview, folder.display().to_string()).folder(folder),
        },
    };
    let spec = spec.retry({
        let source = source.clone();
        move |engine| preview(engine, source.clone())
    });
    Ok(jobs::start(engine, spec, move |engine, job| {
        job.plan(vec![Step::one(1.0, Phase::Scanning)]);
        Ok(JobOutcome::Preview(Box::new(make(engine, &source, job)?)))
    }))
}

pub(crate) fn install(engine: &Arc<Inner>, request: InstallRequest) -> Result<JobId> {
    install::install(engine, request)
}

pub(crate) fn interrupted_updates(engine: &Arc<Inner>) -> Result<Vec<InterruptedUpdate>> {
    recovery::interrupted_updates(engine)
}

pub(crate) fn resolve_interrupted(engine: &Arc<Inner>, id: TransactionId, action: RecoveryAction) -> Result<JobId> {
    recovery::resolve(engine, id, action)
}

/// The intent of an update is the checkpoint with the transaction's id.
pub(crate) fn intent_id(transaction: TransactionId) -> JobId {
    JobId(transaction.0)
}

/// Whether an update of this item has started its transaction and is not
/// written down yet. What it was made from must stay until then.
pub(crate) fn is_unsettled(engine: &Inner, id: CollectionId) -> Result<bool> {
    Ok(intent::of_item(engine, id)?.iter().any(|pending| pending.intent.stage == intent::Stage::Applying))
}

/// The library item whose update this transaction is.
pub(crate) fn item_of(engine: &Inner, transaction: TransactionId) -> Result<Option<CollectionId>> {
    Ok(engine.db.checkpoint(intent_id(transaction))?.map(|intent| intent.collection))
}

/// Updates that are running, interrupted or can be continued, and downloads
/// kept for the next attempt. Clean-up releases what the chunk store holds for
/// any other transaction, so whatever puts data there must be found here before
/// it does: list the store's transactions first, then ask this.
pub(crate) fn transactions_in_use(engine: &Inner) -> Result<HashSet<TransactionId>> {
    let mut in_use = engine.update.busy.lock().clone();
    for collection in items::collections(engine)? {
        in_use.extend(engine.db.checkpoints(collection.id)?.iter().map(|intent| TransactionId(intent.id.0)));
    }
    in_use.extend(intent::outside(engine).iter().map(|record| record.id));
    in_use.extend(crate::keeping::copy::transactions(engine)?);
    Ok(in_use)
}

/// What updates of this item that failed or were cancelled had downloaded. It is
/// kept for a next attempt, but clean-up offers to remove it: first the
/// checkpoint [`intent_id`], then what the store holds for the transaction. An
/// update that is running looks the same, so nobody else may have the folder.
pub(crate) fn waiting_downloads(engine: &Inner, id: CollectionId) -> Result<Vec<TransactionId>> {
    let waiting = intent::of_item(engine, id)?.into_iter().filter(|old| old.intent.stage == intent::Stage::Fetching);
    Ok(waiting.map(|old| old.transaction).collect())
}

/// Leaves the record of a download that was cancelled.
#[cfg(test)]
pub(crate) fn leave_download(engine: &Inner, id: CollectionId, transaction: TransactionId, target: BuildId) {
    let intent = intent::Intent {
        stage: intent::Stage::Fetching,
        has_downloads: true,
        profile: None,
        applied: target,
        given: target,
        witnesses: Vec::new(),
        previous: None,
        keep_previous: true,
        patch: None,
        needs_patch: false,
        claims: Vec::new(),
        release: None,
        dropped: Vec::new(),
        made_folder: None,
    };
    intent::save(engine, id, transaction, target, &intent).unwrap();
}

/// What is recorded about an item's folder.
fn state_of(item: &items::ItemRecord) -> ([Option<BuildId>; 3], Option<ProfileId>, &Path) {
    let installation = &item.installation;
    let builds = [installation.base_build, installation.applied_build, installation.given_build];
    (builds, installation.active_profile, item.root())
}

/// The content or place of an item's folder changed: previews made from another
/// content are no longer valid, see `versions::measure::folder_content`. Called
/// from many places, so it must return at once and start nothing.
pub(crate) fn item_changed(engine: &Inner, id: CollectionId) {
    let previews = engine.update.of_item(id);
    if previews.is_empty() {
        return;
    }
    let now = items::lookup(engine, id).unwrap_or_default();
    let on_disk = now.as_ref().and_then(|item| versions::measure::folder_content(engine, Some(item)));
    let outdated: Vec<PreviewId> = previews
        .iter()
        .filter(|prepared| {
            prepared.target.item.as_ref().map(state_of) != now.as_ref().map(state_of) || prepared.on_disk != on_disk
        })
        .map(|prepared| prepared.preview.id)
        .collect();
    engine.update.drop_previews(&outdated);
}

/// The add-ons or profiles of an item changed, so what was previewed may not be
/// what they give now.
pub(crate) fn drop_previews(engine: &Inner, id: CollectionId) {
    let all: Vec<PreviewId> = engine.update.of_item(id).iter().map(|prepared| prepared.preview.id).collect();
    engine.update.drop_previews(&all);
}
