//! Leaving out what a program writes for itself, without taking the folder as a
//! new version: the installed version loses the files that the new rules leave
//! out, keeps what is known about it, and everything else that differs stays
//! different. Taking it back brings that version back exactly. No file in the
//! folder is touched.

use std::sync::Arc;

use udm_core::scope::{ScopeMatcher, TrackedScope};
use udm_core::version::BuildRelation;
use udm_core::{BuildId, CollectionId, Error, ErrorKind, Manifest, Result, VersionClaim};

use super::record::{Cause, NewState, record_state};
use super::{ItemRecord, applied, base, find, given, notes, observe, scan};
use crate::jobs::{self, JobContext, JobSpec, Step};
use crate::{Inner, sharing, update};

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
        job.plan(vec![Step::one(1.0, udm_api::Phase::Scanning)]);
        let (changed, build) = run(engine, &item, scope, job)?;
        observe::watch(engine, &find(engine, id)?);
        sharing::rules_changed(engine, id);
        Ok(udm_api::JobOutcome::Scanned { changed, build })
    }))
}

/// What the rules were and what was recorded before and after, to take it back.
struct Change {
    state: NewState,
    claims: Vec<VersionClaim>,
    relations: Vec<BuildRelation>,
    scope: TrackedScope,
}

fn run(engine: &Inner, item: &ItemRecord, scope: TrackedScope, job: &JobContext) -> Result<(bool, BuildId)> {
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
    let gave_build = super::given_build(engine, item, old_applied.build_id());

    let (change, gave) = match &undo {
        Some(undo) => {
            let stored = |build| {
                super::manifest(engine, item, build)?
                    .ok_or_else(|| Error::new(ErrorKind::Database, "the earlier file list is no longer here"))
            };
            let state = NewState {
                base: stored(undo.before.0)?,
                profile: installation.active_profile,
                applied: stored(undo.before.1)?,
            };
            let gave = stored(undo.gave)?;
            (Change { state, claims: Vec::new(), relations: Vec::new(), scope }, gave)
        }
        None => {
            let mut rules = item.clone();
            rules.installation.scope = scope.clone();
            let rules = rules.rules()?;
            // What an add-on brought or replaced stays, so that it can be
            // switched off.
            let keeps = |path: &udm_core::RelPath| {
                gave.file(path).map(|file| file.hash) != old_base.file(path).map(|file| file.hash)
            };
            let without = |list: &Manifest, rules: &ScopeMatcher| {
                let files = list.files.iter().filter(|file| rules.is_tracked(&file.path) || keeps(&file.path));
                Manifest::new(list.chunking, files.cloned().collect(), list.empty_dirs.clone()).map(Arc::new)
            };
            let new_base = without(&old_base, &rules)?;
            let claims = engine.db.claims(id, old_base.build_id())?;
            let claims = claims.into_iter().map(|claim| VersionClaim { build: new_base.build_id(), ..claim }).collect();
            let relations = carried(engine, id, old_base.build_id(), new_base.build_id())?;
            let new_gave = without(&gave, &rules)?;
            let state = NewState {
                applied: without(&old_applied, &rules)?,
                base: new_base,
                profile: installation.active_profile,
            };
            (Change { state, claims, relations, scope }, new_gave)
        }
    };
    job.ctx.check()?;

    let Change { state, claims, relations, scope } = change;
    let after = (state.base.build_id(), state.applied.build_id());
    let mut saved = item.installation.clone();
    let earlier = std::mem::replace(&mut saved.scope, scope);
    super::remember_given(engine, item, &state.applied, &gave)?;
    let build = record_state(engine, id, &state, Cause::Scanned { claims }, || engine.db.save_installation(&saved))?;
    if !relations.is_empty() {
        engine.db.relate_all(id, relations)?;
    }
    // The user's own files beside the version stay theirs.
    notes::expect(engine, installation.id, Some(after.1), after.1, own.into_iter().collect())?;
    let taken_back = undo.is_some();
    let remembered = (!taken_back).then(|| notes::LeftOut {
        exclude: earlier.exclude,
        before: (old_base.build_id(), old_applied.build_id()),
        gave: gave_build,
        after,
    });
    notes::set_left_out(engine, installation.id, remembered)?;
    notes::replace(engine, installation.id, old_base.build_id(), after.0)?;
    // What still differs.
    let item = find(engine, id)?;
    scan::read_folder(engine, &item, &job.ctx)?;
    Ok((Some(build) != before_base, build))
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
