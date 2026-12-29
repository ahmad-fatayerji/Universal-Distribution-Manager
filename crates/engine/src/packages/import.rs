//! Bringing add-ons in, and writing them to a file. Importing stores content and
//! changes nothing in the item's folder; no add-on is enabled by it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use udm_api::{
    Event, ImportChange, ImportFile, ImportPackage, ImportPreview, JobId, JobKind, JobOutcome, PackageSource,
};
use udm_core::package::{Package, PackageChange};
use udm_core::scope::{ScopeMatcher, TrackedScope};
use udm_core::version::MAX_NAME_CHARS;
use udm_core::{
    BlobRef, BlobSink, BlobSource, CollectionId, Error, ErrorKind, FileEntry, Manifest, OpContext, PackageId, Phase,
    Progress, RelPath, Result, TransactionId,
};
use udm_manifest::FolderBlobs;
use udm_patch::PackageFile;
use udm_storage::{Owner, OwnerSink};

use super::{owner_of, package};
use crate::items::{self, ItemRecord, notes, paths};
use crate::jobs::{self, JobContext, JobSpec, Step, Task};
use crate::patches::lies_in;
use crate::{Inner, now_unix, sharing, update};

/// Threads that read, hash and store blocks.
const WORKERS: usize = 4;

/// Endings and folders that hold a person's own settings and progress.
const SETTING_ENDINGS: [&str; 3] = [".ini", ".cfg", ".config"];
const PRIVATE_FOLDERS: [&str; 7] = ["save", "saves", "savegames", "logs", "log", "settings", "screenshots"];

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
    if matches!(request.from, PackageSource::File(_)) && !request.leave_out.is_empty() {
        return Err(refuse("an add-on file is taken as it is; nothing can be left out"));
    }
    let spec = spec(JobKind::ImportPackage, &name, &item, &request.from).retry({
        let request = request.clone();
        move |engine| import_package(engine, request.clone())
    });
    Ok(jobs::start(engine, spec, move |engine, job| {
        import(engine, request, name, job).map(JobOutcome::PackageImported)
    }))
}

pub(crate) fn preview_import(engine: &Arc<Inner>, id: CollectionId, from: PackageSource) -> Result<JobId> {
    let item = items::find(engine, id)?;
    let spec = spec(JobKind::Preview, &item.collection.name, &item, &from).retry({
        let from = from.clone();
        move |engine| preview_import(engine, id, from.clone())
    });
    Ok(jobs::start(engine, spec, move |engine, job| {
        preview(engine, id, from, job).map(|preview| JobOutcome::ImportPreview(Box::new(preview)))
    }))
}

fn spec(kind: JobKind, subject: &str, item: &ItemRecord, from: &PackageSource) -> JobSpec {
    let spec = JobSpec::new(kind, subject).about(item.id()).folder(item.root());
    match source_folder(from) {
        Some(folder) => spec.folder(folder),
        None => spec,
    }
}

/// The item ready to take an add-on, and its version without any.
fn ready(engine: &Arc<Inner>, id: CollectionId, job: &JobContext) -> Result<(ItemRecord, Arc<Manifest>)> {
    update::settle_pending(engine, id, job)?;
    let item = items::find(engine, id)?;
    items::check_usable(engine, &item)?;
    let base = items::base(engine, &item)?.ok_or_else(|| refuse("this folder has not been scanned yet"))?;
    Ok((item, base))
}

/// Which files an add-on would consist of. Nothing is stored.
fn preview(engine: &Arc<Inner>, id: CollectionId, from: PackageSource, job: &JobContext) -> Result<ImportPreview> {
    let (item, base) = ready(engine, id, job)?;
    let _disk = job.disk()?;
    job.plan(vec![Step::one(1.0, reading(&from))]);
    let (changes, suggested_name) = match &from {
        PackageSource::File(file) => {
            let opened = PackageFile::open(file)?;
            opened.verify(&job.ctx)?;
            let package = opened.package();
            (package.changes.clone(), package.name.clone())
        }
        source => {
            let found = compare(engine, &item, &base, source, job)?;
            let name = match source_folder(source).and_then(Path::file_name) {
                Some(folder) => folder.to_string_lossy().into_owned(),
                None => format!("{} changes", item.collection.name),
            };
            (found.changes, name)
        }
    };
    let file = |change: &PackageChange| {
        let (kind, bytes) = match change {
            PackageChange::Add(entry) => (ImportChange::Added, entry.size),
            PackageChange::Replace { entry, .. } => (ImportChange::Replaced, entry.size),
            PackageChange::Remove { path, .. } => {
                (ImportChange::Removed, base.file(path).map_or(0, |original| original.size))
            }
        };
        let path = change.path().clone();
        ImportFile { looks_private: looks_private(&path), path, change: kind, bytes }
    };
    Ok(ImportPreview {
        item: id,
        files: changes.iter().map(file).collect(),
        suggested_name: suggested_name.chars().take(MAX_NAME_CHARS).collect(),
        from,
    })
}

/// The phase in which the add-on's files are looked at.
fn reading(from: &PackageSource) -> Phase {
    match from {
        PackageSource::File(_) => Phase::Verifying,
        _ => Phase::Scanning,
    }
}

/// A save, a setting, a log or credentials, going by the name.
fn looks_private(path: &RelPath) -> bool {
    let name = path.file_name().to_lowercase();
    let folders = path.as_str().to_lowercase();
    let mut folders = folders.split('/').rev().skip(1);
    sharing::looks_private(path)
        || SETTING_ENDINGS.iter().any(|ending| name.ends_with(ending))
        || name.contains("settings")
        || folders.any(|folder| PRIVATE_FOLDERS.contains(&folder))
}

/// The add-on and where the content of its files is.
struct Read {
    package: Package,
    content: Box<dyn BlobSource>,
}

fn import(engine: &Arc<Inner>, request: ImportPackage, name: String, job: &JobContext) -> Result<PackageId> {
    let (item, base) = ready(engine, request.item, job)?;
    let _disk = job.disk()?;
    let read = Step::one(1.0, reading(&request.from));
    job.plan(vec![read, Step::one(1.0, Phase::Rebuilding)]);
    let Read { mut package, content } = match &request.from {
        PackageSource::File(file) => from_file(file, &name, job)?,
        from => from_folder(engine, &item, &base, from, &request.leave_out, &name, job)?,
    };
    job.step(1);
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

/// What differs in a folder source.
struct Compared {
    folder: PathBuf,
    found: Arc<Manifest>,
    changes: Vec<PackageChange>,
}

fn compare(
    engine: &Inner,
    item: &ItemRecord,
    base: &Manifest,
    from: &PackageSource,
    job: &JobContext,
) -> Result<Compared> {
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
    let changes = match from {
        PackageSource::Folder(_) => Package::overlay(base, &found),
        PackageSource::CurrentChanges => Package::difference(base, &own_changes(engine, item, base, &found)?),
        _ => Package::difference(base, &found),
    };
    Ok(Compared { folder, found, changes })
}

fn from_folder(
    engine: &Inner,
    item: &ItemRecord,
    base: &Manifest,
    from: &PackageSource,
    leave_out: &[RelPath],
    name: &str,
    job: &JobContext,
) -> Result<Read> {
    let Compared { folder, found, mut changes } = compare(engine, item, base, from, job)?;
    let leave_out: HashSet<&RelPath> = leave_out.iter().collect();
    let differed = !changes.is_empty();
    changes.retain(|change| !leave_out.contains(change.path()));
    if changes.is_empty() {
        // The user's folder or choice is at fault, not a file from outside.
        return Err(refuse(match differed {
            true => "every file was left out, so there is nothing to add",
            false => "nothing is different, so there is nothing to add",
        }));
    }
    let package = Package::from_changes(name.to_owned(), base, found.chunking, changes).map_err(|error| {
        match error.kind() {
            // The files cannot be taken as they are.
            ErrorKind::Malformed => refuse(error.to_string()),
            _ => error,
        }
    })?;
    Ok(Read { package, content: Box::new(FolderBlobs::new(&folder, found)?) })
}

/// The base version with what the user changed in the item's folder, also in
/// files of add-ons. What add-ons that are on have put there is not a change,
/// and neither are files that lay beside the version when it was installed.
fn own_changes(engine: &Inner, item: &ItemRecord, base: &Manifest, found: &Manifest) -> Result<Manifest> {
    let (Some(applied), Some(gave)) = (items::applied(engine, item)?, items::given(engine, item)?) else {
        return Ok(found.clone());
    };
    let mut changed = without_add_ons(found, &gave, base, &items::scope(engine, item)?)?;
    let beside = notes::own_files(engine, item.installation.id, applied.build_id());
    changed.files.retain(|file| !beside.contains(&file.path));
    Ok(changed)
}

/// The folder with every file that still is what an add-on gave taken back to
/// the base, and with what add-ons removed and nobody has put back.
fn without_add_ons(found: &Manifest, gave: &Manifest, base: &Manifest, scope: &ScopeMatcher) -> Result<Manifest> {
    let same = |a: Option<&FileEntry>, b: Option<&FileEntry>| a.map(|f| f.hash) == b.map(|f| f.hash);
    let mut files = Vec::with_capacity(found.files.len());
    for file in &found.files {
        let brought = gave.file(&file.path);
        let original = base.file(&file.path);
        if same(Some(file), brought) && !same(brought, original) {
            // An added one has no original.
            files.extend(original.cloned());
        } else {
            files.push(file.clone());
        }
    }
    let removed = base.files.iter().filter(|original| {
        scope.is_tracked(&original.path) && gave.file(&original.path).is_none() && found.file(&original.path).is_none()
    });
    files.extend(removed.cloned());
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let occupied: HashSet<RelPath> = files.iter().flat_map(|file| file.path.ancestors()).collect();
    let empty_dirs = found.empty_dirs.iter().filter(|dir| !occupied.contains(*dir)).cloned().collect();
    Manifest::new(found.chunking, files, empty_dirs)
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
    let mut seen = HashSet::new();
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
    let spec = JobSpec::new(JobKind::Export, &wanted.name).retry({
        let output = output.clone();
        move |engine| export_package(engine, id, &output)
    });
    Ok(jobs::start(engine, spec, move |engine, job| {
        job.plan(vec![Step::one(1.0, Phase::Compressing)]);
        let _disk = job.disk()?;
        udm_patch::export_package(&wanted, engine.store()?.as_ref(), &output, &job.ctx)?;
        Ok(JobOutcome::Exported(output))
    }))
}
