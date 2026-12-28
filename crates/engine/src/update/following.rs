//! Following a publisher: being told about a new version, or having it
//! installed when nothing about it needs a decision.

use std::sync::Arc;

use udm_api::{
    ConflictChoice, Event, FollowMode, Following, InstallRequest, InstallSummary, JobKind, JobOutcome, Relationship,
    UpdateSource,
};
use udm_core::{BuildId, CollectionId, DeviceId, Error, ErrorKind, JobId, Result};

use super::install;
use super::preview::{self, Computed};
use crate::jobs::{self, JobContext, JobSpec};
use crate::{Inner, items, sharing, versions};

/// Releases of one item looked at to find out whether another one replaces it.
const MAX_RELEASES: u32 = 1000;

pub(crate) fn follow(engine: &Inner, id: CollectionId, following: Following) -> Result<()> {
    items::find(engine, id)?;
    let following = match following.mode {
        FollowMode::Off => None,
        mode => Some(udm_storage::Following { publisher: following.publisher, install: mode == FollowMode::Install }),
    };
    if let Some(following) = following.filter(|following| following.install)
        && !sharing::may_publish(engine, id, following.publisher)?
    {
        let message = "versions can only be installed by themselves from somebody who may publish this item";
        return Err(Error::new(ErrorKind::Unauthorized, message));
    }
    items::change_collection(engine, id, |collection| collection.following = following)?;
    engine.emit(Event::ItemChanged(id));
    Ok(())
}

/// How the user follows `publisher`, if this version is one to hear about: not
/// the installed one or known to be older, and not replaced by a later release
/// of the same publisher, which is a matter of its own.
fn following(
    engine: &Inner,
    id: CollectionId,
    build: BuildId,
    publisher: DeviceId,
) -> Result<Option<udm_storage::Following>> {
    let Some(item) = items::lookup(engine, id)? else { return Ok(None) };
    let following = item.collection.following.filter(|following| following.publisher == publisher);
    let installed = item.installation.base_build;
    if following.is_none() || installed == Some(build) {
        return Ok(None);
    }
    let graph = engine.db.version_graph(id)?.0;
    if installed.is_some_and(|installed| matches!(graph.relationship(build, installed), Relationship::Older(_))) {
        return Ok(None);
    }
    let releases = engine.db.releases(id, 0, MAX_RELEASES)?;
    let replaced = releases
        .iter()
        .filter(|release| release.publisher == publisher)
        .any(|release| matches!(graph.relationship(release.build, build), Relationship::Newer(_)));
    Ok(following.filter(|_| !replaced))
}

/// For `sharing`, on any thread: a verified release by `publisher` arrived, for
/// the first time. Does nothing unless the user follows that publisher. The
/// build and its claims have been stored and its offer recorded.
///
/// Returns quickly. To install by itself it starts a job, and whenever that
/// needs a decision it falls back to telling the user.
pub(crate) fn release_arrived(
    engine: &Arc<Inner>,
    id: CollectionId,
    build: BuildId,
    publisher: DeviceId,
) -> Result<()> {
    let Some(following) = following(engine, id, build, publisher)? else { return Ok(()) };
    if !following.install || !sharing::may_publish(engine, id, publisher)? {
        return versions::announce(engine, id, build, publisher);
    }
    let item = items::find(engine, id)?;
    let spec = JobSpec::new(JobKind::Download, &item.collection.name).about(id).folder(item.root());
    // Working it out again is all a retry has to do: nothing was shown.
    let spec = spec.retry(move |engine| release_arrived_again(engine, id, build, publisher));
    start(engine, spec, id, build, publisher);
    Ok(())
}

fn release_arrived_again(engine: &Arc<Inner>, id: CollectionId, build: BuildId, publisher: DeviceId) -> Result<JobId> {
    if !following_still(engine, id, build, publisher)? {
        return Err(Error::new(ErrorKind::NotPossible, "you no longer follow this publisher for this version"));
    }
    let item = items::find(engine, id)?;
    let spec = JobSpec::new(JobKind::Download, &item.collection.name).about(id).folder(item.root());
    let spec = spec.retry(move |engine| release_arrived_again(engine, id, build, publisher));
    Ok(start(engine, spec, id, build, publisher))
}

fn start(engine: &Arc<Inner>, spec: JobSpec, id: CollectionId, build: BuildId, publisher: DeviceId) -> JobId {
    jobs::start(engine, spec, move |engine, job| {
        // The job may have waited for others that changed all of this.
        if !following_still(engine, id, build, publisher)? {
            return Ok(JobOutcome::Done);
        }
        match install_unasked(engine, id, build, job) {
            Ok(Unasked::Installed(summary)) => Ok(JobOutcome::Installed(summary)),
            Ok(Unasked::Nothing) => Ok(JobOutcome::Done),
            Ok(Unasked::AskFirst) => {
                versions::announce(engine, id, build, publisher)?;
                Ok(JobOutcome::Done)
            }
            Err(error) => {
                // Who cancelled it knows about the version.
                if error.kind() != ErrorKind::Cancelled {
                    versions::announce(engine, id, build, publisher)?;
                }
                Err(error)
            }
        }
    })
}

fn following_still(engine: &Inner, id: CollectionId, build: BuildId, publisher: DeviceId) -> Result<bool> {
    Ok(following(engine, id, build, publisher)?.is_some_and(|following| following.install)
        && sharing::may_publish(engine, id, publisher)?)
}

enum Unasked {
    Installed(InstallSummary),
    /// The folder has this content already.
    Nothing,
    /// Something about it is for the user to decide.
    AskFirst,
}

/// Installs a followed version if it is known to be newer and nothing else about
/// it needs the user.
fn install_unasked(engine: &Arc<Inner>, id: CollectionId, build: BuildId, job: &JobContext) -> Result<Unasked> {
    let source = UpdateSource::Version { item: id, build };
    let Computed::Changes(prepared) = preview::compute(engine, &source, job)? else { return Ok(Unasked::Nothing) };
    let preview = &prepared.preview;
    let is_clear = matches!(preview.relationship, Relationship::Newer(_))
        && preview.conflicts.is_empty()
        && preview.dropped_packages.is_empty()
        && preview.can_install(preview.keep_previous_default);
    if !is_clear {
        return Ok(Unasked::AskFirst);
    }
    let request = InstallRequest {
        preview: preview.id,
        keep_previous: preview.keep_previous_default,
        conflicts: ConflictChoice::Stop,
    };
    install::run(engine, &prepared, &request, job).map(Unasked::Installed)
}
