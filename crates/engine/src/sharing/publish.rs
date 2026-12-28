//! Sharing from here: what the share dialog shows, "Share my version", and taking
//! it back.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use udm_api::{
    Audience, Channel, Event, JobId, JobKind, JobOutcome, RelationChoice, SharePreview, ShareRequest, UnixTime,
    VersionEdit, VersionLabel,
};
use udm_core::release::ReleaseRecord;
use udm_core::version::{MetadataSource, VersionDescription, describe};
use udm_core::{
    BuildId, CalendarDate, CollectionId, Confidence, ContentHash, Error, ErrorKind, Manifest, OpContext, Phase,
    RelPath, Relationship, ReleaseId, Result, VersionClaim,
};
use udm_integrations::{DetectRequest, detect};
use udm_sharing::Action;
use udm_storage::{SharedWith, VersionEvent};

use super::worker::Task;
use super::{book, devices, enable, facts, friends, groups, identity, node, refresh, releases};
use crate::items::{self, ItemRecord};
use crate::jobs::{self, JobContext, JobSpec, Step};
use crate::{Inner, now_unix, versions};

const PAGE: u32 = 500;
/// Most versions this one can be said to follow.
const MAX_PREDECESSORS: usize = 64;
/// Parts of file names that suggest something private.
const PRIVATE_NAMES: [&str; 8] =
    ["password", "secret", "token", "credential", "wallet", "private", "savegame", "cookie"];
const PRIVATE_ENDINGS: [&str; 8] = [".sav", ".save", ".key", ".pem", ".pfx", ".env", ".log", ".dmp"];
/// Private names listed at most.
const MAX_SENSITIVE: usize = 100;

pub(super) fn audiences(engine: &Inner, id: CollectionId) -> Result<Vec<Audience>> {
    let shared = engine.db.shared_with(id)?;
    if shared.is_empty() {
        return Ok(Vec::new());
    }
    let groups = groups::states(engine)?;
    shared
        .into_iter()
        .map(|audience| {
            Ok(match audience {
                SharedWith::Friend(id) => Audience::Friend { id, name: versions::device_name(engine, id)? },
                SharedWith::Group(id) => {
                    let group = groups.iter().find(|group| group.id() == id);
                    Audience::Group { id, name: group.map_or_else(String::new, |group| group.name().to_owned()) }
                }
            })
        })
        .collect()
}

/// Everyone who can be chosen in the share dialog.
fn candidates(engine: &Inner) -> Result<Vec<Audience>> {
    let me = facts(engine)?.me;
    let groups = groups::states(engine)?.into_iter().filter(|group| group.role(me).is_some());
    let mut found: Vec<Audience> =
        groups.map(|group| Audience::Group { id: group.id(), name: group.name().to_owned() }).collect();
    let friends = devices(engine)?.into_iter().filter(|device| device.friend && !device.blocked);
    found.extend(friends.map(|device| Audience::Friend { id: device.id, name: device.name }));
    Ok(found)
}

pub(crate) fn looks_private(path: &RelPath) -> bool {
    let name = path.file_name().to_lowercase();
    PRIVATE_NAMES.iter().any(|part| name.contains(part)) || PRIVATE_ENDINGS.iter().any(|end| name.ends_with(end))
}

/// Files that differ, and the bytes that are not in the old version.
fn changes(old: &Manifest, new: &Manifest) -> (u64, u64) {
    let before: HashMap<&RelPath, ContentHash> = old.files.iter().map(|file| (&file.path, file.hash)).collect();
    let after: HashSet<&RelPath> = new.files.iter().map(|file| &file.path).collect();
    let different = new.files.iter().filter(|file| before.get(&file.path) != Some(&file.hash)).count();
    let removed = old.files.iter().filter(|file| !after.contains(&file.path)).count();
    let mut known: HashSet<ContentHash> = old.files.iter().flat_map(|f| &f.chunks).map(|c| c.hash).collect();
    let added = new.files.iter().flat_map(|file| &file.chunks).filter(|chunk| known.insert(chunk.hash));
    let bytes = added.map(|chunk| u64::from(chunk.len)).sum();
    ((different + removed) as u64, bytes)
}

/// The best date that can be offered: what is known, or what the folder itself
/// suggests.
fn suggested_date(
    engine: &Inner,
    item: &ItemRecord,
    build: BuildId,
) -> Result<Option<udm_core::version::Resolved<CalendarDate>>> {
    let mut claims = engine.db.claims(item.id(), build)?;
    if item.is_present() {
        let scope = item.rules()?;
        let path = item.path();
        let request = DetectRequest { path: &path, build, scope: Some(&scope), steam: None, now_unix: now_unix() };
        match detect(&request, &OpContext::detached()) {
            Ok(found) => claims.extend(found.claims),
            Err(error) => tracing::debug!(%error, "no date could be read from the folder"),
        }
    }
    Ok(describe(build, &claims).release_date)
}

/// What this version probably follows: what was shared last, otherwise what this
/// folder held most recently before it. Never one that is known to be newer.
fn predecessor(engine: &Inner, id: CollectionId, build: BuildId) -> Result<Option<BuildId>> {
    let graph = engine.db.version_graph(id)?.0;
    let possible = |before: &BuildId| {
        *before != build && matches!(graph.relationship(build, *before), Relationship::Unknown | Relationship::Newer(_))
    };
    let shared = book(engine).read(|records| records.last_shared.get(&id).copied())?;
    if let Some(shared) = shared.filter(possible) {
        return Ok(Some(shared));
    }
    let mut latest = None;
    let mut offset = 0;
    loop {
        let page = engine.db.known_versions(id, offset, PAGE)?;
        offset += page.len() as u32;
        let last = page.len() < PAGE as usize;
        for known in page.into_iter().filter(|known| possible(&known.build)) {
            // A launcher updates a folder without this app installing anything.
            latest = latest.max(known.installed.max(known.scanned).map(|at| (at, known.build)));
        }
        if last {
            return Ok(latest.map(|(_, build)| build));
        }
    }
}

pub(super) fn preview(engine: &Inner, id: CollectionId) -> Result<SharePreview> {
    let item = items::find(engine, id)?;
    let preparing = || Error::new(ErrorKind::NotPossible, "this item is still being prepared");
    let build = item.installation.base_build.ok_or_else(preparing)?;
    let version = versions::list(engine, id)?.into_iter().find(|version| version.build == build);
    let version = version.ok_or_else(preparing)?;
    let base = items::base(engine, &item)?.ok_or_else(preparing)?;
    let last = book(engine).read(|records| records.last_shared.get(&id).copied())?;
    let compared = match last {
        Some(last) => items::manifest(engine, &item, last)?.map(|old| changes(&old, &base)),
        None => None,
    };
    let suggested_predecessor: Option<VersionLabel> = match predecessor(engine, id, build)? {
        Some(before) => Some(versions::version_label(engine, id, before)?),
        None => None,
    };
    let private = base.files.iter().map(|file| &file.path).filter(|path| looks_private(path));
    let shared_with = audiences(engine, id)?;
    Ok(SharePreview {
        item: id,
        // Sharing needs that agreement, so having shared means it was given.
        uploads_allowed: last.is_some() || !shared_with.is_empty(),
        shared_with,
        name: item.collection.name.clone(),
        version,
        suggested_date: suggested_date(engine, &item, build)?,
        suggested_predecessor,
        scope: items::scan::file_scope(engine, id)?,
        changed_files: compared.map(|(files, _)| files),
        changed_bytes: compared.map(|(_, bytes)| bytes),
        sensitive: private.take(MAX_SENSITIVE).cloned().collect(),
        audiences: candidates(engine)?,
    })
}

/// Today, or tomorrow where the day has already begun.
fn latest_date() -> Option<CalendarDate> {
    CalendarDate::from_unix(now_unix() + 86_400)
}

fn refused(message: &str) -> Error {
    Error::new(ErrorKind::NotPossible, message)
}

/// Fails before anything is changed if the request cannot be carried out.
fn check(engine: &Inner, request: &ShareRequest) -> Result<()> {
    if request.version.release_date.is_some_and(|date| latest_date().is_none_or(|latest| date > latest)) {
        return Err(refused("the release date is in the future"));
    }
    if request.audience.is_empty() {
        return Err(refused("choose who may receive this"));
    }
    if !request.allow_uploads {
        return Err(refused("sharing needs your agreement that they may download from this computer"));
    }
    let current = facts(engine)?;
    for audience in &request.audience {
        match audience {
            Audience::Friend { id, .. } => {
                let friend = engine.db.device(*id)?.is_some_and(|device| device.friend && !device.blocked);
                if !friend {
                    return Err(refused("you can only share with friends who are not blocked"));
                }
            }
            Audience::Group { id, .. } => {
                let group = friends::mine(engine, *id)?;
                if !group.shares(request.item) && group.role(current.me) < Some(udm_sharing::Role::Publisher) {
                    return Err(Error::new(
                        ErrorKind::Unauthorized,
                        "only publishers can add an item to this group; ask an admin for that role",
                    ));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn share(engine: &Arc<Inner>, request: ShareRequest) -> Result<JobId> {
    let item = items::find(engine, request.item)?;
    items::check_usable(engine, &item)?;
    check(engine, &request)?;
    enable(engine)?;
    let spec = JobSpec::new(JobKind::Share, &item.collection.name).about(item.id()).folder(item.root());
    let spec = spec.retry({
        let request = request.clone();
        move |engine| share(engine, request.clone())
    });
    Ok(jobs::start(engine, spec, move |engine, job| {
        publish(engine, request, job)?;
        Ok(JobOutcome::Done)
    }))
}

fn publish(engine: &Arc<Inner>, request: ShareRequest, job: &JobContext) -> Result<()> {
    let id = request.item;
    job.plan(vec![Step::one(1.0, Phase::Scanning)]);
    // What is shared is what the folder holds now.
    let build = items::scan::record(engine, id, job)?.build;
    let edit: VersionEdit = request.version.clone();
    versions::edit::edit_version(engine, id, build, edit)?;
    let mut follows = Vec::new();
    for &before in request.follows.iter().filter(|before| **before != build).take(MAX_PREDECESSORS) {
        job.checkpoint()?;
        match versions::edit::relate_versions(engine, id, build, RelationChoice::Newer, before) {
            Ok(()) => follows.push(before),
            // Going back to earlier content: it is already known to come
            // before, so it cannot also come after. The share still counts.
            Err(error) if error.kind() == ErrorKind::Conflict => {}
            Err(error) => return Err(error),
        }
    }
    admit(engine, &request)?;
    // Read once: the others are told the same date that is shown here.
    let now = now_unix();
    engine.db.record_version(id, build, VersionEvent::Shared, now)?;
    book(engine).change(|records| {
        if !records.received.contains(&id) {
            records.own.insert(id);
        }
        records.last_shared.insert(id, build);
    })?;
    refresh(engine)?;
    let current = facts(engine)?;
    if current.may_publish(current.me, id) {
        release(engine, id, build, &follows, request.channel, now)?;
    }
    items::content_changed(engine, id);
    node::start(engine)?;
    let current = facts(engine)?;
    for device in current.contacts().into_iter().filter(|device| current.may_download(*device, id)) {
        engine.sharing.queue.push(Task::News(device));
    }
    engine.emit(Event::SharingChanged);
    Ok(())
}

/// Records who may receive the item, and adds it to the groups among them.
fn admit(engine: &Inner, request: &ShareRequest) -> Result<()> {
    let id = request.item;
    let identity = identity(engine)?;
    let name = engine.db.collection(id)?.map(|collection| collection.name).unwrap_or_default();
    for audience in &request.audience {
        match audience {
            Audience::Friend { id: friend, .. } => engine.db.share_with(id, SharedWith::Friend(*friend))?,
            Audience::Group { id: group, .. } => {
                if !friends::mine(engine, *group)?.shares(id) {
                    let action = Action::ShareCollection { collection: id, name: name.clone() };
                    groups::append(engine, &identity, *group, action)?;
                }
                engine.db.share_with(id, SharedWith::Group(*group))?;
                friends::tell_members(engine, *group)?;
            }
        }
    }
    Ok(())
}

/// What a release of this device says about a build. What the user says comes
/// first, or nobody could correct a release: the claims of the earlier one count
/// as official. Without a word from the user it is the best that is known, but
/// not from an earlier release of this device, which would repeat what has been
/// taken back since.
fn description(build: BuildId, claims: &[VersionClaim]) -> VersionDescription {
    let own = |claim: &&VersionClaim, source| claim.contributor.is_none() && claim.source == source;
    let said: Vec<_> = claims.iter().filter(|claim| own(claim, MetadataSource::Person)).cloned().collect();
    let known: Vec<_> = claims.iter().filter(|claim| !own(claim, MetadataSource::Release)).cloned().collect();
    let (said, known) = (describe(build, &said), describe(build, &known));
    VersionDescription {
        number: said.number.or(known.number),
        name: said.name.or(known.name),
        release_date: said.release_date.or(known.release_date),
        notes: said.notes.or(known.notes),
        conflicts: Vec::new(),
    }
}

/// The description of this build as it will be signed.
fn record_for(
    engine: &Inner,
    id: CollectionId,
    build: BuildId,
    follows: &[BuildId],
    channel: Channel,
    now: UnixTime,
) -> Result<Option<ReleaseRecord>> {
    let item = items::find(engine, id)?;
    let Some(manifest) = items::manifest(engine, &item, build)? else { return Ok(None) };
    let described = description(build, &engine.db.claims(id, build)?);
    let me = facts(engine)?.me;
    let mut predecessors = follows.to_vec();
    predecessors.sort_unstable();
    predecessors.dedup();
    predecessors.truncate(MAX_PREDECESSORS);
    // A guess is never passed on as a date, nor one that nobody would accept.
    let latest = latest_date();
    let release_date = described
        .release_date
        .filter(|date| date.confidence != Confidence::Estimate && latest.is_some_and(|latest| date.value <= latest))
        .map(|date| (date.value, date.confidence));
    // Numbers only have to go up. Following the clock they do so even if this
    // device has lost its database and with it the numbers it has used.
    let sequence = engine.db.latest_sequence(id, me)?.map_or(1, |last| last + 1).max(u64::try_from(now).unwrap_or(1));
    Ok(Some(ReleaseRecord {
        id: ReleaseId::new(),
        collection: id,
        collection_name: item.collection.name.clone(),
        build,
        scope: item.installation.scope.clone(),
        predecessors,
        version_number: described.number.map(|number| number.value),
        version_name: described.name.map(|name| name.value),
        release_date,
        published_unix: now,
        channel,
        notes: described.notes.map(|notes| notes.value).unwrap_or_default(),
        publisher: me,
        sequence,
        total_size: manifest.total_size(),
        file_count: manifest.files.len() as u64,
    }))
}

/// Signs and stores a release, unless this device's last one of this build says
/// the same.
fn release(
    engine: &Inner,
    id: CollectionId,
    build: BuildId,
    follows: &[BuildId],
    channel: Channel,
    now: UnixTime,
) -> Result<()> {
    let Some(record) = record_for(engine, id, build, follows, channel, now)? else { return Ok(()) };
    let same = releases::known(engine, id)?.last_of(record.publisher, build).is_some_and(|last| {
        let (id, published_unix, sequence) = (last.id, last.published_unix, last.sequence);
        ReleaseRecord { id, published_unix, sequence, ..record.clone() } == *last
    });
    if same { Ok(()) } else { releases::publish(engine, &*identity(engine)?, &record) }
}

pub(super) fn stop(engine: &Inner, id: CollectionId, audience: Audience) -> Result<()> {
    let current = facts(engine)?;
    let told: Vec<_> = current.contacts().into_iter().filter(|d| current.may_download(*d, id)).collect();
    // First of all nobody gets it any more. The rest is telling them.
    let with = match audience {
        Audience::Friend { id: friend, .. } => SharedWith::Friend(friend),
        Audience::Group { id: group, .. } => SharedWith::Group(group),
    };
    engine.db.stop_sharing_with(id, with)?;
    refresh(engine)?;
    if let SharedWith::Group(group) = with {
        let state = current.groups.iter().find(|state| state.id() == group);
        // Only who added it takes it out of the group for everybody.
        let added = state.and_then(|state| state.collections().get(&id)).is_some_and(|s| s.shared_by == current.me);
        if added && state.is_some_and(|state| state.role(current.me).is_some()) {
            // Somebody who is no publisher any more can only stop giving it out
            // themselves, which has happened.
            let action = Action::WithdrawCollection { collection: id };
            match groups::append(engine, &*identity(engine)?, group, action) {
                Ok(()) => refresh(engine)?,
                Err(error) => tracing::warn!(%error, "the item stays listed in the group"),
            }
        }
    }
    for device in told {
        engine.sharing.queue.push(Task::News(device));
    }
    engine.emit(Event::SharingChanged);
    engine.emit(Event::ItemChanged(id));
    Ok(())
}

#[cfg(test)]
mod tests {
    use udm_core::DeviceId;
    use udm_core::testkit::{TEST_CHUNKING, Tree};
    use udm_core::version::VersionFact;

    use super::*;

    #[test]
    fn a_release_says_what_the_user_says_and_never_repeats_the_one_before() {
        let build = BuildId([1; 32]);
        let claim = |text: &str, source, confidence, contributor| VersionClaim {
            build,
            fact: VersionFact::Number(text.into()),
            source,
            confidence,
            contributor,
            recorded_unix: 5,
        };
        let number = |claims: &[VersionClaim]| description(build, claims).number.map(|number| number.value);
        let before = claim("1.0", MetadataSource::Release, Confidence::Official, None);
        let theirs = claim("one", MetadataSource::Release, Confidence::Official, Some(DeviceId([2; 32])));
        let said = claim("1.0.1", MetadataSource::Person, Confidence::UserConfirmed, None);
        assert_eq!(number(&[before.clone(), theirs.clone(), said]), Some("1.0.1".into()));
        assert_eq!(number(&[before.clone(), theirs]), Some("one".into()));
        assert_eq!(number(&[before]), None, "taken back since");
    }

    #[test]
    fn private_looking_names_and_changes_are_found() {
        let path = |text: &str| RelPath::parse(text).unwrap();
        for name in ["saves/slot1.sav", "Passwords.txt", "config/.env", "crash.DMP"] {
            assert!(looks_private(&path(name)), "{name}");
        }
        assert!(!looks_private(&path("secret_level/map.bin")) && !looks_private(&path("game.exe")));
        let old = Tree::new().file("a", b"one").file("b", b"two").manifest(TEST_CHUNKING);
        let new = Tree::new().file("a", b"one").file("c", b"three").manifest(TEST_CHUNKING);
        assert_eq!(changes(&old, &new), (2, 5));
    }
}
