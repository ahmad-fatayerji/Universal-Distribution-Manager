//! Carrying out a preview; see "Installing" in `docs/ARCHITECTURE.md`.
//!
//! Data is obtained first, without holding up other disk work, and the folder is
//! read again before the transaction, so that nothing is changed that the user
//! was not shown. A failed install can be tried again: it is then previewed
//! afresh and goes on only if it would do what was shown the first time.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use udm_api::{
    ConflictChoice, InstallRequest, InstallSummary, JobId, JobKind, JobOutcome, JobUpdate, PreviewId, UpdateSource,
};
use udm_core::{
    BlobRef, BlobSource, BuildId, CollectionId, Error, ErrorKind, FilePlan, Manifest, PackageId, Phase, ProfileId,
    RelPath, Result, Segment, TransactionId,
};
use udm_storage::{ChunkStore, Owner, chunk_set};
use udm_transactions::{Apply, ConflictPolicy, Preflight, apply, managed_base};

use super::disk::{self, History};
use super::intent::{self, Intent, Outside, Stage};
use super::preview::{self, Computed, Prepared};
use super::recovery;
use super::sources::{self, Needs, Sources, is_reachable};
use super::speeds;
use crate::items::record::{Cause, NewState, record_state};
use crate::items::{self, ItemRecord, notes};
use crate::jobs::{self, JobContext, JobSpec, Step, Task};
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
    let again = Again {
        kind,
        name: preview.item_name.clone(),
        root: prepared.target.root.clone(),
        collection: prepared.target.collection(),
        update: JobUpdate {
            source: preview.source.clone(),
            to: preview.to.clone(),
            download_bytes: preview.download_bytes,
            reused_bytes: preview.reused_bytes,
            full_size: preview.full_size,
        },
        keep_previous: request.keep_previous,
        conflicts: request.conflicts,
        shown: Shown::of(&prepared),
    };
    let spec = again.spec();
    Ok(jobs::start(engine, spec, move |engine, job| run(engine, &prepared, &request, job).map(JobOutcome::Installed)))
}

/// What a preview showed an install would do.
#[derive(Clone, PartialEq)]
struct Shown {
    /// The folder's part of the update, before and after.
    managed: BuildId,
    files: BuildId,
    applied: BuildId,
    base: BuildId,
    profile: Option<ProfileId>,
    conflicts: Vec<udm_transactions::Conflict>,
    dropped: Vec<PackageId>,
}

impl Shown {
    fn of(prepared: &Prepared) -> Self {
        Self {
            managed: prepared.managed.build_id(),
            files: prepared.target.files.build_id(),
            applied: prepared.target.applied.build_id(),
            base: prepared.target.base.build_id(),
            profile: prepared.target.profile,
            conflicts: prepared.conflicts.clone(),
            dropped: prepared.target.dropped.clone(),
        }
    }
}

/// What it takes to do an install once more.
#[derive(Clone)]
struct Again {
    kind: JobKind,
    name: String,
    root: PathBuf,
    collection: Option<CollectionId>,
    update: JobUpdate,
    keep_previous: bool,
    conflicts: ConflictChoice,
    shown: Shown,
}

impl Again {
    fn spec(&self) -> JobSpec {
        let again = self.clone();
        let mut spec = JobSpec::new(self.kind, &self.name)
            .folder(&self.root)
            .installs(self.update.clone())
            .retry(move |engine| Ok(again.clone().start(engine)));
        if let Some(id) = self.collection {
            spec = spec.about(id);
        }
        spec
    }

    fn start(self, engine: &Arc<Inner>) -> JobId {
        jobs::start(engine, self.spec(), move |engine, job| {
            let prepared = match preview::compute(engine, &self.update.source, job)? {
                Computed::Changes(prepared) => prepared,
                // It was done after all, for example just before the failure.
                Computed::Same(preview) => {
                    return Ok(JobOutcome::Installed(InstallSummary {
                        reused_bytes: preview.full_size,
                        full_size: preview.full_size,
                        ..InstallSummary::default()
                    }));
                }
            };
            let more = prepared.preview.download_bytes > self.update.download_bytes;
            if more || Shown::of(&prepared) != self.shown {
                // Trying once more would compare with the same again.
                job.no_retry();
                let message = "the update would no longer do what you saw; look at it again";
                return Err(Error::new(ErrorKind::SourceChanged, message));
            }
            let request =
                InstallRequest { preview: PreviewId(0), keep_previous: self.keep_previous, conflicts: self.conflicts };
            run(engine, &prepared, &request, job).map(JobOutcome::Installed)
        })
    }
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
    if needs.is_sufficient(keep_previous) {
        return Ok(());
    }
    let growth = u64::try_from(needs.final_change).unwrap_or(0);
    let kept = if keep_previous { needs.kept_history } else { 0 };
    let needed = needs.peak_temporary.max(growth).saturating_add(kept);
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
        given: target.composed.build_id(),
        witnesses: intent::witnesses(&prepared.managed, &target.files),
        previous: prepared.previous,
        keep_previous,
        patch,
        needs_patch,
        claims: said.map(|said| said.claims.clone()).unwrap_or_default(),
        release: said.and_then(|said| said.release.clone()),
        dropped: target.dropped.clone(),
        made_folder: None,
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
        engine.db.put_manifest(&target.composed)?;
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

/// Damage in the store only shows when it is read, and an update stops at the
/// first it meets. If it met any, this reads the rest of what it needs, so that
/// the next preview names all that is gone and not one more with each attempt.
fn find_all_damage(engine: &Inner, prepared: &Prepared, job: &JobContext) {
    let patch = prepared.target.patch.as_ref();
    let from_store = |blob: &BlobRef| patch.is_none_or(|patch| !patch.contains(blob));
    let mut needed = prepared.plan.needed_blobs();
    needed.retain(from_store);
    let Ok(store) = engine.store() else { return };
    if !store.missing(needed).is_ok_and(|gone| !gone.is_empty()) {
        return;
    }
    let Ok(_disk) = job.disk() else { return };
    // By file, which is about how they lie on the disk.
    let mut read = HashSet::new();
    for file in &prepared.plan.files {
        let (segments, delta) = match file {
            FilePlan::Assemble { segments, .. } => (segments.as_slice(), None),
            FilePlan::Delta { delta, .. } => (&[][..], Some(delta)),
            FilePlan::CopyOf { .. } => continue,
        };
        let blobs = segments.iter().filter_map(|segment| match segment {
            Segment::Blob(blob) => Some(blob),
            Segment::Local { .. } => None,
        });
        for blob in blobs.chain(delta).filter(|blob| from_store(blob)) {
            if job.ctx.check().is_err() {
                return;
            }
            if read.insert(blob.hash) {
                // The store itself takes note of what is damaged.
                let _ = store.read(blob);
            }
        }
    }
}

/// Leaves behind what a failed or cancelled update needs: everything if the
/// folder could not be put back, otherwise the downloaded data.
fn abandon(engine: &Inner, prepared: &Prepared, transaction: TransactionId, intent: &Intent) {
    let root = &prepared.target.root;
    // Also when that cannot be told: keeping the record is never wrong.
    let stuck = root.is_dir() && !matches!(udm_transactions::interrupted(root), Ok(None));
    if !stuck {
        intent::remove_made(root, intent.made_folder.as_deref());
    }
    match prepared.target.collection() {
        Some(id) if stuck => items::observe::job_finished(engine, Some(id)),
        Some(id) => intent::step_back(engine, id, transaction, prepared.target.base.build_id(), intent),
        None if !stuck => finish_outside(engine, transaction, root),
        None => {}
    }
}

/// An update of a folder outside the library has ended.
pub(super) fn finish_outside(engine: &Inner, transaction: TransactionId, root: &Path) {
    intent::remove_outside(engine, transaction);
    // Nothing of this app stays in a folder that is not its own.
    if let Err(error) = udm_transactions::tidy(root) {
        tracing::warn!(%error, "the work folder of an update stays");
    }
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
    job.plan(steps(engine, &folder, download_bytes, prepared.plan.stats.staging_bytes));

    let (transaction, mut intent) = begin(engine, prepared, request.keep_previous, !downloads.is_empty())?;
    let update = Update { engine, prepared, request, job, transaction, item: item.as_ref() };
    let applied = match update.apply(folder, &needs, &downloads, &mut intent) {
        Ok(applied) => applied,
        Err(error) => {
            find_all_damage(engine, prepared, job);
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
                given: target.composed.clone(),
                beside: applied.beside,
                serving: applied.serving,
            };
            // The files are in place. What goes wrong from here on is tried
            // again before anything else is done with the folder.
            write_down(engine, id, &intent, done, job).inspect_err(|_| recovery::settle_later(engine, item))?;
            if let Some(now) = applied.now {
                items::observe::still_changed(engine, id, now)?;
            }
            let kept = settle(engine, id, transaction, &intent, &target.files).unwrap_or_else(|error| {
                tracing::error!(%error, "the kept versions could not be updated");
                recovery::settle_later(engine, item);
                false
            });
            give_up_other_downloads(engine, id, transaction);
            kept
        }
        None => {
            finish_outside(engine, transaction, &prepared.target.root);
            false
        }
    };
    let needed: u64 = prepared.plan.needed_blobs().iter().map(|blob| u64::from(blob.len)).sum();
    let full_size = prepared.preview.full_size;
    Ok(InstallSummary {
        downloaded_bytes: download_bytes,
        reused_bytes: full_size.saturating_sub(needed),
        full_size,
        seconds: started.elapsed().as_secs(),
        kept_previous,
    })
}

/// The steps of an install, weighted by the time they are likely to take: a
/// look at the folder, the download, and putting the files into place.
fn steps(engine: &Inner, folder: &Folder, download: u64, written: u64) -> Vec<Step> {
    /// Assumed until something was measured; only the proportions matter.
    const DOWNLOAD: u64 = 8 << 20;
    const WRITE: u64 = 200 << 20;
    /// A folder that was just read is mostly looked up in the cache.
    const LOOK: u64 = 4 << 30;
    let speeds = speeds::measured(engine);
    let seconds = |bytes: u64, speed: u64| bytes as f64 / speed as f64;
    let apply =
        [(Phase::Rebuilding, 0.6), (Phase::Installing, 0.1), (Phase::Verifying, 0.25), (Phase::CleaningUp, 0.05)];
    vec![
        Step::one(seconds(folder.managed.total_size(), LOOK), Phase::Scanning),
        Step::one(seconds(download, speeds.download.unwrap_or(DOWNLOAD)), Phase::Downloading),
        // Even an update that writes next to nothing takes a moment.
        Step::new(seconds(written, speeds.write.unwrap_or(WRITE)).max(0.2), &apply),
    ]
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
    /// What the folder holds, if that is not what gets recorded.
    now: Option<Manifest>,
}

impl Update<'_> {
    /// Everything up to and including the transaction.
    fn apply(&self, mut folder: Folder, needs: &Needs, downloads: &[BlobRef], intent: &mut Intent) -> Result<Applied> {
        let Update { engine, prepared, request, job, transaction, item } = *self;
        let target = &prepared.target;
        let store = engine.store()?;
        let landing = || store.sink(Owner::Transaction(transaction));
        job.step(1);
        if !downloads.is_empty() {
            let (started, pauses) = (Instant::now(), job.pause.count());
            sources::download(engine, target.collection(), &target.peers, downloads, landing(), job)?;
            // Time spent paused says nothing about the line.
            if job.pause.count() == pauses {
                let bytes = downloads.iter().map(|blob| u64::from(blob.len)).sum();
                speeds::record(engine, speeds::Kind::Download, bytes, started.elapsed());
            }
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
                    new_applied: &target.files,
                    new_gave: &target.composed,
                    keep_previous: request.keep_previous,
                };
                keeping::history_sink(engine, &change)?
            }
            None => None,
        };
        sources::save_local_originals(needs, target, &folder.managed, &landing(), &job.ctx)?;
        job.step(2);
        intent.stage = Stage::Applying;
        let create = !target.root.is_dir();
        if create {
            let missing = target.root.ancestors().take_while(|folder| !folder.exists());
            intent.made_folder = missing.last().map(Path::to_path_buf);
        }
        if let Some(item) = item {
            intent::save(engine, item.id(), transaction, target.base.build_id(), intent)?;
        }
        if create {
            std::fs::create_dir_all(&target.root).map_err(Error::io("could not create folder", &target.root))?;
        }
        let serving = item.map(|item| sharing::pause_serving(engine, item.id()));
        let blobs = Sources { patch: target.patch.clone(), store };
        let update = Apply {
            id: transaction,
            root: &target.root,
            installed: prepared.installed.as_deref(),
            base: &folder.managed,
            target: &target.files,
            plan: &prepared.plan,
            blobs: &blobs,
            history: history.as_deref(),
            conflicts: match request.conflicts {
                ConflictChoice::Stop => ConflictPolicy::Stop,
                ConflictChoice::KeepCopies => ConflictPolicy::KeepCopies,
                ConflictChoice::Overwrite => ConflictPolicy::Overwrite,
            },
        };
        let writing = Instant::now();
        let report = apply(update, &job.ctx)?;
        speeds::record(engine, speeds::Kind::Write, prepared.plan.stats.staging_bytes, writing.elapsed());
        items::scan::remember_written(engine, &target.root, &target.files, &report.verified);
        let installed = prepared.installed.as_deref();
        let beside = notes::beside(&folder.found, installed, &target.applied, &report.kept_copies);
        let differs = target.files.build_id() != target.applied.build_id();
        let now = differs.then(|| after(&folder, &target.files)).transpose()?;
        Ok(Applied { beside, serving, now })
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

/// The folder as a transaction leaves it: what the update is not responsible
/// for as it was found, and the rest as written.
fn after(folder: &Folder, written: &Manifest) -> Result<Manifest> {
    let others = folder.found.files.iter().filter(|file| folder.managed.file(&file.path).is_none());
    let mut files: Vec<_> = others.chain(&written.files).cloned().collect();
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Manifest::new(written.chunking, files, written.empty_dirs.clone())
}

/// What the folder of an item holds after a transaction.
pub(super) struct Done {
    pub base: Arc<Manifest>,
    pub applied: Arc<Manifest>,
    pub given: Arc<Manifest>,
    /// The user's own files in the folder.
    pub beside: Vec<RelPath>,
    /// Others get nothing from the folder until it is known what it holds.
    pub serving: Option<ServingPaused>,
}

/// Records the new state. Repeating it is harmless.
fn write_down(engine: &Arc<Inner>, id: CollectionId, intent: &Intent, done: Done, job: &JobContext) -> Result<()> {
    let Done { base, applied, given, beside, serving } = done;
    let cut_as = base.chunking;
    // One that was deleted all the same cannot be named, and then the files are
    // at least known to be this version with something laid over it.
    let profile = match intent.profile {
        Some(profile) => engine.db.profile(profile)?.map(|profile| profile.id),
        None => None,
    };
    let state = NewState { base, profile, applied, given };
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

/// Settles the stored blocks and only then removes the intent. `folder` is what
/// the files are now. Returns whether the replaced version can be restored.
fn settle(
    engine: &Inner,
    id: CollectionId,
    transaction: TransactionId,
    intent: &Intent,
    folder: &Manifest,
) -> Result<bool> {
    let previous: Option<BuildId> = intent.previous;
    let kept = keeping::settle(engine, id, transaction, previous, intent.keep_previous, folder)?;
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
    folder: &Manifest,
    job: &JobContext,
) -> Result<bool> {
    write_down(engine, id, intent, done, job)?;
    settle(engine, id, transaction, intent, folder)
}
