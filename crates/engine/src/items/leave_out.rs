//! Leaving out what a program writes for itself, without taking the folder as a
//! new version: the installed version loses the files that the new rules leave
//! out, keeps what is known about it, and everything else that differs stays
//! different. Taking it back brings that version back exactly. No file in the
//! folder is touched.
//!
//! The file lists of before and after stand for the same version. Only the one
//! that is recorded is shown and counted as kept; the other one keeps what is
//! stored for it as long as this can be taken back (`notes::replace`).

use std::sync::Arc;

use udm_core::scope::{ScopeMatcher, TrackedScope};
use udm_core::version::{BuildRelation, describe};
use udm_core::{BuildId, CollectionId, Error, ErrorKind, Manifest, Result, VersionClaim};
use udm_storage::VersionEvent;

use super::record::{Cause, NewState, record_state, with_files};
use super::{ItemRecord, applied, base, find, given, notes, observe, scan};
use crate::differences::Differences;
use crate::jobs::{self, JobContext, JobSpec, Step};
use crate::{Inner, keeping, sharing, update};

/// Queues the job that leaves out `patterns`, which replace the folder's rules.
/// Given the rules that were there before the last time, while nothing was
/// recorded since, it takes that back instead.
pub(crate) fn start(engine: &Arc<Inner>, id: CollectionId, patterns: Vec<String>) -> Result<udm_api::JobId> {
    let item = find(engine, id)?;
    let scope = TrackedScope { only: item.installation.scope.only.clone(), exclude: patterns };
    scope.validate().map_err(|error| Error::new(ErrorKind::NotPossible, error.to_string()))?;
    let spec = JobSpec::new(udm_api::JobKind::Scan, &item.collection.name).about(id).folder(item.root());
    let spec = spec.retry({
        let patterns = scope.exclude.clone();
        move |engine| start(engine, id, patterns.clone())
    });
    Ok(jobs::start(engine, spec, move |engine, job| {
        update::settle_pending(engine, id, job)?;
        let item = find(engine, id)?;
        super::check_usable(engine, &item)?;
        scan::check_present(&item)?;
        job.plan(vec![Step::one(1.0, udm_api::Phase::Scanning)]);
        run(engine, &item, scope, job)?;
        observe::watch(engine, &find(engine, id)?);
        sharing::rules_changed(engine, id);
        Ok(udm_api::JobOutcome::Done)
    }))
}

/// What the rules were and what was recorded before and after, to take it back.
struct Change {
    state: NewState,
    claims: Vec<VersionClaim>,
    relations: Vec<BuildRelation>,
    scope: TrackedScope,
}

fn run(engine: &Inner, item: &ItemRecord, scope: TrackedScope, job: &JobContext) -> Result<()> {
    let id = item.id();
    let installation = &item.installation;
    let missing = || Error::new(ErrorKind::NotPossible, "this folder has not been scanned yet");
    let (before_base, before_applied) = (installation.base_build, installation.applied_build);
    let undo = notes::left_out(engine, installation.id).filter(|undo| {
        undo.exclude == scope.exclude && Some(undo.after.0) == before_base && Some(undo.after.1) == before_applied
    });
    let old_base = base(engine, item)?.ok_or_else(missing)?;
    let old_applied = applied(engine, item)?.ok_or_else(missing)?;
    let own = notes::own_files(engine, installation.id, old_applied.build_id());
    let gave = given(engine, item)?.ok_or_else(missing)?;
    let undo = match undo {
        Some(undo) => earlier_state(engine, item, &undo, [&old_base, &old_applied, &gave])?.map(|state| (undo, state)),
        None => None,
    };
    if undo.is_none() && scope == installation.scope {
        // Asked for twice. Nothing changes, and it can still be taken back.
        return Ok(());
    }

    let mut ruled = item.clone();
    ruled.installation.scope = scope.clone();
    let rules = ruled.rules()?;
    let (undo, change) = match undo {
        Some((undo, state)) => (Some(undo), Change { state, claims: Vec::new(), relations: Vec::new(), scope }),
        None => {
            // What an add-on brought or replaced stays, so that it can be
            // switched off.
            let theirs = Differences::between(&old_base, &gave);
            let without = |list: &Manifest, rules: &ScopeMatcher| {
                let files =
                    list.files.iter().filter(|file| rules.is_tracked(&file.path) || theirs.contains(&file.path));
                Manifest::new(list.chunking, files.cloned().collect(), list.empty_dirs.clone()).map(Arc::new)
            };
            let new_base = without(&old_base, &rules)?;
            // What was a version already may have a name of its own.
            let named = describe(new_base.build_id(), &engine.db.claims(id, new_base.build_id())?).title().is_some();
            let claims = if named { Vec::new() } else { engine.db.claims(id, old_base.build_id())? };
            let claims = claims.into_iter().map(|claim| VersionClaim { build: new_base.build_id(), ..claim }).collect();
            let relations = carried(engine, id, old_base.build_id(), new_base.build_id())?;
            let state = NewState {
                applied: without(&old_applied, &rules)?,
                given: without(&gave, &rules)?,
                base: new_base,
                profile: installation.active_profile,
            };
            (None, Change { state, claims, relations, scope })
        }
    };
    let Change { state, claims, relations, scope } = change;

    // Everything that takes time comes before anything is written, so that
    // cancelling leaves all as it was.
    let disk = job.disk()?;
    let versions = state.base.files.iter().chain(&state.applied.files);
    let tracked = rules.including(versions.map(|file| &file.path));
    let found = scan::read(engine, item.root(), &tracked, installation.chunking, &job.ctx)?;
    // From here on nobody notices what happens to the files that are left out.
    keeping::before_recording(engine, item, &old_applied, &found, &job.ctx)?;
    drop(disk);
    job.ctx.check()?;

    let (old, new) = (old_base.build_id(), state.base.build_id());
    let after = (new, state.applied.build_id());
    let mut saved = item.installation.clone();
    let earlier = std::mem::replace(&mut saved.scope, scope);
    let is_pinned = |build| -> Result<bool> {
        Ok(engine.db.kept_versions(id)?.iter().any(|kept| kept.build == build && kept.pinned))
    };
    let pinned = is_pinned(old)?;
    let was_version = match engine.db.known_version(id, new)? {
        Some(_) if !notes::replaced(engine, installation.id).contains(&new) => Some(is_pinned(new)?),
        _ => None,
    };
    let remembered = match &undo {
        Some(_) => None,
        None => Some(notes::LeftOut {
            exclude: earlier.exclude,
            before: (old, old_applied.build_id()),
            gave: gave.build_id(),
            after,
            beside: was_version,
            pinned,
        }),
    };
    // Right on either side of a crash: both speak about builds.
    notes::set_left_out(engine, installation.id, remembered)?;
    // The version that has been one of its own keeps the pin it had then.
    let own_again = undo.as_ref().and_then(|undo| undo.beside);
    let pin_moves = match (&undo, own_again) {
        (Some(undo), Some(_)) => undo.pinned,
        _ => pinned,
    };
    notes::replace(engine, installation.id, old, new, own_again.is_some())?;
    record_state(engine, id, &state, Cause::Scanned { claims }, || {
        engine.db.save_installation(&saved)?;
        if !relations.is_empty() {
            engine.db.relate_all(id, relations)?;
        }
        if old == new {
            return Ok(());
        }
        // Taken back, or once a version already, it has dates of its own.
        if undo.is_none() && was_version.is_none() {
            same_dates(engine, id, old, new)?;
        }
        if pin_moves {
            engine.db.keep_version(id, new, true)?;
            if own_again != Some(true) {
                engine.db.keep_version(id, old, false)?;
            }
        }
        Ok(())
    })?;
    // The user's own files beside the version stay theirs.
    notes::expect(engine, installation.id, Some(after.1), after.1, own.into_iter().collect())?;
    // What still differs.
    scan::note_found(engine, &find(engine, id)?, &found)
}

/// What was recorded before something was left out. Only the list of the version
/// itself is kept. What its add-ons made of it follows from `now`, the lists of
/// the same three things as they are recorded: what an add-on touches was not
/// left out. `None` if that does not lead to exactly what was there. Then the
/// files are included again like any others.
fn earlier_state(
    engine: &Inner,
    item: &ItemRecord,
    undo: &notes::LeftOut,
    [now_base, now_applied, now_given]: [&Manifest; 3],
) -> Result<Option<NewState>> {
    let Some(base) = super::manifest(engine, item, undo.before.0)? else { return Ok(None) };
    let left_out: Vec<_> = base.files.iter().filter(|file| now_base.file(&file.path).is_none()).cloned().collect();
    let with = |list: &Manifest, wanted: BuildId| {
        let files = list.files.iter().chain(&left_out).cloned().collect();
        let whole = with_files(list, list.chunking, files).ok();
        whole.filter(|whole| whole.build_id() == wanted).map(Arc::new)
    };
    let (Some(applied), Some(given)) = (with(now_applied, undo.before.1), with(now_given, undo.gave)) else {
        return Ok(None);
    };
    Ok(Some(NewState { base, profile: item.installation.active_profile, applied, given }))
}

/// `new` has been here since `old` was.
fn same_dates(engine: &Inner, id: CollectionId, old: BuildId, new: BuildId) -> Result<()> {
    let Some(known) = engine.db.known_version(id, old)? else { return Ok(()) };
    engine.db.record_version(id, new, VersionEvent::Seen, known.first_seen)?;
    match known.installed {
        Some(installed) => engine.db.record_version(id, new, VersionEvent::Installed, installed),
        None => Ok(()),
    }
}

/// What is known about the order of `old`, said about `new` as well.
fn carried(engine: &Inner, id: CollectionId, old: BuildId, new: BuildId) -> Result<Vec<BuildRelation>> {
    let (graph, _) = engine.db.version_graph(id)?;
    let swap = |build| if build == old { new } else { build };
    let about = graph.relations().iter().filter(|relation| relation.subject == old || relation.object == old);
    Ok(about
        .map(|relation| BuildRelation {
            subject: swap(relation.subject),
            object: swap(relation.object),
            ..relation.clone()
        })
        .filter(|relation| relation.subject != relation.object)
        .collect())
}
