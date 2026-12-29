//! What an update would do. Changes nothing on disk.

use std::collections::HashMap;
use std::sync::Arc;

use udm_api::{
    ChangeList, Conflict, ConflictReason, DiskNeeds, PreviewId, Relationship, UpdatePreview, UpdateSource, VersionLabel,
};
use udm_core::package::is_protected_component;
use udm_core::scope::TrackedScope;
use udm_core::version::VersionGraph;
use udm_core::{
    BuildId, CollectionId, ContentHash, Error, ErrorKind, FileEntry, Manifest, RelPath, Result, UpdatePlan,
};
use udm_transactions::{Preflight, managed_base, preflight};

use super::sources::{Needs, is_reachable};
use super::{disk, recovery, speeds};
use crate::items;
use crate::jobs::JobContext;
use crate::patches::Statements;
use crate::target::{self, Target};
use crate::{Inner, versions};

/// Paths listed by name in each change list.
const EXAMPLES: usize = 200;

/// A preview that can be installed: what was shown, and what it was made from.
pub(super) struct Prepared {
    pub preview: UpdatePreview,
    pub target: Target,
    /// The part of the folder that the update is responsible for.
    pub managed: Arc<Manifest>,
    /// What the folder should hold now, against which changes by the user are
    /// noticed. For a folder outside the library, what the patch tells.
    pub installed: Option<Arc<Manifest>>,
    pub plan: Arc<UpdatePlan>,
    pub conflicts: Vec<udm_transactions::Conflict>,
    /// The version that is replaced, if the update replaces one.
    pub previous: Option<BuildId>,
    /// What the folder was known to hold when the preview was made.
    pub on_disk: Option<BuildId>,
}

pub(super) enum Computed {
    /// Identical content: there is nothing to install.
    Same(Box<UpdatePreview>),
    Changes(Box<Prepared>),
}

/// The folder as it is now; an empty list for one that does not exist yet.
pub(super) fn read_folder(engine: &Inner, target: &Target, job: &JobContext) -> Result<Arc<Manifest>> {
    if !target.root.exists() {
        return Ok(Arc::new(Manifest::empty(target.chunking)));
    }
    match &target.item {
        Some(item) => items::scan::read_folder(engine, item, &job.ctx),
        None => {
            let scope = TrackedScope::everything().compile()?;
            items::scan::read(engine, &target.root, &scope, target.chunking, &job.ctx)
        }
    }
}

/// What was in a folder that was never recorded: the version the patch was made
/// for. If its file list is not known here, the patch has to say itself what was
/// there, which it can when nothing was changed since; otherwise at least which
/// files it removes.
fn told_by_patch(engine: &Inner, found: &Manifest, target: &Target) -> Result<Option<Arc<Manifest>>> {
    let Some(patch) = &target.patch else { return Ok(None) };
    if let Some(base) = engine.db.manifest(patch.header().base, None)? {
        return Ok(Some(Arc::new(base)));
    }
    let removals: HashMap<&RelPath, ContentHash> =
        patch.base_plan().removals.iter().map(|removal| (&removal.path, removal.expected)).collect();
    let of = |keep: &dyn Fn(&FileEntry) -> bool| {
        let files = found.files.iter().filter(|file| keep(file)).cloned().collect();
        Manifest::new(found.chunking, files, Vec::new())
    };
    let whole = of(&|file| target.applied.file(&file.path).is_some() || removals.contains_key(&file.path))?;
    let list = if whole.build_id() == patch.header().base {
        whole
    } else {
        // Removed without asking only where the content is the expected one.
        of(&|file| removals.get(&file.path) == Some(&file.hash))?
    };
    Ok((!list.files.is_empty()).then(|| Arc::new(list)))
}

/// The item an update is for, if it is one of the library.
fn item_of(engine: &Inner, source: &UpdateSource) -> Result<Option<CollectionId>> {
    Ok(match source {
        UpdateSource::Version { item, .. } | UpdateSource::Profile { item, .. } | UpdateSource::Restore { item } => {
            Some(*item)
        }
        UpdateSource::Patch { folder, .. } => items::at(engine, folder)?.map(|item| item.id()),
    })
}

pub(super) fn compute(engine: &Arc<Inner>, source: &UpdateSource, job: &JobContext) -> Result<Computed> {
    if let Some(id) = item_of(engine, source)? {
        recovery::settle_pending(engine, id, job)?;
    }
    let mut target = target::resolve(engine, source, job)?;
    let permit = job.disk()?;
    let found = read_folder(engine, &target, job)?;
    let installed = match &target.item {
        Some(_) => target.installed.clone(),
        None => told_by_patch(engine, &found, &target)?,
    };
    let managed = Arc::new(managed_base(&found, installed.as_deref(), &target.applied)?);
    let switches = matches!(source, UpdateSource::Profile { .. });
    if switches {
        target.only_switch(&managed)?;
    }

    let recorded = target.item.as_ref().and_then(|item| item.installation.base_build);
    let to = target.base.build_id();
    let from = recorded.unwrap_or_else(|| match (&installed, &target.patch) {
        (Some(installed), Some(patch)) if installed.build_id() == patch.header().base => patch.header().base,
        _ => managed.build_id(),
    });
    // A new or empty folder holds no version that could be named.
    let from_label = match recorded {
        None if found.files.is_empty() => None,
        _ => Some(label(engine, &target, from, &[])?),
    };
    let said = target.said.as_ref().map(Statements::all).unwrap_or_default();
    let to_label = label(engine, &target, to, &said)?;

    let brings_a_version = matches!(source, UpdateSource::Version { .. } | UpdateSource::Patch { .. });
    let applied = target.applied.build_id();
    // Local changes and a changed profile are not reasons to install the version
    // again: undoing the former and applying the latter are asked for as such.
    // A folder that happens to hold another version than the recorded one is
    // still to be recorded, with the files that its add-ons hide.
    let is_there = match recorded {
        Some(installed) => installed == to,
        None => managed.build_id() == applied,
    };
    if brings_a_version && is_there {
        return Ok(Computed::Same(Box::new(nothing(source, &target, from_label, to_label))));
    }
    if brings_a_version {
        refuse_protected(engine, &target, installed.as_deref(), &managed)?;
    }

    let reachable = is_reachable(&target.peers);
    let mut plan = self::plan(&target, &managed)?;
    let mut needs = Needs::of(engine, &target, &managed, &plan)?;
    let mut not_restored = Vec::new();
    // Turning add-ons off has to work, also when an original is lost.
    if switches && !reachable && !needs.remote.is_empty() {
        not_restored = target.leave_as_found(&managed, &needs.remote)?;
        plan = self::plan(&target, &managed)?;
        needs = Needs::of(engine, &target, &managed, &plan)?;
    }
    let room = room(engine, &target, installed.as_deref(), &managed, &plan)?;
    job.ctx.check()?;

    if target.patch.is_some() && !reachable && !needs.remote.is_empty() {
        let message = "this patch was made for a different version and does not contain everything yours needs";
        return Err(Error::new(ErrorKind::IncompatibleBase, message));
    }
    let previous = recorded.filter(|previous| *previous != to);
    let history = disk::history(engine, &target, &managed, previous)?;
    drop(permit);
    let downloads = needs.downloads(reachable);
    let download_bytes: u64 = downloads.iter().map(|blob| u64::from(blob.len)).sum();
    let needed: u64 = plan.needed_blobs().iter().map(|blob| u64::from(blob.len)).sum();

    let relationship = relationship(engine, &target, to, from)?;
    let changes = udm_manifest::diff(&managed, &target.files);
    let new = |path: &RelPath| target.files.file(path).map_or(0, |file| file.size);
    let old = |path: &RelPath| managed.file(path).map_or(0, |file| file.size);
    let dropped = target
        .dropped
        .iter()
        .map(|id| Ok(engine.db.package(*id)?.map_or_else(|| "An add-on".to_owned(), |package| package.name)));
    let conflicts = room.conflicts.iter().map(|conflict| Conflict {
        path: conflict.path.clone(),
        reason: match conflict.reason {
            udm_transactions::ConflictReason::ModifiedLocally => ConflictReason::ModifiedLocally,
            udm_transactions::ConflictReason::UntrackedInTheWay => ConflictReason::UntrackedInTheWay,
        },
    });
    let added = change_list(changes.added.iter(), new);
    let modified = change_list(changes.modified.iter(), new);
    let moved = change_list(changes.moved.iter().map(|(_, to)| to), new);
    // A switch is about its own files, not about the whole folder.
    let full_size = if switches { added.bytes + modified.bytes + moved.bytes } else { target.applied.total_size() };
    let preview = UpdatePreview {
        id: PreviewId(0),
        source: source.clone(),
        item_name: target.item_name.clone(),
        from: from_label,
        to: to_label,
        relationship,
        notes: target.notes.clone(),
        sources: if download_bytes > 0 { target.peers.clone() } else { Vec::new() },
        download_bytes,
        full_size,
        reused_bytes: full_size.saturating_sub(needed),
        estimated_seconds: speeds::measured(engine).estimate(download_bytes, plan.stats.staging_bytes),
        disk: disk::needs(engine, &target, &plan, &room, download_bytes, &history)?,
        added,
        modified,
        removed: change_list(changes.removed.iter(), old),
        moved,
        not_restored: ChangeList {
            count: not_restored.len() as u64,
            bytes: not_restored.iter().map(|(_, size)| size).sum(),
            examples: not_restored.into_iter().map(|(path, _)| path).take(EXAMPLES).collect(),
        },
        dropped_packages: dropped.collect::<Result<_>>()?,
        conflicts: conflicts.collect(),
        blocked_by: room.blocked_by,
        keep_previous_default: history.keep_by_default,
        unavailable_bytes: if reachable { 0 } else { download_bytes },
    };
    let on_disk = target.item.as_ref().and_then(|item| versions::measure::folder_content(engine, Some(item)));
    Ok(Computed::Changes(Box::new(Prepared {
        preview,
        target,
        managed,
        installed,
        plan: Arc::new(plan),
        conflicts: room.conflicts,
        previous,
        on_disk,
    })))
}

/// The patch's own instructions where they apply. What the patch lacks for the
/// files that are here is left to the store and other devices. With add-ons on,
/// some files are not what the patch gives; those are planned from what is at
/// hand.
fn plan(target: &Target, managed: &Manifest) -> Result<UpdatePlan> {
    let Some(patch) = &target.patch else { return udm_delta::plan(managed, &target.files) };
    let patched = patch.plan_with_others(managed)?;
    if target.applied.build_id() == target.base.build_id() {
        return Ok(patched);
    }
    let mut plan = udm_delta::plan(managed, &target.applied)?;
    let hash = |list: &Manifest, path: &RelPath| list.file(path).map(|file| file.hash);
    for file in &mut plan.files {
        let found = patched.files.binary_search_by(|other| other.path().cmp(file.path()));
        if let Ok(at) = found
            && hash(&target.applied, file.path()) == hash(&target.base, file.path())
        {
            file.clone_from(&patched.files[at]);
        }
    }
    plan.stats = udm_delta::stats(&plan, managed, &target.applied);
    Ok(plan)
}

/// How the new version compares with the present one, from what people and signed
/// releases say about their order and from nothing else.
fn relationship(engine: &Inner, target: &Target, to: BuildId, from: BuildId) -> Result<Relationship> {
    if from == to {
        return Ok(Relationship::Same);
    }
    let Some(item) = &target.item else { return Ok(Relationship::Unknown) };
    let graph = engine.db.version_graph(item.id())?.0;
    let Some(said) = target.said.as_ref().filter(|said| !said.official.relations.is_empty()) else {
        return Ok(graph.relationship(to, from));
    };
    let relations = graph.relations().iter().chain(&said.official.relations).cloned().collect();
    Ok(VersionGraph::from_relations(relations).0.relationship(to, from))
}

fn label(engine: &Inner, target: &Target, build: BuildId, more: &[udm_core::VersionClaim]) -> Result<VersionLabel> {
    versions::label_with(engine, target.collection(), build, more)
}

fn nothing(source: &UpdateSource, target: &Target, from: Option<VersionLabel>, to: VersionLabel) -> UpdatePreview {
    let size = target.applied.total_size();
    UpdatePreview {
        id: PreviewId(0),
        source: source.clone(),
        item_name: target.item_name.clone(),
        from,
        to,
        relationship: Relationship::Same,
        notes: target.notes.clone(),
        sources: Vec::new(),
        download_bytes: 0,
        full_size: size,
        reused_bytes: size,
        estimated_seconds: None,
        disk: DiskNeeds::default(),
        added: ChangeList::default(),
        modified: ChangeList::default(),
        removed: ChangeList::default(),
        moved: ChangeList::default(),
        not_restored: ChangeList::default(),
        dropped_packages: Vec::new(),
        conflicts: Vec::new(),
        blocked_by: Vec::new(),
        keep_previous_default: false,
        unavailable_bytes: 0,
    }
}

fn change_list<'a>(paths: impl Iterator<Item = &'a RelPath>, size: impl Fn(&RelPath) -> u64) -> ChangeList {
    let mut list = ChangeList::default();
    for path in paths {
        list.count += 1;
        list.bytes += size(path);
        if list.examples.len() < EXAMPLES {
            list.examples.push(path.clone());
        }
    }
    list
}

/// Content from elsewhere never replaces, adds or removes files of licensing,
/// anti-cheat or platform protection in a folder that has content. Going back
/// to a version that this folder has held itself is the user's own content.
fn refuse_protected(engine: &Inner, target: &Target, installed: Option<&Manifest>, managed: &Manifest) -> Result<()> {
    if installed.is_none() && managed.files.is_empty() {
        return Ok(());
    }
    if let (Some(id), None) = (target.collection(), &target.patch) {
        let known = engine.db.known_version(id, target.base.build_id())?;
        if known.is_some_and(|known| known.installed.or(known.scanned).is_some()) {
            return Ok(());
        }
    }
    let changes = udm_manifest::diff(managed, &target.applied);
    let moved = changes.moved.iter().flat_map(|(from, to)| [from, to]);
    let mut touched = changes.added.iter().chain(&changes.modified).chain(&changes.removed).chain(moved);
    match touched.find(|path| is_protected_component(path)) {
        Some(path) => Err(Error::new(ErrorKind::ProtectedComponent, format!("the update would change {path}"))),
        None => Ok(()),
    }
}

/// Conflicts, running programs and space, without changing anything.
pub(super) fn room(
    engine: &Inner,
    target: &Target,
    installed: Option<&Manifest>,
    managed: &Manifest,
    plan: &UpdatePlan,
) -> Result<Preflight> {
    if target.root.is_dir() {
        return preflight(&target.root, installed, managed, &target.files, plan);
    }
    // A shared item before its first install: nothing to be in the way.
    Ok(Preflight {
        conflicts: Vec::new(),
        blocked_by: Vec::new(),
        staging_bytes: plan.stats.staging_bytes,
        final_change: i64::try_from(target.applied.total_size()).unwrap_or(i64::MAX),
        available: udm_platform::free_space(&disk::existing(engine, &target.root))?,
    })
}
