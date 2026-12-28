//! Bringing add-ons in, and writing them to a file. Importing stores content and
//! changes nothing in the item's folder; no add-on is enabled by it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use udm_api::{Event, ImportPackage, JobId, JobKind, JobOutcome, PackageSource};
use udm_core::package::{Package, PackageChange};
use udm_core::scope::TrackedScope;
use udm_core::{
    BlobRef, BlobSink, BlobSource, Error, ErrorKind, Manifest, OpContext, PackageId, Phase, Progress, Result,
    TransactionId,
};
use udm_manifest::FolderBlobs;
use udm_patch::PackageFile;
use udm_storage::{Owner, OwnerSink};

use super::{owner_of, package};
use crate::items::record::base_from_scan;
use crate::items::{self, ItemRecord, notes, paths};
use crate::jobs::{self, JobContext, JobSpec, Task};
use crate::patches::lies_in;
use crate::{Inner, now_unix, update};

/// Threads that read, hash and store blocks.
const WORKERS: usize = 4;

fn refuse(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::NotPossible, message.into())
}

/// The folder the add-on is read from, if it is one.
fn source_folder(from: &PackageSource) -> Option<&Path> {
    match from {
        PackageSource::Folder(folder) | PackageSource::ModifiedCopy(folder) => Some(folder),
        PackageSource::CurrentChanges | PackageSource::File(_) => None,
    }
}

/// An overlay or copy inside the item, or around it, would capture itself.
fn check_apart(item: &ItemRecord, folder: &Path) -> Result<PathBuf> {
    let folder = std::fs::canonicalize(folder).map_err(Error::io("could not open", folder))?;
    if !folder.is_dir() {
        return Err(refuse("choose a folder"));
    }
    if paths::key(&folder).overlaps(&paths::key(&item.path())) {
        return Err(refuse("choose a folder outside this item's folder"));
    }
    Ok(folder)
}

pub(crate) fn import_package(engine: &Arc<Inner>, request: ImportPackage) -> Result<JobId> {
    let item = items::find(engine, request.item)?;
    let name = items::add::valid_name(&request.name)?.to_owned();
    let mut spec = JobSpec::new(JobKind::ImportPackage, &name).about(item.id()).folder(item.root());
    if let Some(folder) = source_folder(&request.from) {
        spec = spec.folder(folder);
    }
    Ok(jobs::start(engine, spec, move |engine, job| {
        import(engine, request, name, job).map(JobOutcome::PackageImported)
    }))
}

/// The add-on and where the content of its files is.
struct Read {
    package: Package,
    content: Box<dyn BlobSource>,
}

fn import(engine: &Arc<Inner>, request: ImportPackage, name: String, job: &JobContext) -> Result<PackageId> {
    update::settle_pending(engine, request.item, job)?;
    let item = items::find(engine, request.item)?;
    items::check_usable(engine, &item)?;
    let base = items::base(engine, &item)?.ok_or_else(|| refuse("this folder has not been scanned yet"))?;
    let _disk = job.disk()?;
    let Read { mut package, content } = match &request.from {
        PackageSource::File(file) => from_file(file, &name, job)?,
        from => from_folder(engine, &item, &base, from, &name, job)?,
    };
    let transaction = TransactionId::new();
    // Keeps clean-up from releasing what is stored before the add-on owns it.
    let claim = engine.update.claim(transaction);
    let stored = store(engine, &item, &mut package, content.as_ref(), transaction, job);
    let released = engine.store().and_then(|store| store.release_owner(Owner::Transaction(transaction)));
    drop(claim);
    engine.jobs.background.submit(Task::FreeSpace);
    engine.emit(Event::StorageChanged);
    stored?;
    released?;
    Ok(package.id)
}

fn from_file(file: &Path, name: &str, job: &JobContext) -> Result<Read> {
    let opened = PackageFile::open(file)?;
    opened.verify(&job.ctx)?;
    let mut package = opened.package().clone();
    package.name = name.to_owned();
    // The one inside is its maker's. Here it could stand for another add-on that
    // is stored, or was.
    package.id = PackageId::new();
    Ok(Read { package, content: Box::new(opened) })
}

fn from_folder(
    engine: &Inner,
    item: &ItemRecord,
    base: &Manifest,
    from: &PackageSource,
    name: &str,
    job: &JobContext,
) -> Result<Read> {
    let installation = &item.installation;
    let (folder, rules) = match from {
        PackageSource::Folder(folder) => {
            // Laid over the item, so also files beside a single one.
            let rules = TrackedScope { only: None, exclude: installation.scope.exclude.clone() };
            (check_apart(item, folder)?, rules)
        }
        PackageSource::ModifiedCopy(folder) => (check_apart(item, folder)?, installation.scope.clone()),
        _ => (item.root().to_owned(), installation.scope.clone()),
    };
    let found = match from {
        PackageSource::CurrentChanges => items::scan::read_folder(engine, item, &job.ctx)?,
        _ => {
            // Also what the version has in spite of the rules: a copy without
            // such a file is one that removed it.
            let scope = items::including_installed(engine, item, rules.compile()?)?;
            items::scan::read(engine, &folder, &scope, installation.chunking, &job.ctx)?
        }
    };
    let name = name.to_owned();
    let package = match from {
        PackageSource::Folder(_) => Package::from_overlay(name, base, &found),
        PackageSource::CurrentChanges => {
            Package::from_difference(name, base, &own_changes(engine, item, base, &found)?)
        }
        _ => Package::from_difference(name, base, &found),
    };
    let package = package.map_err(|error| match error.kind() {
        // Nothing differs, or the files cannot be taken: the user's folder is
        // at fault, not a file from outside.
        ErrorKind::Malformed => refuse(error.to_string()),
        _ => error,
    })?;
    Ok(Read { package, content: Box::new(FolderBlobs::new(&folder, found)?) })
}

/// The base version with what the user changed in the item's folder. What
/// add-ons that are on have put there is not a change, and neither are files
/// that lay beside the version when it was installed.
fn own_changes(engine: &Inner, item: &ItemRecord, base: &Manifest, found: &Manifest) -> Result<Manifest> {
    let Some(applied) = items::applied(engine, item)? else { return Ok(found.clone()) };
    let mut changed = base_from_scan(found, &applied, base, &items::scope(engine, item)?)?;
    let beside = notes::own_files(engine, item.installation.id, applied.build_id());
    changed.files.retain(|file| !beside.contains(&file.path));
    Ok(changed)
}

/// Puts the content into the store and then gives it to the add-on.
fn store(
    engine: &Inner,
    item: &ItemRecord,
    package: &mut Package,
    content: &dyn BlobSource,
    transaction: TransactionId,
    job: &JobContext,
) -> Result<()> {
    let store = engine.store()?;
    let sink = store.sink(Owner::Transaction(transaction));
    let entries = package.changes.iter().filter_map(PackageChange::entry);
    let chunks = entries.flat_map(|entry| &entry.chunks);
    let mut blobs: Vec<BlobRef> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    blobs
        .extend(chunks.map(|chunk| BlobRef { hash: chunk.hash, len: chunk.len }).filter(|blob| seen.insert(blob.hash)));
    copy(&blobs, content, &sink, &job.ctx)?;
    sink.flush()?;
    store.add_package(item.id(), package, now_unix())
}

/// Copies blocks in parallel, one per thread in memory.
fn copy(blobs: &[BlobRef], from: &dyn BlobSource, to: &OwnerSink, ctx: &OpContext) -> Result<()> {
    let total: u64 = blobs.iter().map(|blob| u64::from(blob.len)).sum();
    let next = AtomicUsize::new(0);
    let done = std::sync::atomic::AtomicU64::new(0);
    let work = || -> Result<()> {
        while let Some(blob) = blobs.get(next.fetch_add(1, Ordering::Relaxed)) {
            ctx.check()?;
            // Also marks a block that is stored already as needed.
            if !to.contains(blob) {
                to.put(blob, &from.read(blob)?)?;
            }
            let copied = done.fetch_add(u64::from(blob.len), Ordering::Relaxed) + u64::from(blob.len);
            ctx.report(Progress { done_bytes: copied, total_bytes: Some(total), ..Progress::new(Phase::Rebuilding) });
        }
        Ok(())
    };
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS.min(blobs.len())).map(|_| scope.spawn(work)).collect();
        workers.into_iter().try_for_each(|worker| {
            worker.join().unwrap_or_else(|_| Err(Error::internal("storing an add-on stopped unexpectedly")))
        })
    })
}

pub(crate) fn export_package(engine: &Arc<Inner>, id: PackageId, output: &Path) -> Result<JobId> {
    let wanted = package(engine, id)?;
    let output = std::path::absolute(output).map_err(Error::io("could not save", output))?;
    if let Some(item) = items::lookup(engine, owner_of(engine, id)?)?
        && lies_in(&output, &item.path())
    {
        return Err(refuse("save the add-on outside the item's folder"));
    }
    let spec = JobSpec::new(JobKind::Export, &wanted.name);
    Ok(jobs::start(engine, spec, move |engine, job| {
        let _disk = job.disk()?;
        udm_patch::export_package(&wanted, engine.store()?.as_ref(), &output, &job.ctx)?;
        Ok(JobOutcome::Exported(output))
    }))
}
