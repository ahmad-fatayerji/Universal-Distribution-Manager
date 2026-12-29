//! What is known about each version of an item: its name and dates from
//! attributed claims, its order from the version graph, who has it and whether
//! its content can be had.

pub(crate) mod edit;
pub(crate) mod measure;
#[cfg(test)]
mod tests;

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

use udm_api::{Availability, ClaimOption, Event, PeerRef, VersionConflict, VersionDates, VersionInfo, VersionLabel};
use udm_core::version::{
    BuildRelation, ClaimConflict, Field, MetadataSource, RelationKind, Relationship, VersionDescription, VersionFact,
    describe, record_claim,
};
use udm_core::{BuildId, CalendarDate, CollectionId, DeviceId, Error, ErrorKind, Result, VersionClaim, VersionGraph};
use udm_storage::{KeptVersion, KnownVersion, Offer};

use crate::items::{self, ItemRecord};
use crate::{Inner, now_unix, sharing};

use measure::Known;
pub(crate) use measure::State;

const PAGE: u32 = 1000;

/// A build as a list row or a button shows it.
pub(crate) fn version_label(engine: &Inner, id: CollectionId, build: BuildId) -> Result<VersionLabel> {
    label_with(engine, Some(id), build, &[])
}

/// The same for a build that may be unknown here, with claims that came along,
/// for example in a patch file. Those are not stored; mark claims of others
/// with `VersionClaim::received_from` first.
pub(crate) fn label_with(
    engine: &Inner,
    id: Option<CollectionId>,
    build: BuildId,
    more: &[VersionClaim],
) -> Result<VersionLabel> {
    let (mut claims, known) = match id {
        Some(id) => (engine.db.claims(id, build)?, engine.db.known_version(id, build)?),
        None => (Vec::new(), None),
    };
    for claim in more {
        record_claim(&mut claims, claim.clone());
    }
    let description = describe(build, &claims);
    let dates = dates(&description, known, now_unix());
    Ok(VersionLabel { build, title: description.title(), date: dates.headline() })
}

/// Tells the user that somebody they follow offers a version.
pub(crate) fn announce(engine: &Inner, id: CollectionId, build: BuildId, from: DeviceId) -> Result<()> {
    let Some(collection) = engine.db.collection(id)? else { return Ok(()) };
    engine.emit(Event::VersionOffered {
        collection: id,
        name: collection.name,
        version: version_label(engine, id, build)?,
        from: device_name(engine, from)?,
    });
    Ok(())
}

/// `seen` stands in for a build that was never recorded.
fn dates(description: &VersionDescription, known: Option<KnownVersion>, seen: i64) -> VersionDates {
    VersionDates {
        released: description.release_date.clone(),
        shared: known.and_then(|k| k.shared),
        first_seen: known.map_or(seen, |k| k.first_seen),
        installed: known.and_then(|k| k.installed),
        scanned: known.and_then(|k| k.scanned),
    }
}

/// Who offers which build, without blocked devices.
pub(crate) fn offers(engine: &Inner, id: CollectionId) -> Result<Vec<(BuildId, Vec<Offer>)>> {
    let mut blocked: HashMap<DeviceId, bool> = HashMap::new();
    let mut offers = engine.db.offers(id)?;
    for (_, devices) in &mut offers {
        for offer in devices.iter() {
            if let std::collections::hash_map::Entry::Vacant(entry) = blocked.entry(offer.device) {
                entry.insert(engine.db.device(offer.device)?.is_some_and(|d| d.blocked));
            }
        }
        devices.retain(|offer| !blocked[&offer.device]);
    }
    offers.retain(|(_, devices)| !devices.is_empty());
    Ok(offers)
}

/// The name a device is known by here.
pub(crate) fn device_name(engine: &Inner, device: DeviceId) -> Result<String> {
    Ok(engine.db.device(device)?.map_or_else(|| "Unknown device".to_owned(), |d| d.name))
}

/// A device with its name and presence. `cache` is for one list only.
pub(crate) fn peer(engine: &Inner, cache: &mut HashMap<DeviceId, PeerRef>, device: DeviceId) -> Result<PeerRef> {
    if let Some(peer) = cache.get(&device) {
        return Ok(peer.clone());
    }
    let peer = PeerRef { id: device, name: device_name(engine, device)?, presence: sharing::presence(engine, device) };
    cache.insert(device, peer.clone());
    Ok(peer)
}

/// A different version that somebody offers.
pub(crate) struct Offered {
    pub version: VersionLabel,
    pub relationship: Relationship,
    pub download_bytes: Option<u64>,
}

/// The one to mention on the item. One that is known to be newer comes first,
/// one that is known to be older or that another offer replaces comes last, and
/// otherwise the one most recently offered counts.
pub(crate) fn offered(engine: &Inner, item: &ItemRecord) -> Result<Option<Offered>> {
    let id = item.id();
    let current = item.installation.base_build;
    let mut others = offers(engine, id)?;
    others.retain(|(build, _)| Some(*build) != current);
    if others.is_empty() {
        return Ok(None);
    }
    let graph = engine.db.version_graph(id)?.0;
    let relationship = |build| current.map_or(Relationship::Unknown, |current| graph.relationship(build, current));
    let replaced = older_than_any(&graph, others.iter().map(|(build, _)| *build));
    let rank = |build: BuildId, devices: &[Offer]| {
        let relationship = relationship(build);
        (
            matches!(relationship, Relationship::Newer(_)),
            !matches!(relationship, Relationship::Older(_)),
            !replaced.contains(&build),
            devices.iter().map(|device| device.confirmed).max(),
            build,
        )
    };
    let Some(build) = others.iter().map(|(build, devices)| rank(*build, devices)).max().map(|best| best.4) else {
        return Ok(None);
    };
    let from = measure::folder_content(engine, Some(item));
    Ok(Some(Offered {
        version: version_label(engine, id, build)?,
        relationship: relationship(build),
        download_bytes: measure::known(engine, id, from, build).download_bytes(),
    }))
}

/// Everything that is known to be older than one of `builds`.
fn older_than_any(graph: &VersionGraph, builds: impl Iterator<Item = BuildId>) -> HashSet<BuildId> {
    let mut older: HashMap<BuildId, Vec<BuildId>> = HashMap::new();
    for relation in graph.relations().iter().filter(|r| r.kind == RelationKind::NewerThan) {
        older.entry(relation.subject).or_default().push(relation.object);
    }
    let mut found = HashSet::new();
    let mut next: Vec<BuildId> = builds.collect();
    while let Some(build) = next.pop() {
        next.extend(older.get(&build).into_iter().flatten().filter(|build| found.insert(**build)));
    }
    found
}

/// Most recently first seen first.
fn known_versions(engine: &Inner, id: CollectionId) -> Result<Vec<KnownVersion>> {
    let mut all = Vec::new();
    loop {
        let page = engine.db.known_versions(id, all.len() as u32, PAGE)?;
        let last = page.len() < PAGE as usize;
        all.extend(page);
        if last {
            return Ok(all);
        }
    }
}

/// Every build once, first those that somebody might switch to.
fn by_interest(offers: &[(BuildId, Vec<Offer>)], kept: &[KeptVersion], known: &[KnownVersion]) -> Vec<BuildId> {
    let offers = offers.iter().map(|(build, _)| *build);
    let builds = offers.chain(kept.iter().map(|kept| kept.build)).chain(known.iter().map(|known| known.build));
    let mut seen = HashSet::new();
    builds.filter(|build| seen.insert(*build)).collect()
}

/// Whether files of a version are known to be neither in the folder nor stored.
/// Then no pin can keep it.
pub(crate) fn is_lost(engine: &Inner, item: &ItemRecord, build: BuildId) -> bool {
    let from = measure::folder_content(engine, Some(item));
    item.installation.base_build != Some(build)
        && matches!(measure::known(engine, item.id(), from, build), Known::Measured(measured) if !measured.complete)
}

/// Every known version of an item, one per distinct content, newest first where
/// the order is known and otherwise by the date shown. Works for shared items
/// without a folder here.
pub(crate) fn list(engine: &Inner, id: CollectionId) -> Result<Vec<VersionInfo>> {
    if engine.db.collection(id)?.is_none() {
        return Err(Error::new(ErrorKind::NotFound, "this item is not known"));
    }
    let item = items::lookup(engine, id)?;
    let current = item.as_ref().and_then(|i| i.installation.base_build);
    let present = item.as_ref().is_some_and(ItemRecord::is_present);

    let known = known_versions(engine, id)?;
    let offers = offers(engine, id)?;
    let kept = engine.db.kept_versions(id)?;
    let mut builds = by_interest(&offers, &kept, &known);
    // The recorded version stands for these, unless somebody else has them.
    if let Some(item) = &item {
        let replaced = items::replaced(engine, item);
        builds.retain(|build| !replaced.contains(build) || offers.iter().any(|(offered, _)| offered == build));
    }
    // The kept versions first: what is said about them must be known.
    let is_kept = |build: &BuildId| kept.iter().any(|kept| kept.build == *build);
    let (certain, others): (Vec<BuildId>, Vec<BuildId>) = builds.iter().copied().partition(is_kept);
    let first = certain.len();
    let looked_at = measure::measure_briefly(engine, id, item.as_ref(), &[certain, others].concat(), first);
    let from = measure::folder_content(engine, item.as_ref());
    if let Some(current) = current.filter(|current| !builds.contains(current)) {
        builds.push(current);
    }

    let known: HashMap<BuildId, KnownVersion> = known.into_iter().map(|known| (known.build, known)).collect();
    let mut offered: HashMap<BuildId, Vec<Offer>> = offers.into_iter().collect();
    let kept: HashMap<BuildId, bool> = kept.iter().map(|k| (k.build, k.pinned)).collect();
    let graph = engine.db.version_graph(id)?.0;
    let channels = sharing::channels(engine, id)?;
    let usage = items::usage(engine);
    let kept_bytes: HashMap<BuildId, u64> = usage
        .collections
        .get(&id)
        .map(|usage| usage.versions.iter().map(|v| (v.build, v.unique_bytes)).collect())
        .unwrap_or_default();

    let mut peers_seen = HashMap::new();
    let now = now_unix();
    let mut versions = Vec::with_capacity(builds.len());
    for build in builds {
        let claims = engine.db.claims(id, build)?;
        let description = describe(build, &claims);
        let offers = offered.remove(&build).unwrap_or_default();
        let first_offer = offers.iter().map(|o| o.confirmed).min();
        let peers = offers.iter().map(|o| peer(engine, &mut peers_seen, o.device)).collect::<Result<Vec<_>>>()?;
        let is_current = current == Some(build);
        let measured = match looked_at.get(&build) {
            Some(Some(measured)) => Known::Measured(*measured),
            Some(None) => Known::NoFileList,
            None => measure::known(engine, id, from, build),
        };
        // Until it has been compared, nothing is promised: a kept version can
        // have lost files to a change that this app did not make.
        let is_here = matches!(&measured, Known::Measured(measured) if measured.complete);
        let availability = if is_current && present {
            Availability::Installed
        } else if is_here {
            Availability::Offline
        } else if peers.iter().any(|p| p.presence != udm_api::Presence::Offline) {
            Availability::NeedsDownload
        } else {
            Availability::Unavailable
        };
        let (full_size, file_count) = engine.db.build_totals(build)?.unwrap_or_default();
        versions.push(VersionInfo {
            build,
            title: description.title(),
            dates: dates(&description, known.get(&build).copied(), first_offer.unwrap_or(now)),
            conflicts: conflicts(engine, &description.conflicts, &claims)?,
            number: description.number,
            custom_name: description.name,
            notes: description.notes,
            is_current,
            relationship: current.map_or(Relationship::Unknown, |current| graph.relationship(build, current)),
            order_from: match current.and_then(|current| graph.order(build, current)) {
                Some((_, steps)) => said_by(engine, &steps)?,
                None => None,
            },
            channel: channels.get(&build).copied(),
            peers,
            availability,
            // Files that another program replaced are not kept by a pin.
            pinned: kept.get(&build).copied().unwrap_or(false)
                && !matches!(&measured, Known::Measured(measured) if !measured.complete),
            full_size,
            file_count,
            kept_bytes: kept_bytes.get(&build).copied().unwrap_or(0),
            download_bytes: measured.download_bytes(),
        });
    }
    newest_first(&mut versions, &graph);
    Ok(versions)
}

pub(super) fn field_of(fact: &VersionFact) -> Field {
    match fact {
        VersionFact::Number(_) => Field::Number,
        VersionFact::Name(_) => Field::Name,
        VersionFact::ReleaseDate(_) => Field::ReleaseDate,
        VersionFact::Notes(_) => Field::Notes,
    }
}

/// Who said something, as the user reads it.
fn contributor(engine: &Inner, device: Option<DeviceId>) -> Result<String> {
    device.map_or_else(|| Ok("You".into()), |device| device_name(engine, device))
}

/// The one person whose word all of these are.
fn said_by(engine: &Inner, steps: &[BuildRelation]) -> Result<Option<String>> {
    match steps {
        [first, others @ ..] if others.iter().all(|step| step.contributor == first.contributor) => {
            contributor(engine, first.contributor).map(Some)
        }
        _ => Ok(None),
    }
}

/// The user settled a disagreement if they stated a value themselves after
/// everything that disagrees was recorded.
fn is_settled(field: Field, claims: &[VersionClaim]) -> bool {
    let about_field = || claims.iter().filter(move |c| field_of(&c.fact) == field);
    let own = about_field().filter(|c| c.contributor.is_none() && c.source == MetadataSource::Person);
    let latest = about_field().map(|c| c.recorded_unix).max();
    own.map(|c| c.recorded_unix).max().is_some_and(|own| Some(own) >= latest)
}

fn conflicts(engine: &Inner, found: &[ClaimConflict], claims: &[VersionClaim]) -> Result<Vec<VersionConflict>> {
    let mut conflicts = Vec::new();
    for conflict in found.iter().filter(|c| !is_settled(c.field, claims)) {
        let option = |claim: &VersionClaim| {
            Ok::<_, Error>(ClaimOption {
                value: claim.fact.clone(),
                contributor: contributor(engine, claim.contributor)?,
                source: claim.source.clone(),
                confidence: claim.confidence,
            })
        };
        let options = conflict.claims.iter().map(option).collect::<Result<_>>()?;
        conflicts.push(VersionConflict { field: conflict.field, options });
    }
    Ok(conflicts)
}

/// Sorts by the date shown, newest first, then moves every version after all
/// that are known to be newer than it.
fn newest_first(versions: &mut Vec<VersionInfo>, graph: &VersionGraph) {
    let day = |v: &VersionInfo| -> (CalendarDate, i64) { (v.dates.headline().date, v.dates.first_seen) };
    versions.sort_by(|a, b| day(b).cmp(&day(a)).then_with(|| a.build.cmp(&b.build)));

    let place: HashMap<BuildId, usize> = versions.iter().enumerate().map(|(i, v)| (v.build, i)).collect();
    // Builds that are only links in a chain go first, so they never hold up others.
    let rank = |build: &BuildId| place.get(build).map_or(0, |place| place + 1);
    let mut older: HashMap<BuildId, Vec<BuildId>> = HashMap::new();
    let mut newer_left: HashMap<BuildId, usize> = place.keys().map(|build| (*build, 0)).collect();
    for relation in graph.relations().iter().filter(|r| r.kind == RelationKind::NewerThan) {
        older.entry(relation.subject).or_default().push(relation.object);
        newer_left.entry(relation.subject).or_default();
        *newer_left.entry(relation.object).or_default() += 1;
    }
    let free = newer_left.iter().filter(|(_, left)| **left == 0);
    let mut ready: BinaryHeap<_> = free.map(|(build, _)| Reverse((rank(build), *build))).collect();
    let mut order = Vec::with_capacity(versions.len());
    while let Some(Reverse((_, build))) = ready.pop() {
        order.extend(place.get(&build).copied());
        for next in older.get(&build).into_iter().flatten() {
            let left = newer_left.entry(*next).or_default();
            *left -= 1;
            if *left == 0 {
                ready.push(Reverse((rank(next), *next)));
            }
        }
    }
    let mut taken: Vec<Option<VersionInfo>> = std::mem::take(versions).into_iter().map(Some).collect();
    // The graph is acyclic, so every build was reached.
    versions.extend(order.into_iter().filter_map(|at| taken[at].take()));
}
