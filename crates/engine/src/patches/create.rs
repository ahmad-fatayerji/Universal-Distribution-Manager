//! "Create patch": between any two versions that are on this computer, each
//! given as a folder, as a version of a library folder whose files are here,
//! or, for the old one, as a file list. Nothing is registered or changed by it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use udm_api::{CreatePatch, JobId, JobKind, JobOutcome, PatchBase, PatchSummary, PatchTarget, Preset};
use udm_core::release::SignedBytes;
use udm_core::scope::{ScopeMatcher, TrackedScope};
use udm_core::version::{Field, MetadataSource, VersionClaim, VersionFact};
use udm_core::{
    BuildId, ChunkingParams, CollectionId, Confidence, Error, ErrorKind, FileTree, Manifest, Phase, Result,
};
use udm_delta::{Effort, OldData, SignatureSet};
use udm_patch::PatchInputs;
use udm_platform::SafeRoot;
use udm_sharing::verify_release;

use super::file_list::SIGNATURES;
use super::version_files::{Here, VersionFiles};
use super::{claims_for_others, lies_in};
use crate::items::{self, ItemRecord};
use crate::jobs::{self, JobContext, JobSpec, Step};
use crate::versions::field_of;
use crate::{Inner, now_unix, sharing, update};

/// What a patch can say about versions.
const MAX_CLAIMS: usize = 256;

fn refuse(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::NotPossible, message.into())
}

fn taken() -> Error {
    refuse("a file with this name exists already; choose another name")
}

fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| "Patch".into(), |name| name.to_string_lossy().into_owned())
}

/// Where a side of the patch is read from.
#[derive(Debug, Clone)]
enum Side {
    /// A folder that is not in the library, as it is now.
    Folder(PathBuf),
    /// What the folder of a library item stands for once its turn has come.
    Item(CollectionId),
    Version(CollectionId, BuildId),
    List(PathBuf),
}

impl Side {
    /// A folder of the library stands for the version it holds, without the
    /// user's own files and add-ons: that is what others have, and the rest is
    /// nobody's business.
    fn folder(engine: &Inner, path: &Path) -> Result<Self> {
        let path = std::path::absolute(path).map_err(Error::io("could not open", path))?;
        if !path.is_dir() {
            return Err(refuse(format!("{} is not a folder", path.display())));
        }
        let Some(item) = items::at(engine, &path)? else { return Ok(Self::Folder(path)) };
        items::check_usable(engine, &item)?;
        Ok(Self::Item(item.id()))
    }

    fn version(engine: &Inner, id: CollectionId, build: BuildId) -> Result<Self> {
        list_of(engine, &items::find(engine, id)?, build)?;
        Ok(Self::Version(id, build))
    }

    fn item(&self) -> Option<CollectionId> {
        match self {
            Self::Item(item) | Self::Version(item, _) => Some(*item),
            Self::Folder(_) | Self::List(_) => None,
        }
    }
}

fn list_of(engine: &Inner, item: &ItemRecord, build: BuildId) -> Result<Arc<Manifest>> {
    items::manifest(engine, item, build)?.ok_or_else(|| refuse("the files of that version are not on this computer"))
}

pub(crate) fn create_patch(engine: &Arc<Inner>, request: CreatePatch) -> Result<JobId> {
    let output = std::path::absolute(&request.output).map_err(Error::io("could not save", &request.output))?;
    if output.exists() {
        return Err(taken());
    }
    let new = match &request.new {
        PatchTarget::Folder(folder) => Side::folder(engine, folder)?,
        PatchTarget::KnownVersion { item, build } => Side::version(engine, *item, *build)?,
    };
    let old = match &request.base {
        PatchBase::OldFolder(folder) => Side::folder(engine, folder)?,
        PatchBase::KnownVersion { item, build } => Side::version(engine, *item, *build)?,
        PatchBase::FileList(file) => Side::List(file.clone()),
    };
    // Held so that an update cannot change a side meanwhile.
    let (mut folders, mut content, mut held) = (Vec::new(), Vec::new(), Vec::new());
    let mut subject = None;
    for side in [&new, &old] {
        match side {
            Side::Folder(folder) => {
                folders.push(folder.clone());
                content.push(folder.clone());
            }
            Side::Item(item) | Side::Version(item, _) => {
                let item = items::find(engine, *item)?;
                folders.push(item.root().to_owned());
                content.push(item.path());
                held.push((item.id(), item.root().to_owned()));
                subject.get_or_insert(item.collection.name);
            }
            Side::List(_) => {}
        }
    }
    if content.iter().any(|folder| lies_in(&output, folder)) {
        return Err(refuse("save the patch outside the folders it is made from"));
    }
    let subject = subject.unwrap_or_else(|| folders.first().map_or_else(|| "Patch".into(), |folder| name_of(folder)));
    let mut spec = JobSpec::new(JobKind::CreatePatch, subject);
    for folder in &folders {
        spec = spec.folder(folder);
    }
    if let Some(item) = new.item().or(old.item()) {
        spec = spec.about(item);
    }
    spec = spec.retry({
        let request = request.clone();
        move |engine| create_patch(engine, request.clone())
    });
    Ok(jobs::start(engine, spec, move |engine, job| {
        settle(engine, &held, job)?;
        create(engine, &request, &new, &old, &output, job)
    }))
}

/// Now that nothing else changes the items: whatever is not written down yet
/// about them comes first, and each still has to be the folder that is held.
fn settle(engine: &Arc<Inner>, held: &[(CollectionId, PathBuf)], job: &JobContext) -> Result<()> {
    for (id, root) in held {
        update::settle_pending(engine, *id, job)?;
        let item = items::find(engine, *id)?;
        if item.root() != root {
            return Err(Error::new(ErrorKind::SourceChanged, "a folder was moved to another place in the meantime"));
        }
        if item.is_present() {
            items::check_usable(engine, &item)?;
        }
    }
    Ok(())
}

/// Which files of a folder outside the library belong to a version and how they
/// are cut.
struct Rules {
    scope: ScopeMatcher,
    chunking: ChunkingParams,
}

/// The rules of the library item on the other side, otherwise everything.
fn rules(engine: &Inner, new: &Side, old: &Side) -> Result<Rules> {
    match new.item().or(old.item()) {
        Some(id) => {
            let item = items::find(engine, id)?;
            Ok(Rules { scope: items::scope(engine, &item)?, chunking: item.installation.chunking })
        }
        None => Ok(Rules { scope: TrackedScope::everything().compile()?, chunking: items::add::chunking(engine)? }),
    }
}

/// A side as far as it is needed to make the patch.
struct Loaded {
    list: Arc<Manifest>,
    /// Its files, where there are any.
    files: Option<Box<dyn FileTree>>,
    signatures: Option<SignatureSet>,
    /// What a file list says about its version.
    claims: Vec<VersionClaim>,
    /// All of the files can be read.
    complete: bool,
}

/// Reads the sides, an item that is on both of them only once.
struct Loader<'a> {
    engine: &'a Inner,
    job: &'a JobContext,
    looked_at: Vec<(CollectionId, Arc<Here>)>,
}

impl Loader<'_> {
    fn here(&mut self, item: &ItemRecord) -> Result<Arc<Here>> {
        if let Some((_, here)) = self.looked_at.iter().find(|(id, _)| *id == item.id()) {
            return Ok(here.clone());
        }
        let here = Arc::new(Here::of(self.engine, item, &self.job.ctx)?);
        self.looked_at.push((item.id(), here.clone()));
        Ok(here)
    }

    fn load(&mut self, side: &Side, rules: &Rules) -> Result<Loaded> {
        let engine = self.engine;
        let of_item = |here: Arc<Here>, list: Arc<Manifest>| {
            let files = VersionFiles::new(here, list.clone())?;
            let complete = files.is_complete();
            Ok(Loaded { list, files: Some(Box::new(files)), signatures: None, claims: Vec::new(), complete })
        };
        match side {
            Side::Folder(folder) => {
                // An update of it that stopped in between left neither version.
                if udm_transactions::interrupted(folder)?.is_some() {
                    return Err(Error::new(ErrorKind::RecoveryRequired, "an update of this folder was interrupted"));
                }
                let list = items::scan::read(engine, folder, &rules.scope, rules.chunking, &self.job.ctx)?;
                let files = Some(Box::new(SafeRoot::open(folder)?) as Box<dyn FileTree>);
                Ok(Loaded { list, files, signatures: None, claims: Vec::new(), complete: true })
            }
            Side::Item(id) => {
                let item = items::find(engine, *id)?;
                let here = self.here(&item)?;
                let list = here.current(engine, &item)?;
                of_item(here, list)
            }
            Side::Version(id, build) => {
                let item = items::find(engine, *id)?;
                let list = list_of(engine, &item, *build)?;
                of_item(self.here(&item)?, list)
            }
            Side::List(file) => {
                let mut list = udm_manifest::file_list::read(file)?;
                let signatures = list.sections.remove(SIGNATURES).and_then(|bytes| {
                    let signatures: Option<SignatureSet> = postcard::from_bytes(&bytes).ok();
                    signatures.filter(|signatures| signatures.validate().is_ok())
                });
                let (list, claims) = (Arc::new(list.manifest), list.claims);
                Ok(Loaded { list, files: None, signatures, claims, complete: false })
            }
        }
    }
}

fn claims(engine: &Inner, id: Option<CollectionId>, build: BuildId) -> Result<Vec<VersionClaim>> {
    match id {
        Some(id) => claims_for_others(engine, id, build),
        None => Ok(Vec::new()),
    }
}

/// The name and the notes that the user has given the new version.
fn typed(request: &CreatePatch) -> (Option<&str>, Option<&str>) {
    let label = request.label.as_deref().map(str::trim).filter(|label| !label.is_empty());
    (label, Some(request.notes.trim()).filter(|notes| !notes.is_empty()))
}

/// The newest signed release of a version by somebody who may publish it.
///
/// Whoever gets the patch believes a signature before anything else. So a
/// release that gives another name or other notes than the user has typed now
/// stays out, together with what it says about the order of versions: nobody
/// would ever see the words that were meant for them.
fn release(
    engine: &Inner,
    id: Option<CollectionId>,
    build: BuildId,
    request: &CreatePatch,
) -> Result<Option<SignedBytes>> {
    let Some(id) = id else { return Ok(None) };
    let (label, notes) = typed(request);
    for release in engine.db.releases(id, 0, 1000)?.into_iter().rev().filter(|release| release.build == build) {
        if !sharing::may_publish(engine, id, release.publisher)? {
            continue;
        }
        let Ok(verified) = verify_release(&release.signed, now_unix()) else { continue };
        let record = verified.record();
        let other_name = label.zip(record.version_name.as_deref()).is_some_and(|(typed, signed)| typed != signed);
        let signed_notes = record.notes.trim();
        let other_notes = notes.is_some_and(|typed| !signed_notes.is_empty() && typed != signed_notes);
        return Ok((!other_name && !other_notes).then_some(release.signed));
    }
    Ok(None)
}

/// What the user says about the new version, then what is recorded about both. The
/// patch says nothing else about what was typed for it: a release of the same
/// second would win over it.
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
    let (label, notes) = typed(request);
    let mut claims: Vec<VersionClaim> = label
        .map(|label| said(VersionFact::Name(label.to_owned())))
        .into_iter()
        .chain(notes.map(|notes| said(VersionFact::Notes(notes.to_owned()))))
        .collect();
    for claim in &claims {
        claim.fact.validate().map_err(|error| refuse(error.to_string()))?;
    }
    let typed: Vec<Field> = claims.iter().map(|claim| field_of(&claim.fact)).collect();
    let recorded = stored.into_iter().filter(|claim| claim.build == base || claim.build == target);
    claims.extend(recorded.filter(|claim| claim.build != target || !typed.contains(&field_of(&claim.fact))));
    claims.truncate(MAX_CLAIMS);
    Ok(claims)
}

fn create(
    engine: &Arc<Inner>,
    request: &CreatePatch,
    new: &Side,
    old: &Side,
    output: &Path,
    job: &JobContext,
) -> Result<JobOutcome> {
    let mut rules = rules(engine, new, old)?;
    let _disk = job.disk()?;
    // Reading each side, then comparing and packing what differs.
    let packing = Step::new(4.0, &[(Phase::Compressing, 3.0), (Phase::Compressing, 1.0)]);
    job.plan(vec![Step::one(1.0, Phase::Scanning), Step::one(1.0, Phase::Scanning), packing]);
    let mut loader = Loader { engine, job, looked_at: Vec::new() };
    // A folder is cut as the other side is, or less of it would be found again.
    let old_first = matches!(new, Side::Folder(_));
    let (first, second) = if old_first { (old, new) } else { (new, old) };
    let first = loader.load(first, &rules)?;
    rules.chunking = first.list.chunking;
    job.step(1);
    let second = loader.load(second, &rules)?;
    let (new_side, old_side) = if old_first { (second, first) } else { (first, second) };
    let (base, target) = (old_side.list.build_id(), new_side.list.build_id());
    if base == target {
        return Ok(JobOutcome::NothingToPatch);
    }
    let Some(target_files) = new_side.files.as_deref().filter(|_| new_side.complete) else {
        return Err(incomplete(engine, new, target)?);
    };
    // The item whose release and identity the patch carries, and the one that
    // knows the old version.
    let (item, old_item) = (new.item().or(old.item()), old.item().or(new.item()));
    let stored =
        old_side.claims.into_iter().chain(claims(engine, old_item, base)?).chain(claims(engine, item, target)?);
    let data = match (&old_side.files, &old_side.signatures) {
        (Some(files), _) => OldData::Files(files.as_ref()),
        (None, Some(signatures)) => OldData::Signatures(signatures),
        (None, None) => OldData::None,
    };
    let inputs = PatchInputs {
        base: &old_side.list,
        target: &new_side.list,
        target_files,
        old: data,
        effort: match request.preset {
            Preset::Fast => Effort::Fast,
            Preset::Balanced => Effort::Balanced,
            Preset::MaximumSavings => Effort::Maximum,
        },
        claims: all_claims(request, base, target, stored)?,
        release: release(engine, item, target, request)?,
        collection: item,
    };
    job.step(2);
    let report = udm_patch::create(inputs, output, &job.ctx).map_err(|error| match &error {
        Error::Io { source, .. } if source.kind() == std::io::ErrorKind::AlreadyExists => taken(),
        _ => error,
    })?;
    let stats = report.stats;
    Ok(JobOutcome::PatchCreated(PatchSummary {
        path: output.to_owned(),
        patch_bytes: report.bytes,
        full_size: new_side.list.total_size(),
        changed_files: stats.added_files + stats.modified_files + stats.moved_files + stats.removed_files,
    }))
}

/// Why the new version cannot be read in full. Trying again would not help, nor
/// would waiting for other devices: a patch is made of what is here.
fn incomplete(engine: &Inner, new: &Side, build: BuildId) -> Result<Error> {
    let installed = match new.item() {
        Some(id) => items::find(engine, id)?.installation.base_build == Some(build),
        None => false,
    };
    Ok(refuse(if installed {
        "files of this version were changed or removed in its folder; put them back first"
    } else {
        "not all files of that version are on this computer"
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use udm_api::Backend;
    use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};

    use super::*;
    use crate::testing::TestEngine;

    fn tree(seed: u64) -> Tree {
        Tree::new().file("a.bin", random_bytes(seed, 200_000)).file("b.txt", "the same")
    }

    /// A job that has the disk until it is told to end.
    fn use_disk(t: &TestEngine) -> mpsc::Sender<()> {
        let ((go, wait), (tell, has_it)) = (mpsc::channel(), mpsc::channel());
        jobs::start(t.inner(), JobSpec::new(JobKind::Check, "Other"), move |_, job| {
            let _disk = job.disk()?;
            tell.send(()).unwrap();
            wait.recv().unwrap();
            Ok(JobOutcome::Done)
        });
        has_it.recv().unwrap();
        go
    }

    #[test]
    fn neither_side_can_be_changed_while_a_patch_is_made() {
        let t = TestEngine::new();
        let (one, two) = (t.folder("One", &tree(1)), t.folder("Two", &tree(2)));
        let (first, second) = (t.add(&one), t.add(&two));
        let outside = t.folder("Outside", &tree(3));
        let version = |item, seed| (item, tree(seed).manifest(TEST_CHUNKING).build_id());
        let known = |(item, build)| PatchBase::KnownVersion { item, build };
        let target = |(item, build)| PatchTarget::KnownVersion { item, build };
        let sides = [
            (target(version(first, 1)), known(version(second, 2)), [&one, &two]),
            (PatchTarget::Folder(two.clone()), PatchBase::OldFolder(outside.clone()), [&two, &outside]),
            (PatchTarget::Folder(outside.clone()), PatchBase::OldFolder(one.clone()), [&outside, &one]),
        ];
        for (number, (new, base, held)) in sides.into_iter().enumerate() {
            let request = CreatePatch {
                new,
                base,
                output: t.path(&format!("{number}.udmpatch")),
                preset: Preset::Fast,
                label: None,
                notes: String::new(),
            };
            // Two others keep the disk busy, so that it cannot be done too early.
            let others = [use_disk(&t), use_disk(&t)];
            // Nothing can use the folders from the moment it is asked for.
            let job = t.engine.create_patch(request).unwrap();
            for folder in held {
                assert!(jobs::hold(t.inner(), folder).is_none(), "{number}: {} is free", folder.display());
            }
            others.iter().for_each(|go| go.send(()).unwrap());
            let done = t.done(job);
            assert!(matches!(done, JobOutcome::PatchCreated(_)), "{number}: {done:?}");
            for folder in held {
                assert!(jobs::hold(t.inner(), folder).is_some(), "{number}: {} stays in use", folder.display());
            }
        }
    }

    #[test]
    fn a_folder_that_was_moved_before_its_turn_came_is_not_used() {
        let t = TestEngine::new();
        let id = t.add(&t.folder("One", &tree(1)));
        let held = t.inner().clone();
        let spec = JobSpec::new(JobKind::CreatePatch, "One");
        let elsewhere = vec![(id, t.path("Earlier"))];
        let job = jobs::start(&held, spec, move |engine, job| {
            settle(engine, &elsewhere, job)?;
            Ok(JobOutcome::Done)
        });
        let udm_api::JobState::Failed(failure) = t.finish(job) else { panic!("it was used") };
        assert_eq!(failure.kind, ErrorKind::SourceChanged);
    }
}
