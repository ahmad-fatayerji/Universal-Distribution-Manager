//! Reading folders: recording what they hold, checking them byte by byte and
//! telling what is left out.

use std::path::Path;
use std::sync::Arc;

use udm_api::{CheckReport, FileScope, JobId, JobKind, JobOutcome};
use udm_core::scope::{ScopeMatcher, TrackedScope};
use udm_core::{
    BuildId, ChunkingParams, CollectionId, Error, ErrorKind, Manifest, OpContext, Phase, RelPath, Result, VersionClaim,
};
use udm_integrations::{DetectRequest, detect, steam};
use udm_manifest::{CacheEntry, ScanCache, ScanOptions};
use udm_platform::FileStamp;
use udm_storage::VersionEvent;

use super::memory::OnDisk;
use super::record::{Cause, NewState, base_from_scan, record_state, still_given};
use super::{ItemRecord, applied, base, check_usable, find, notes, observe, paths};
use crate::jobs::{self, JobContext, JobSpec, Step};
use crate::{Inner, keeping, now_unix, sharing, update};

/// Any folder as it is now, reading only files that changed since it was last
/// read. Records nothing. The caller has the folder to itself.
pub(crate) fn read(
    engine: &Inner,
    root: &Path,
    scope: &ScopeMatcher,
    chunking: ChunkingParams,
    ctx: &OpContext,
) -> Result<Arc<Manifest>> {
    let cache = engine.cache.as_ref().map(|cache| cache as &dyn ScanCache);
    let found = udm_manifest::scan(root, &ScanOptions { scope, chunking, cache }, ctx)?;
    Ok(Arc::new(found.manifest))
}

/// The same for an item, and notes whether its folder still holds what was
/// installed.
pub(crate) fn read_folder(engine: &Inner, item: &ItemRecord, ctx: &OpContext) -> Result<Arc<Manifest>> {
    let chunking = item.installation.chunking;
    let found = read(engine, item.root(), &super::scope(engine, item)?, chunking, ctx)?;
    note_found(engine, item, &found)?;
    Ok(found)
}

/// Notes whether a folder that was just read still holds what was installed.
pub(super) fn note_found(engine: &Inner, item: &ItemRecord, found: &Arc<Manifest>) -> Result<()> {
    // Before the list is remembered: `note` looks at the one it would replace.
    observe::note(engine, item, found)?;
    engine.items.manifests.lock().put(found.build_id(), item.installation.chunking, found.clone());
    Ok(())
}

/// Spares the next scan from reading files again that an update has just
/// `written` and read back.
pub(crate) fn remember_written(engine: &Inner, root: &Path, content: &Manifest, written: &[(RelPath, FileStamp)]) {
    /// Blocks listed at a time, about 4 MB of them.
    const BATCH: usize = 100_000;
    let Some(cache) = engine.cache.as_ref() else { return };
    let mut files = written.iter().filter_map(|(path, stamp)| Some((content.file(path)?, stamp))).peekable();
    while files.peek().is_some() {
        let mut blocks = 0;
        let batch = std::iter::from_fn(|| {
            let (file, stamp) = files.next_if(|_| blocks < BATCH)?;
            // A file without blocks takes some room as well.
            blocks += file.chunks.len() + 1;
            Some(CacheEntry { path: file.path.clone(), stamp: *stamp, hash: file.hash, chunks: file.chunks.clone() })
        });
        if let Err(error) = cache.store(root, content.chunking, &batch.collect::<Vec<_>>()) {
            tracing::warn!(%error, "the scan cache could not be updated");
            return;
        }
    }
}

pub(super) fn check_present(item: &ItemRecord) -> Result<()> {
    if item.is_present() {
        return Ok(());
    }
    Err(Error::new(ErrorKind::NotFound, format!("{} is not there any more", item.path().display())))
}

/// Queues a job that records the folder's content as its version.
pub(crate) fn start(engine: &Arc<Inner>, item: &ItemRecord) -> JobId {
    let id = item.id();
    let spec = JobSpec::new(JobKind::Scan, &item.collection.name).about(id).folder(item.root());
    let spec = spec.retry(move |engine| scan(engine, id));
    jobs::start(engine, spec, move |engine, job| {
        job.plan(vec![Step::one(1.0, Phase::Scanning)]);
        update::settle_pending(engine, id, job)?;
        let Recorded { changed, build } = record(engine, id, job)?;
        Ok(JobOutcome::Scanned { changed, build })
    })
}

pub(crate) fn scan(engine: &Arc<Inner>, id: CollectionId) -> Result<JobId> {
    Ok(start(engine, &find(engine, id)?))
}

/// What the folder holds, as a version.
pub(crate) struct Recorded {
    /// It was another version before.
    pub changed: bool,
    pub build: BuildId,
}

/// Scans the item's folder and records what is there as its version. For jobs
/// that have the folder; takes a disk permit itself.
pub(crate) fn record(engine: &Inner, id: CollectionId, job: &JobContext) -> Result<Recorded> {
    let item = find(engine, id)?;
    record_within(engine, &item, &super::scope(engine, &item)?, job, || Ok(()))
}

/// Records the files that `scope` tracks. `in_batch` is saved together with the
/// version.
fn record_within(
    engine: &Inner,
    item: &ItemRecord,
    scope: &ScopeMatcher,
    job: &JobContext,
    in_batch: impl FnOnce() -> Result<()>,
) -> Result<Recorded> {
    check_usable(engine, item)?;
    check_present(item)?;
    let disk = job.disk()?;
    let id = item.id();
    let installation = &item.installation;
    let profile = installation.active_profile;
    let found = read(engine, item.root(), scope, installation.chunking, &job.ctx)?;
    let installed = match applied(engine, item) {
        // Without add-ons it is not needed, so that a scan also repairs an item
        // whose file lists were lost.
        Err(error) if profile.is_none() => {
            tracing::warn!(%error, "recording a folder afresh");
            None
        }
        installed => installed?,
    };
    if let (Some(installed), Some(build)) = (&installed, installation.base_build) {
        let own = notes::own_files(engine, installation.id, installed.build_id());
        // The user's own files beside a version do not make it another one.
        if observe::holds(installed, &found, &own) {
            recut(engine, item, installed, &found)?;
            super::note_launcher(engine, item, build, true);
            let now = now_unix();
            engine.db.batch(|| {
                engine.db.record_version(id, build, VersionEvent::Scanned, now)?;
                engine.db.set_last_scan(installation.id, now)?;
                in_batch()
            })?;
            observe::set_on_disk(engine, item, OnDisk::Installed);
            return Ok(Recorded { changed: false, build });
        }
    }
    let mut gave = found.clone();
    let base_manifest = match (profile, &installed) {
        (Some(_), Some(_)) => match (base(engine, item)?, super::given(engine, item)?) {
            (Some(previous), Some(before)) => {
                gave = Arc::new(still_given(&found, &before, &previous)?);
                Arc::new(base_from_scan(&found, &before, &previous, scope)?)
            }
            _ => found.clone(),
        },
        _ => found.clone(),
    };
    let build = base_manifest.build_id();
    // What was found out about a build when it was here before still holds. One
    // that was only offered has not been looked at.
    let was_here = engine.db.known_version(id, build)?.is_some_and(|k| k.scanned.or(k.installed).is_some());
    let claims = if was_here { Vec::new() } else { claims_for(engine, item, scope, build, &job.ctx)? };
    if let Some(installed) = &installed {
        keeping::before_recording(engine, item, installed, &found, &job.ctx)?;
    }
    drop(disk);
    job.ctx.check()?;
    let changed = installation.base_build != Some(build);
    super::remember_given(engine, item, &found, &gave)?;
    let state = NewState { base: base_manifest, profile, applied: found };
    record_state(engine, id, &state, Cause::Scanned { claims }, in_batch)?;
    Ok(Recorded { changed, build })
}

/// Stores the file list of the installed version cut into the item's blocks, if
/// it came from somebody who cuts files differently. `found` is a scan of a
/// folder that holds this version. Without it, nothing smaller than a file could
/// be reused by the next update, and the version could not be kept after it.
/// (With add-ons on, that remains so for the version behind them.)
pub(super) fn recut(engine: &Inner, item: &ItemRecord, installed: &Manifest, found: &Manifest) -> Result<()> {
    if installed.chunking == found.chunking {
        return Ok(());
    }
    // Without the user's own files.
    let files = found.files.iter().filter(|file| installed.file(&file.path).is_some()).cloned().collect();
    let list = Arc::new(Manifest::new(found.chunking, files, installed.empty_dirs.clone())?);
    let build = engine.db.put_manifest(&list)?;
    engine.items.manifests.lock().put(build, item.installation.chunking, list);
    Ok(())
}

/// What the files themselves and the launcher say about the version.
fn claims_for(
    engine: &Inner,
    item: &ItemRecord,
    scope: &ScopeMatcher,
    build: BuildId,
    ctx: &OpContext,
) -> Result<Vec<VersionClaim>> {
    let path = item.path();
    // Only for a Steam folder given by the configuration; otherwise detection
    // finds the library around the folder itself.
    let apps = engine.config.steam_dir.as_deref().map(steam::discover_in).unwrap_or_default();
    let root = paths::key(item.root());
    let request = DetectRequest {
        path: &path,
        build,
        scope: Some(scope),
        steam: apps.iter().find(|app| paths::key(&app.folder) == root),
        now_unix: now_unix(),
    };
    match detect(&request, ctx) {
        Ok(detection) => Ok(detection.claims),
        Err(Error::Cancelled) => Err(Error::Cancelled),
        // A version that stays unknown is no reason to fail the scan.
        Err(error) => {
            tracing::warn!(%error, "no version information could be read");
            Ok(Vec::new())
        }
    }
}

pub(crate) fn check_files(engine: &Arc<Inner>, id: CollectionId) -> Result<JobId> {
    let item = find(engine, id)?;
    let spec = JobSpec::new(JobKind::Check, &item.collection.name).about(id).folder(item.root());
    let spec = spec.retry(move |engine| check_files(engine, id));
    Ok(jobs::start(engine, spec, move |engine, job| {
        update::settle_pending(engine, id, job)?;
        let item = find(engine, id)?;
        check_usable(engine, &item)?;
        check_present(&item)?;
        job.plan(vec![Step::one(1.0, Phase::Verifying)]);
        let installed = applied(engine, &item)?
            .ok_or_else(|| Error::new(ErrorKind::NotPossible, "this folder has not been scanned yet"))?;
        let _disk = job.disk()?;
        let found = udm_manifest::check(item.root(), &installed, &super::scope(engine, &item)?, &job.ctx)?;
        engine.db.set_last_check(item.installation.id, now_unix())?;
        distrust(engine, &item, &installed, &found.modified);
        let own = notes::own_files(engine, item.installation.id, installed.build_id());
        let intact = found.is_intact() && found.extra.iter().all(|path| own.contains(path));
        if intact {
            observe::set_on_disk(engine, &item, OnDisk::Installed);
        } else {
            observe::set_on_disk(engine, &item, OnDisk::Changed(None));
            // What exactly is there; this reads only what the check found
            // different or what has changed since the last scan.
            if let Err(error) = read_folder(engine, &item, &job.ctx) {
                tracing::warn!(%error, "what differs in the folder is not known");
            }
        }
        Ok(JobOutcome::Checked(CheckReport {
            checked_files: found.checked_files,
            checked_bytes: found.checked_bytes,
            modified: found.modified,
            missing: found.missing,
            extra: found.extra,
        }))
    }))
}

/// Forgets what the scan cache believes about files that turned out to be
/// different. A file can be damaged without its size or times changing, and a
/// scan would then go on reporting the content it once had.
fn distrust(engine: &Inner, item: &ItemRecord, installed: &Manifest, modified: &[RelPath]) {
    let Some(cache) = engine.cache.as_ref().filter(|_| !modified.is_empty()) else { return };
    let modified: std::collections::HashSet<&RelPath> = modified.iter().collect();
    let sound: Vec<&RelPath> =
        installed.files.iter().map(|file| &file.path).filter(|path| !modified.contains(path)).collect();
    let record = cache.record(item.root()).unwrap_or_default();
    if let Err(error) = cache.finish(item.root(), &sound, &record) {
        tracing::warn!(%error, "damaged files could not be removed from the scan cache");
    }
}

/// Lists the folder afresh; no file is read.
pub(crate) fn file_scope(engine: &Inner, id: CollectionId) -> Result<FileScope> {
    let item = find(engine, id)?;
    let patterns = item.installation.scope.exclude.clone();
    if !item.is_present() {
        return Ok(FileScope { patterns, ..FileScope::default() });
    }
    let survey = udm_manifest::survey(item.root(), &super::scope(engine, &item)?, &OpContext::detached())?;
    Ok(FileScope {
        tracked_files: survey.tracked_files,
        tracked_bytes: survey.tracked_bytes,
        patterns,
        excluded_examples: survey.excluded_examples,
        excluded_files: survey.excluded_files,
        unsupported: survey.unsupported,
    })
}

pub(crate) fn set_exclusions(engine: &Arc<Inner>, id: CollectionId, patterns: Vec<String>) -> Result<JobId> {
    let scope = TrackedScope { only: find(engine, id)?.installation.scope.only, exclude: patterns };
    scope.validate().map_err(|error| Error::new(ErrorKind::NotPossible, error.to_string()))?;
    adopt_rules(engine, id, scope, None)
}

/// Queues a job that scans the item with other rules and saves them together
/// with the version they give. Also for an item that is linked to a shared
/// collection and takes over the publisher's rules and block size: updates are
/// smallest when both cut files in the same way.
///
/// An item with kept versions or add-ons that are on goes on with its own block
/// size, because those rely on blocks of the installed files.
pub(crate) fn adopt_rules(
    engine: &Arc<Inner>,
    id: CollectionId,
    scope: TrackedScope,
    chunking: Option<ChunkingParams>,
) -> Result<JobId> {
    let item = find(engine, id)?;
    scope.validate()?;
    if let Some(chunking) = chunking {
        chunking.validate()?;
    }
    let spec = JobSpec::new(JobKind::Scan, &item.collection.name).about(id).folder(item.root());
    let spec = spec.retry({
        let scope = scope.clone();
        move |engine| adopt_rules(engine, id, scope.clone(), chunking)
    });
    Ok(jobs::start(engine, spec, move |engine, job| {
        update::settle_pending(engine, id, job)?;
        let mut item = find(engine, id)?;
        item.installation.scope = scope;
        if let Some(chunking) = chunking
            && item.installation.active_profile.is_none()
            && engine.db.kept_versions(id)?.is_empty()
        {
            item.installation.chunking = chunking;
        }
        job.plan(vec![Step::one(1.0, Phase::Scanning)]);
        let save = || engine.db.save_installation(&item.installation);
        // From now on the rules decide, also about files that a version has.
        let Recorded { changed, build } = record_within(engine, &item, &item.rules()?, job, save)?;
        observe::watch(engine, &item);
        sharing::rules_changed(engine, id);
        Ok(JobOutcome::Scanned { changed, build })
    }))
}
