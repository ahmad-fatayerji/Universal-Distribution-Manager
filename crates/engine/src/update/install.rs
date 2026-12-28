//! Carrying out a preview; see "Installing" in `docs/ARCHITECTURE.md`.
//!
//! Data is obtained first, without holding up other disk work, and the folder is
//! read again before the transaction, so that nothing is changed that the user
//! was not shown.

use std::sync::Arc;
use std::time::Instant;

use udm_api::{ConflictChoice, InstallRequest, InstallSummary, JobId, JobKind, JobOutcome, UpdateSource};
use udm_core::{
    BlobRef, BlobSource, BuildId, CollectionId, Error, ErrorKind, Manifest, RelPath, Result, TransactionId,
};
use udm_storage::{ChunkStore, Owner, chunk_set};
use udm_transactions::{Apply, ConflictPolicy, Preflight, apply, managed_base};

use super::disk::{self, History};
use super::intent::{self, Intent, Outside, Stage};
use super::preview::{self, Prepared};
use super::recovery;
use super::sources::{self, Needs, Sources, is_reachable};
use crate::items::record::{Cause, NewState, record_state};
use crate::items::{self, ItemRecord, notes};
use crate::jobs::{self, JobContext, JobSpec, Task};
use crate::sharing::{self, ServingPaused};
use crate::{Inner, keeping, now_unix};

pub(super) fn install(engine: &Arc<Inner>, request: InstallRequest) -> Result<JobId> {
    let prepared = engine.update.take(&request)?;
    let preview = &prepared.preview;
    let kind = match preview.source {
        UpdateSource::Patch { .. } => JobKind::InstallPatch,
        UpdateSource::Profile { .. } => JobKind::SwitchProfile,
        UpdateSource::Version { .. } if preview.download_bytes > 0 => JobKind::Download,
        _ => JobKind::SwitchVersion,
    };
    let mut spec = JobSpec::new(kind, &preview.item_name).folder(&prepared.target.root);
    if let Some(id) = prepared.target.collection() {
        spec = spec.about(id);
    }
    Ok(jobs::start(engine, spec, move |engine, job| run(engine, &prepared, &request, job).map(JobOutcome::Installed)))
}

fn changed() -> Error {
    Error::new(ErrorKind::SourceChanged, "the folder is no longer what was previewed; check the update again")
}

/// The item as it is now, if it is still in the state that was previewed.
fn unchanged_item(engine: &Inner, prepared: &Prepared) -> Result<Option<ItemRecord>> {
    let Some(then) = &prepared.target.item else {
        // The folder may have been added to the library meanwhile.
        return items::add::check_outside(engine, &prepared.target.root).map(|_| None);
    };
    let now = items::find(engine, then.id())?;
    items::check_usable(engine, &now)?;
    if super::state_of(&now) != super::state_of(then) {
        return Err(changed());
    }
    Ok(Some(now))
}

struct Folder {
    found: Arc<Manifest>,
    managed: Arc<Manifest>,
    room: Preflight,
}

/// Reads the folder and refuses anything that the preview did not show.
fn verify_folder(engine: &Inner, prepared: &Prepared, request: &InstallRequest, job: &JobContext) -> Result<Folder> {
    let target = &prepared.target;
    let installed = prepared.installed.as_deref();
    let found = preview::read_folder(engine, target, job)?;
    let managed = Arc::new(managed_base(&found, installed, &target.applied)?);
    if managed.build_id() != prepared.managed.build_id() {
        return Err(changed());
    }
    let room = preview::room(engine, target, installed, &managed, &prepared.plan)?;
    if room.conflicts != prepared.conflicts {
        return Err(changed());
    }
    if !room.blocked_by.is_empty() {
        let message = format!("close {} and try again", room.blocked_by.join(", "));
        return Err(Error::new(ErrorKind::FileInUse, message));
    }
    if !room.conflicts.is_empty() && request.conflicts == ConflictChoice::Stop {
        return Err(Error::new(ErrorKind::Conflict, "your changes would be overwritten"));
    }
    Ok(Folder { found, managed, room })
}

/// Judged with the user's choice about the previous version.
fn check_space(
    engine: &Inner,
    prepared: &Prepared,
    folder: &Folder,
    downloads: u64,
    keep_previous: bool,
) -> Result<()> {
    let target = &prepared.target;
    let mut history = disk::history(engine, target, &folder.managed, prepared.previous)?;
    if !keep_previous {
        history = History { previous: 0, ..history };
    }
    let needs = disk::needs(engine, target, &prepared.plan, &folder.room, downloads, &history)?;
    if needs.is_sufficient() {
        return Ok(());
    }
    let growth = u64::try_from(needs.final_change).unwrap_or(0);
    let needed = needs.peak_temporary.max(growth).saturating_add(needs.kept_history);
    Err(Error::InsufficientSpace { needed, available: needs.available })
}

/// The intent of this update. A download that was interrupted before, for the
/// same result, is continued under its transaction.
fn begin(engine: &Inner, prepared: &Prepared, keep_previous: bool, downloads: bool) -> Result<(TransactionId, Intent)> {
    let target = &prepared.target;
    let patch = match &prepared.preview.source {
        UpdateSource::Patch { file, .. } => Some(std::path::absolute(file).map_err(Error::io("could not open", file))?),
        _ => None,
    };
    let needs_patch = patch.is_some() && {
        let blocks = chunk_set(&target.applied);
        prepared.plan.needed_blobs().iter().any(|blob| !blocks.contains(&blob.hash))
    };
    let said = target.said.as_ref();
    let mut intent = Intent {
        stage: Stage::Fetching,
        has_downloads: downloads,
        profile: target.profile,
        applied: target.applied.build_id(),
        previous: prepared.previous,
        keep_previous,
        patch,
        needs_patch,
        claims: said.map(|said| said.claims.clone()).unwrap_or_default(),
        release: said.and_then(|said| said.release.clone()),
        dropped: target.dropped.clone(),
    };
    let Some(id) = target.collection() else {
        let transaction = TransactionId::new();
        if let Some(patch) = &intent.patch {
            let record = Outside {
                id: transaction,
                root: target.root.clone(),
                name: target.item_name.clone(),
                patch: patch.clone(),
                started: now_unix(),
            };
            intent::save_outside(engine, &record)?;
        }
        return Ok((transaction, intent));
    };
    let base = target.base.build_id();
    let resumed = intent::of_item(engine, id)?
        .into_iter()
        .find(|old| old.intent.stage == Stage::Fetching && old.base == base && old.intent.applied == intent.applied);
    // Also when nothing is missing any more: that is because it was downloaded.
    intent.has_downloads |= resumed.as_ref().is_some_and(|old| old.intent.has_downloads);
    let transaction = resumed.map_or_else(TransactionId::new, |old| old.transaction);
    engine.db.batch(|| {
        engine.db.put_manifest(&target.base)?;
        engine.db.put_manifest(&target.applied)?;
        intent::save(engine, id, transaction, base, &intent)
    })?;
    Ok((transaction, intent))
}

/// Downloads for other results are not going to be continued.
fn give_up_other_downloads(engine: &Inner, id: CollectionId, kept: TransactionId) {
    let others = intent::of_item(engine, id).unwrap_or_default();
    for old in others.iter().filter(|old| old.transaction != kept && old.intent.stage == Stage::Fetching) {
        intent::discard(engine, old.transaction);
    }
}

/// Leaves behind what a failed or cancelled update needs: everything if the
/// folder could not be put back, otherwise the downloaded data.
fn abandon(engine: &Inner, prepared: &Prepared, transaction: TransactionId, intent: &Intent) {
    let root = &prepared.target.root;
    // Also when that cannot be told: keeping the record is never wrong.
    let stuck = root.is_dir() && !matches!(udm_transactions::interrupted(root), Ok(None));
    match prepared.target.collection() {
        Some(id) if stuck => items::observe::job_finished(engine, Some(id)),
        Some(id) => intent::step_back(engine, id, transaction, prepared.target.base.build_id(), intent),
        None if !stuck => finish_outside(engine, transaction),
        None => {}
    }
}

/// An update of a folder outside the library has ended.
pub(super) fn finish_outside(engine: &Inner, transaction: TransactionId) {
    intent::remove_outside(engine, transaction);
    // Releases what it took from the store.
    engine.jobs.background.submit(Task::FreeSpace);
}

pub(super) fn run(
    engine: &Arc<Inner>,
    prepared: &Prepared,
    request: &InstallRequest,
    job: &JobContext,
) -> Result<InstallSummary> {
    let started = Instant::now();
    let target = &prepared.target;
    if let Some(id) = target.collection() {
        recovery::settle_pending(engine, id, job)?;
    }
    let disk = job.disk()?;
    let item = unchanged_item(engine, prepared)?;
    let folder = verify_folder(engine, prepared, request, job)?;
    let needs = Needs::of(engine, target, &folder.managed, &prepared.plan)?;
    let downloads = needs.downloads(is_reachable(&target.peers));
    let download_bytes: u64 = downloads.iter().map(|blob| u64::from(blob.len)).sum();
    check_space(engine, prepared, &folder, download_bytes, request.keep_previous)?;
    drop(disk);

    let (transaction, mut intent) = begin(engine, prepared, request.keep_previous, !downloads.is_empty())?;
    let update = Update { engine, prepared, request, job, transaction, item: item.as_ref() };
    let applied = match update.apply(folder, &needs, &downloads, &mut intent) {
        Ok(applied) => applied,
        Err(error) => {
            abandon(engine, prepared, transaction, &intent);
            return Err(error);
        }
    };
    let kept_previous = match &item {
        Some(item) => {
            let id = item.id();
            let done = Done {
                base: target.base.clone(),
                applied: target.applied.clone(),
                beside: applied.beside,
                serving: applied.serving,
            };
            // The files are in place. What goes wrong from here on is tried
            // again before anything else is done with the folder.
            write_down(engine, id, &intent, done, job).inspect_err(|_| recovery::settle_later(engine, item))?;
            let kept = settle(engine, id, transaction, &intent).unwrap_or_else(|error| {
                tracing::error!(%error, "the kept versions could not be updated");
                recovery::settle_later(engine, item);
                false
            });
            give_up_other_downloads(engine, id, transaction);
            kept
        }
        None => {
            finish_outside(engine, transaction);
            false
        }
    };
    let needed: u64 = prepared.plan.needed_blobs().iter().map(|blob| u64::from(blob.len)).sum();
    let full_size = target.applied.total_size();
    Ok(InstallSummary {
        downloaded_bytes: download_bytes,
        reused_bytes: full_size.saturating_sub(needed),
        full_size,
        seconds: started.elapsed().as_secs(),
        kept_previous,
    })
}

struct Update<'a> {
    engine: &'a Arc<Inner>,
    prepared: &'a Prepared,
    request: &'a InstallRequest,
    job: &'a JobContext,
    transaction: TransactionId,
    item: Option<&'a ItemRecord>,
}

/// The folder has the new files.
struct Applied {
    beside: Vec<RelPath>,
    serving: Option<ServingPaused>,
}

impl Update<'_> {
    /// Everything up to and including the transaction.
    fn apply(&self, mut folder: Folder, needs: &Needs, downloads: &[BlobRef], intent: &mut Intent) -> Result<Applied> {
        let Update { engine, prepared, request, job, transaction, item } = *self;
        let target = &prepared.target;
        let store = engine.store()?;
        let landing = || store.sink(Owner::Transaction(transaction));
        if !downloads.is_empty() {
            sources::download(engine, target.collection(), &target.peers, downloads, landing(), job)?;
        }
        job.checkpoint()?;
        let _disk = job.disk()?;
        // A download can take hours, in which anything may have happened.
        if !downloads.is_empty() {
            unchanged_item(engine, prepared)?;
            folder = verify_folder(engine, prepared, request, job)?;
        }
        self.claim_stored(&store)?;
        let history = match item {
            Some(item) => {
                let change = keeping::Change {
                    item,
                    transaction,
                    new_base: &target.base,
                    new_applied: &target.applied,
                    keep_previous: request.keep_previous,
                };
                keeping::history_sink(engine, &change)?
            }
            None => None,
        };
        sources::save_local_originals(needs, target, &landing(), &job.ctx)?;
        if !target.root.is_dir() {
            std::fs::create_dir_all(&target.root).map_err(Error::io("could not create folder", &target.root))?;
        }
        intent.stage = Stage::Applying;
        if let Some(item) = item {
            intent::save(engine, item.id(), transaction, target.base.build_id(), intent)?;
        }
        let serving = item.map(|item| sharing::pause_serving(engine, item.id()));
        let blobs = Sources { patch: target.patch.clone(), store };
        let update = Apply {
            id: transaction,
            root: &target.root,
            installed: prepared.installed.as_deref(),
            base: &folder.managed,
            target: &target.applied,
            plan: &prepared.plan,
            blobs: &blobs,
            history: history.as_deref(),
            conflicts: match request.conflicts {
                ConflictChoice::Stop => ConflictPolicy::Stop,
                ConflictChoice::KeepCopies => ConflictPolicy::KeepCopies,
                ConflictChoice::Overwrite => ConflictPolicy::Overwrite,
            },
        };
        let report = apply(update, &job.ctx)?;
        items::scan::remember_written(engine, &target.root, &target.applied, &report.verified);
        let installed = prepared.installed.as_deref();
        Ok(Applied { beside: notes::beside(&folder.found, installed, &target.applied, &report.kept_copies), serving })
    }

    /// What the plan takes from the store belongs to the update from here on.
    /// Until now it only belonged to a kept version or an add-on, perhaps of
    /// another item, and those can go at any time, also while an interrupted
    /// update waits to be continued.
    fn claim_stored(&self, store: &ChunkStore) -> Result<()> {
        let mut blobs = self.prepared.plan.needed_blobs();
        if let Some(patch) = &self.prepared.target.patch {
            blobs.retain(|blob| !patch.contains(blob));
        }
        if blobs.is_empty() || store.add_stored_blobs(Owner::Transaction(self.transaction), &blobs)?.is_empty() {
            return Ok(());
        }
        Err(Error::new(ErrorKind::MissingData, "some of the data is no longer there; check the update again"))
    }
}

/// What the folder of an item holds after a transaction.
pub(super) struct Done {
    pub base: Arc<Manifest>,
    pub applied: Arc<Manifest>,
    /// The user's own files in the folder.
    pub beside: Vec<RelPath>,
    /// Others get nothing from the folder until it is known what it holds.
    pub serving: Option<ServingPaused>,
}

/// Records the new state. Repeating it is harmless.
fn write_down(engine: &Arc<Inner>, id: CollectionId, intent: &Intent, done: Done, job: &JobContext) -> Result<()> {
    let Done { base, applied, beside, serving } = done;
    let cut_as = base.chunking;
    // One that was deleted all the same cannot be named, and then the files are
    // at least known to be this version with something laid over it.
    let profile = match intent.profile {
        Some(profile) => engine.db.profile(profile)?.map(|profile| profile.id),
        None => None,
    };
    let state = NewState { base, profile, applied };
    record_state(engine, id, &state, Cause::Installed { beside }, || {
        for claim in &intent.claims {
            // They came with a file. That it says too much must not keep the
            // app from knowing which version is installed.
            if let Err(error) = engine.db.record_claim(id, claim.clone()) {
                match error.kind() {
                    ErrorKind::LimitExceeded | ErrorKind::Malformed | ErrorKind::Conflict => {}
                    _ => return Err(error),
                }
            }
        }
        match profile {
            Some(profile) => engine.db.switch_off_packages(profile, &intent.dropped),
            None => Ok(()),
        }
    })?;
    drop(serving);
    if let Some(release) = &intent.release
        && let Err(error) = sharing::release_from_file(engine, id, release)
    {
        tracing::warn!(%error, "the release that came with a patch is not remembered");
    }
    let item = items::find(engine, id)?;
    // A file list cut by somebody else is stored in the item's own blocks too,
    // or the next update could reuse nothing smaller than a file.
    if cut_as != item.installation.chunking {
        let read = job.disk().and_then(|_disk| items::scan::read_folder(engine, &item, &job.ctx));
        if let Err(error) = read {
            tracing::warn!(%error, "the new version keeps the publisher's blocks until the folder is read again");
        }
    }
    Ok(())
}

/// Settles the stored blocks and only then removes the intent. Returns whether
/// the replaced version can be restored.
fn settle(engine: &Inner, id: CollectionId, transaction: TransactionId, intent: &Intent) -> Result<bool> {
    let previous: Option<BuildId> = intent.previous;
    let kept = keeping::settle(engine, id, transaction, previous, intent.keep_previous)?;
    intent::remove(engine, transaction)?;
    engine.jobs.background.submit(Task::FreeSpace);
    Ok(kept)
}

/// Both, for an update that ended without being written down.
pub(super) fn record(
    engine: &Arc<Inner>,
    id: CollectionId,
    transaction: TransactionId,
    intent: &Intent,
    done: Done,
    job: &JobContext,
) -> Result<bool> {
    write_down(engine, id, intent, done, job)?;
    settle(engine, id, transaction, intent)
}
