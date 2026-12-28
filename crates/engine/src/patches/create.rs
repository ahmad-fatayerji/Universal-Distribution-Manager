//! "Create patch": from the folder that holds the new version and whatever is
//! left of the old one.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use udm_api::{CreatePatch, JobId, JobKind, JobOutcome, PatchBase, PatchSummary, Preset};
use udm_core::release::SignedBytes;
use udm_core::scope::{ScopeMatcher, TrackedScope};
use udm_core::version::{MetadataSource, VersionClaim, VersionFact};
use udm_core::{BuildId, ChunkingParams, CollectionId, Confidence, Error, ErrorKind, Manifest, Result};
use udm_delta::{Effort, OldData, SignatureSet};
use udm_patch::PatchInputs;

use super::file_list::SIGNATURES;
use super::{claims_for_others, lies_in};
use crate::items::{self, ItemRecord, paths};
use crate::jobs::{self, JobContext, JobSpec};
use crate::{Inner, now_unix, sharing};

/// What a patch can say about versions.
const MAX_CLAIMS: usize = 256;

fn refuse(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::NotPossible, message.into())
}

fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| "Patch".into(), |name| name.to_string_lossy().into_owned())
}

pub(crate) fn create_patch(engine: &Arc<Inner>, request: CreatePatch) -> Result<JobId> {
    let resolve = |path: &Path| std::path::absolute(path).map_err(Error::io("could not open", path));
    let output = resolve(&request.output)?;
    let new_folder = resolve(&request.new_folder)?;
    if !new_folder.is_dir() {
        return Err(refuse("choose the folder that holds the new version"));
    }
    let mut folders = vec![new_folder.clone()];
    let mut inputs = folders.clone();
    let item = items::at(engine, &new_folder)?;
    let mut subject = item.as_ref().map_or_else(|| name_of(&new_folder), |item| item.collection.name.clone());
    match &request.base {
        PatchBase::OldFolder(old) => {
            let old = resolve(old)?;
            if let Some(old) = items::at(engine, &old)? {
                check_shareable(engine, &old)?;
            }
            folders.push(old.clone());
            inputs.push(old);
        }
        PatchBase::KnownVersion { item, .. } => {
            let known = items::find(engine, *item)?;
            subject = known.collection.name.clone();
            folders.push(known.root().to_owned());
            inputs.push(known.path());
        }
        PatchBase::FileList(_) => {}
    }
    if let Some(item) = &item {
        check_shareable(engine, item)?;
    }
    if inputs.iter().any(|input| lies_in(&output, input)) {
        return Err(refuse("save the patch outside the folders it is made from"));
    }
    let mut spec = JobSpec::new(JobKind::CreatePatch, subject);
    for folder in &folders {
        spec = spec.folder(folder);
    }
    if let Some(item) = &item {
        spec = spec.about(item.id());
    }
    let request = CreatePatch { output, new_folder, ..request };
    Ok(jobs::start(engine, spec, move |engine, job| create(engine, &request, job).map(JobOutcome::PatchCreated)))
}

/// A patch goes to other people. The user's own add-ons are not part of the
/// version they have, and are nobody else's business.
fn check_shareable(engine: &Inner, item: &ItemRecord) -> Result<()> {
    items::check_usable(engine, item)?;
    if item.installation.applied_build != item.installation.base_build {
        return Err(refuse("switch off this item's add-ons first; a patch gives others the version without them"));
    }
    Ok(())
}

/// Everything about the old version that helps to make the patch small.
struct Old {
    list: Arc<Manifest>,
    signatures: Option<SignatureSet>,
    folder: Option<PathBuf>,
    claims: Vec<VersionClaim>,
}

/// Which files belong to a version and how they are cut.
struct Rules {
    scope: ScopeMatcher,
    chunking: ChunkingParams,
}

impl Rules {
    fn of(engine: &Inner, item: &ItemRecord) -> Result<Self> {
        Ok(Self { scope: items::scope(engine, item)?, chunking: item.installation.chunking })
    }
}

fn read(engine: &Inner, folder: &Path, rules: &Rules, job: &JobContext) -> Result<Arc<Manifest>> {
    items::scan::read(engine, folder, &rules.scope, rules.chunking, &job.ctx)
}

/// The rules of the item that either folder is, otherwise everything.
fn rules(engine: &Inner, request: &CreatePatch) -> Result<Rules> {
    let item = match (&request.base, items::at(engine, &request.new_folder)?) {
        (PatchBase::KnownVersion { item, .. }, _) => Some(items::find(engine, *item)?),
        (_, Some(item)) => Some(item),
        (PatchBase::OldFolder(old), None) => items::at(engine, old)?,
        (PatchBase::FileList(_), None) => None,
    };
    match item {
        Some(item) => Rules::of(engine, &item),
        None => Ok(Rules { scope: TrackedScope::everything().compile()?, chunking: items::add::chunking(engine)? }),
    }
}

fn claims(engine: &Inner, id: Option<CollectionId>, build: BuildId) -> Result<Vec<VersionClaim>> {
    match id {
        Some(id) => claims_for_others(engine, id, build),
        None => Ok(Vec::new()),
    }
}

fn old_version(engine: &Inner, request: &CreatePatch, rules: &mut Rules, job: &JobContext) -> Result<Old> {
    match &request.base {
        PatchBase::OldFolder(folder) => {
            let id = items::at(engine, folder)?.map(|item| item.id());
            let list = read(engine, folder, rules, job)?;
            let claims = claims(engine, id, list.build_id())?;
            Ok(Old { list, signatures: None, folder: Some(folder.clone()), claims })
        }
        PatchBase::FileList(file) => {
            let mut list = udm_manifest::file_list::read(file)?;
            let signatures = list.sections.remove(SIGNATURES).and_then(|bytes| {
                let signatures: Option<SignatureSet> = postcard::from_bytes(&bytes).ok();
                signatures.filter(|signatures| signatures.validate().is_ok())
            });
            // Both versions are cut as the list was, or nothing would match.
            rules.chunking = list.manifest.chunking;
            Ok(Old { list: Arc::new(list.manifest), signatures, folder: None, claims: list.claims })
        }
        PatchBase::KnownVersion { item, build } => {
            let item = items::find(engine, *item)?;
            let list = items::manifest(engine, &item, *build)?.ok_or_else(|| {
                Error::new(ErrorKind::MissingData, "the file list of that version is not stored here")
            })?;
            let claims = claims(engine, Some(item.id()), *build)?;
            // Its files help if the item's folder still holds exactly them.
            let is_new = paths::key(item.root()) == paths::key(&request.new_folder);
            let folder = if !is_new && item.is_present() {
                let found = items::scan::read_folder(engine, &item, &job.ctx)?;
                let holds = list.files.iter().all(|file| found.file(&file.path).is_some_and(|f| f.hash == file.hash));
                holds.then(|| item.root().to_owned())
            } else {
                None
            };
            Ok(Old { list, signatures: None, folder, claims })
        }
    }
}

/// The signed release of a version, if somebody who may publish it made one.
fn release(engine: &Inner, id: Option<CollectionId>, build: BuildId) -> Result<Option<SignedBytes>> {
    let Some(id) = id else { return Ok(None) };
    for release in engine.db.releases(id, 0, 1000)? {
        if release.build == build && sharing::may_publish(engine, id, release.publisher)? {
            return Ok(Some(release.signed));
        }
    }
    Ok(None)
}

/// What the user says about the new version, then what is recorded about both.
fn all_claims(
    request: &CreatePatch,
    base: BuildId,
    target: BuildId,
    stored: impl IntoIterator<Item = VersionClaim>,
) -> Result<Vec<VersionClaim>> {
    let said = |fact| VersionClaim {
        build: target,
        fact,
        source: MetadataSource::Person,
        confidence: Confidence::UserConfirmed,
        contributor: None,
        recorded_unix: now_unix(),
    };
    let label = request.label.as_deref().map(str::trim).filter(|label| !label.is_empty());
    let notes = Some(request.notes.trim()).filter(|notes| !notes.is_empty());
    let mut claims: Vec<VersionClaim> = label
        .map(|label| said(VersionFact::Name(label.to_owned())))
        .into_iter()
        .chain(notes.map(|notes| said(VersionFact::Notes(notes.to_owned()))))
        .collect();
    for claim in &claims {
        claim.fact.validate().map_err(|error| refuse(error.to_string()))?;
    }
    claims.extend(stored.into_iter().filter(|claim| claim.build == base || claim.build == target));
    claims.truncate(MAX_CLAIMS);
    Ok(claims)
}

fn create(engine: &Inner, request: &CreatePatch, job: &JobContext) -> Result<PatchSummary> {
    let mut rules = rules(engine, request)?;
    let _disk = job.disk()?;
    let old = old_version(engine, request, &mut rules, job)?;
    let new = read(engine, &request.new_folder, &rules, job)?;
    let (base, target) = (old.list.build_id(), new.build_id());
    if base == target {
        return Err(refuse("both are the same version, so there is nothing to put into a patch"));
    }
    let id = match &request.base {
        PatchBase::KnownVersion { item, .. } => Some(*item),
        _ => items::at(engine, &request.new_folder)?.map(|item| item.id()),
    };
    let stored = old.claims.into_iter().chain(claims(engine, id, target)?);
    let data = match (&old.folder, &old.signatures) {
        (Some(folder), _) => OldData::Folder(folder),
        (None, Some(signatures)) => OldData::Signatures(signatures),
        (None, None) => OldData::None,
    };
    let inputs = PatchInputs {
        base: &old.list,
        target: &new,
        target_root: &request.new_folder,
        old: data,
        effort: match request.preset {
            Preset::Fast => Effort::Fast,
            Preset::Balanced => Effort::Balanced,
            Preset::MaximumSavings => Effort::Maximum,
        },
        claims: all_claims(request, base, target, stored)?,
        release: release(engine, id, target)?,
        collection: id,
    };
    let report = udm_patch::create(inputs, &request.output, &job.ctx)?;
    let stats = report.stats;
    Ok(PatchSummary {
        path: request.output.clone(),
        patch_bytes: report.bytes,
        full_size: new.total_size(),
        changed_files: stats.added_files + stats.modified_files + stats.moved_files + stats.removed_files,
    })
}
