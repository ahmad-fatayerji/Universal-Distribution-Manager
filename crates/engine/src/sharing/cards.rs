//! What is told about a shared item besides its content: its name, its rules, the
//! releases of its versions and what this device itself says about them.

use std::collections::{BTreeMap, HashSet};

use udm_core::release::SignedBytes;
use udm_core::version::{BuildRelation, MetadataSource, RelationBasis, RelationKind, VersionFact};
use udm_core::{BuildId, CollectionId, Confidence, ContentHash, Error, Result, VersionClaim};
use udm_sharing::MetadataBundle;
use udm_sharing::metadata::MAX_STATEMENTS;

use super::releases::{self, Known};
use super::wire::{self, Card};
use super::{book, identity};
use crate::{Inner, items, now_unix};

const PAGE: u32 = 500;

/// What this device itself says about a version. What others said is theirs to
/// pass on, releases travel as releases, and a guessed date is no date to give
/// to others.
pub(super) fn own_claims(engine: &Inner, id: CollectionId, build: BuildId) -> Result<Vec<VersionClaim>> {
    let mut claims = engine.db.claims(id, build)?;
    claims.retain(|claim| {
        claim.contributor.is_none()
            && claim.source != MetadataSource::Release
            && !(claim.confidence == Confidence::Estimate && matches!(claim.fact, VersionFact::ReleaseDate(_)))
    });
    Ok(claims)
}

/// The versions others can know of: those `offered` from here now, those that
/// were shared or released before, and those that others offer. What the user
/// calls any other version stays on this device.
fn known_elsewhere(
    engine: &Inner,
    id: CollectionId,
    offered: &[BuildId],
    releases: &Known,
) -> Result<HashSet<BuildId>> {
    let mut known: HashSet<BuildId> = offered.iter().copied().collect();
    known.extend(releases.all.iter().map(|release| release.record().build));
    known.extend(engine.db.offers(id)?.into_iter().map(|(build, _)| build));
    let mut offset = 0;
    loop {
        let page = engine.db.known_versions(id, offset, PAGE)?;
        offset += page.len() as u32;
        known.extend(page.iter().filter(|version| version.shared.is_some()).map(|version| version.build));
        if page.len() < PAGE as usize {
            return Ok(known);
        }
    }
}

/// How the user has put these versions in order.
fn own_order(engine: &Inner, id: CollectionId, builds: &HashSet<BuildId>) -> Result<Vec<BuildRelation>> {
    let graph = engine.db.version_graph(id)?.0;
    let own = graph.relations().iter();
    let own = own.filter(|relation| relation.contributor.is_none() && relation.basis == RelationBasis::Person);
    let own = own.filter(|relation| builds.contains(&relation.subject) && builds.contains(&relation.object));
    Ok(own.take(MAX_STATEMENTS).cloned().collect())
}

/// What this device itself says about the versions of an item, signed. `None`
/// while there was never anything to say.
fn bundle(engine: &Inner, id: CollectionId, builds: &HashSet<BuildId>) -> Result<Option<SignedBytes>> {
    let mut claims = Vec::new();
    for &build in builds {
        claims.extend(own_claims(engine, id, build)?);
    }
    // If there is too much to say, the most recent counts.
    claims.sort_by_key(|claim| (std::cmp::Reverse(claim.recorded_unix), claim.build));
    claims.truncate(MAX_STATEMENTS);
    let relations = own_order(engine, id, builds)?;
    let said = postcard::to_allocvec(&(&claims, &relations)).map_err(|e| Error::internal(e.to_string()))?;
    let said = ContentHash::of(&said);
    let before = book(engine).read(|records| records.issued.get(&id).copied())?;
    let issued = match before {
        Some((issued, hash)) if hash == said => issued,
        None if claims.is_empty() && relations.is_empty() => return Ok(None),
        _ => {
            // Later than the last one, also if the clock was set back.
            let issued = before.map_or_else(now_unix, |(last, _)| now_unix().max(last + 1));
            book(engine).change(|records| _ = records.issued.insert(id, (issued, said)))?;
            issued
        }
    };
    let signed = MetadataBundle::sign(&*identity(engine)?, id, &claims, &relations, issued)?;
    Ok((signed.payload.len() <= wire::MAX_BUNDLE_BYTES).then_some(signed))
}

/// The part of the above for whoever is offered only `build`: what the user has
/// said it is newer than, and those versions in turn. They hear nothing else of
/// other versions, neither a name nor that there is a newer one. No statements
/// take back earlier ones. Call after [`card`] was made.
pub(super) fn order_of(engine: &Inner, id: CollectionId, build: BuildId) -> Result<Option<SignedBytes>> {
    let Some((issued, _)) = book(engine).read(|records| records.issued.get(&id).copied())? else { return Ok(None) };
    let builds = known_elsewhere(engine, id, &[build], &*releases::known(engine, id)?)?;
    let mut order = own_order(engine, id, &builds)?;
    let mut older = HashSet::from([build]);
    loop {
        let next = order.iter().filter(|step| step.kind == RelationKind::NewerThan && older.contains(&step.subject));
        let next: Vec<BuildId> = next.map(|step| step.object).filter(|object| !older.contains(object)).collect();
        if next.is_empty() {
            break;
        }
        older.extend(next);
    }
    order.retain(|relation| match relation.kind {
        RelationKind::NewerThan => older.contains(&relation.subject),
        RelationKind::Alternative | RelationKind::Divergent => relation.subject == build || relation.object == build,
    });
    let signed = MetadataBundle::sign_order(&*identity(engine)?, id, &order, issued)?;
    Ok((signed.payload.len() <= wire::MAX_BUNDLE_BYTES).then_some(signed))
}

/// The newest releases of each publisher, as many as are passed on.
fn newest(releases: &Known) -> Vec<SignedBytes> {
    let mut by_publisher: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for release in &releases.all {
        by_publisher.entry(release.record().publisher).or_default().push(release.signed());
    }
    let newest = by_publisher.values().flat_map(|all| &all[all.len().saturating_sub(wire::MAX_RELEASES)..]);
    newest.take(wire::MAX_CARD_RELEASES).map(|signed| (*signed).clone()).collect()
}

/// What is sent about one shared item, of which the `offered` versions are
/// complete here. `None` if there is nothing to describe.
pub(super) fn card(engine: &Inner, id: CollectionId, offered: &[BuildId], releases: &Known) -> Result<Option<Card>> {
    let Some(collection) = engine.db.collection(id)? else { return Ok(None) };
    let (scope, chunking) = match items::lookup(engine, id)? {
        Some(item) => (item.installation.scope, item.installation.chunking),
        None => {
            let Some(terms) = book(engine).read(|records| records.terms.get(&id).cloned())? else { return Ok(None) };
            (terms.scope, terms.chunking)
        }
    };
    let builds = known_elsewhere(engine, id, offered, releases)?;
    let metadata = bundle(engine, id, &builds)?;
    Ok(Some(Card { collection: id, name: collection.name, scope, chunking, releases: newest(releases), metadata }))
}
