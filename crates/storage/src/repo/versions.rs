//! The history of each collection: which builds are known, when each was seen,
//! what people call them, how they relate, and which ones are kept.

use std::cmp::Reverse;
use std::collections::HashMap;

use rusqlite::{Connection, Row, params};
use udm_core::version::{BuildRelation, Field, MetadataSource, RelationBasis, VersionFact, VersionGraph, record_claim};
use udm_core::{BuildId, CollectionId, DeviceId, Error, ErrorKind, Result, VersionClaim};

use super::{bytes32, execute, json, optional, rows, to_json};
use crate::Database;

/// How many statements there can be. Anybody who is let into a collection can
/// send some, so one person cannot use up what is there for all others, and all
/// others together cannot use up what is there for this device.
struct Room {
    per_person: usize,
    others: usize,
    all: usize,
}

/// Claims about one build of one collection.
const CLAIMS: Room = Room { per_person: 50, others: 500, all: 1_000 };
/// Statements about the order of one collection's builds.
const RELATIONS: Room = Room { per_person: 2_000, others: 4_000, all: 6_000 };
/// Builds of one collection that were only heard of. Ones that this device
/// installed, scanned or shared are always recorded.
const MAX_HEARD_OF: i64 = 20_000;

impl Room {
    fn check(&self, contributors: impl Iterator<Item = Option<DeviceId>>) -> Result<()> {
        let (mut by_person, mut all) = (HashMap::new(), 0);
        for contributor in contributors {
            all += 1;
            if let Some(person) = contributor {
                *by_person.entry(person).or_insert(0) += 1;
            }
        }
        let others = by_person.values().sum::<usize>();
        if all > self.all || others > self.others || by_person.values().any(|n| *n > self.per_person) {
            return Err(Error::new(ErrorKind::LimitExceeded, "too much information about versions"));
        }
        Ok(())
    }
}

/// Four different moments. None stands in for another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionEvent {
    /// Heard of, from anywhere.
    Seen,
    Shared,
    Installed,
    Scanned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownVersion {
    pub build: BuildId,
    pub first_seen: i64,
    /// The first time it was shared.
    pub shared: Option<i64>,
    /// The most recent installation on this device.
    pub installed: Option<i64>,
    pub scanned: Option<i64>,
}

/// A version whose old content this device means to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeptVersion {
    pub build: BuildId,
    pub pinned: bool,
    /// The most recent installation on this device.
    pub installed: Option<i64>,
}

/// The claims about a build with the rows they are in, oldest first.
fn claims_of(connection: &Connection, collection: CollectionId, build: BuildId) -> Result<Vec<(i64, VersionClaim)>> {
    let query = "SELECT rowid, claim FROM claims WHERE collection = ?1 AND build = ?2 ORDER BY rowid";
    rows(connection, query, params![collection.0.as_bytes(), build.0], |r| Ok((r.get(0)?, json(r, 1)?)))
}

/// Lets `change` drop some of the claims about a build and add others at the
/// end, and writes the difference unless it returns false.
fn change_claims(
    connection: &Connection,
    collection: CollectionId,
    build: BuildId,
    change: impl FnOnce(&mut Vec<VersionClaim>) -> Result<bool>,
) -> Result<bool> {
    let old = claims_of(connection, collection, build)?;
    let mut new: Vec<VersionClaim> = old.iter().map(|(_, claim)| claim.clone()).collect();
    if !change(&mut new)? {
        return Ok(false);
    }
    let mut rest = new.iter().peekable();
    for (place, claim) in &old {
        if rest.next_if(|kept| *kept == claim).is_none() {
            execute(connection, "DELETE FROM claims WHERE rowid = ?1", [place])?;
        }
    }
    for claim in rest {
        let values = params![collection.0.as_bytes(), build.0, to_json(claim)?];
        execute(connection, "INSERT INTO claims VALUES (?1, ?2, ?3)", values)?;
    }
    Ok(true)
}

fn relations_of(connection: &Connection, collection: CollectionId) -> Result<Vec<BuildRelation>> {
    let query = "SELECT relation FROM relations WHERE collection = ?1";
    rows(connection, query, [collection.0.as_bytes()], |r| json(r, 0))
}

fn same_members<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    a.len() == b.len() && a.iter().all(|one| b.contains(one))
}

fn field_of(fact: &VersionFact) -> Field {
    match fact {
        VersionFact::Number(_) => Field::Number,
        VersionFact::Name(_) => Field::Name,
        VersionFact::ReleaseDate(_) => Field::ReleaseDate,
        VersionFact::Notes(_) => Field::Notes,
    }
}

fn insert_relation(connection: &Connection, collection: CollectionId, relation: &BuildRelation) -> Result<()> {
    let contributor = relation.contributor.map_or(Vec::new(), |d| d.0.to_vec());
    execute(
        connection,
        "INSERT OR REPLACE INTO relations VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            collection.0.as_bytes(),
            relation.subject.0,
            relation.object.0,
            relation.basis == RelationBasis::ReleaseHistory,
            contributor,
            to_json(relation)?
        ],
    )
    .map(drop)
}

const KNOWN: &str = "SELECT build, first_seen, shared, installed, scanned FROM versions";

fn known(row: &Row) -> rusqlite::Result<KnownVersion> {
    Ok(KnownVersion {
        build: BuildId(bytes32(row, 0)?),
        first_seen: row.get(1)?,
        shared: row.get(2)?,
        installed: row.get(3)?,
        scanned: row.get(4)?,
    })
}

impl Database {
    /// Adds the build to the history if it is new and records the moment.
    /// [`ErrorKind::LimitExceeded`] for a new build that was only heard of when
    /// there are very many already.
    pub fn record_version(&self, collection: CollectionId, build: BuildId, event: VersionEvent, at: i64) -> Result<()> {
        let pick = |wanted: VersionEvent| (event == wanted).then_some(at);
        self.write(|tx| {
            if event == VersionEvent::Seen {
                let query = "SELECT count(*) FROM versions WHERE collection = ?1 \
                             HAVING count(*) >= ?3 AND NOT max(build = ?2)";
                let keys = params![collection.0.as_bytes(), build.0, MAX_HEARD_OF];
                if optional(tx, query, keys, |_| Ok(()))?.is_some() {
                    return Err(Error::new(ErrorKind::LimitExceeded, "too many versions are known already"));
                }
            }
            execute(
                tx,
                "INSERT INTO versions VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO UPDATE SET \
                 first_seen = min(first_seen, excluded.first_seen), \
                 shared = coalesce(shared, excluded.shared), \
                 installed = coalesce(excluded.installed, installed), \
                 scanned = coalesce(excluded.scanned, scanned)",
                params![
                    collection.0.as_bytes(),
                    build.0,
                    at,
                    pick(VersionEvent::Shared),
                    pick(VersionEvent::Installed),
                    pick(VersionEvent::Scanned)
                ],
            )
            .map(drop)
        })
    }

    /// One page of the history, most recently first seen first. That is the
    /// order of discovery, not of releases.
    pub fn known_versions(&self, collection: CollectionId, offset: u32, limit: u32) -> Result<Vec<KnownVersion>> {
        self.read(|c| {
            let query = format!("{KNOWN} WHERE collection = ?1 ORDER BY first_seen DESC, build LIMIT ?2 OFFSET ?3");
            rows(c, &query, params![collection.0.as_bytes(), limit, offset], known)
        })
    }

    pub fn known_version(&self, collection: CollectionId, build: BuildId) -> Result<Option<KnownVersion>> {
        self.read(|c| {
            let query = format!("{KNOWN} WHERE collection = ?1 AND build = ?2");
            optional(c, &query, params![collection.0.as_bytes(), build.0], known)
        })
    }

    /// Records a claim with [`record_claim`]'s rules: corrections replace, and
    /// repeats change nothing, which returns `false`.
    /// [`ErrorKind::LimitExceeded`] when its contributor, or all others
    /// together, have said too much about this build.
    pub fn record_claim(&self, collection: CollectionId, claim: VersionClaim) -> Result<bool> {
        claim.fact.validate()?;
        let build = claim.build;
        self.write(|tx| {
            change_claims(tx, collection, build, |claims| {
                let changed = record_claim(claims, claim);
                CLAIMS.check(claims.iter().map(|c| c.contributor))?;
                Ok(changed)
            })
        })
    }

    pub fn claims(&self, collection: CollectionId, build: BuildId) -> Result<Vec<VersionClaim>> {
        self.read(|c| Ok(claims_of(c, collection, build)?.into_iter().map(|(_, claim)| claim).collect()))
    }

    /// Removes what this device itself stated about one field of a build.
    pub fn withdraw_own_claims(&self, collection: CollectionId, build: BuildId, field: Field) -> Result<()> {
        self.write(|tx| {
            change_claims(tx, collection, build, |claims| {
                claims.retain(|c| c.contributor.is_some() || field_of(&c.fact) != field);
                Ok(true)
            })
            .map(drop)
        })
    }

    /// Stores how two builds relate. [`ErrorKind::Conflict`] if that
    /// contradicts what is known. Release history is only checked against
    /// release history, because it outranks what people say.
    pub fn relate(&self, collection: CollectionId, relation: BuildRelation) -> Result<()> {
        if self.relate_all(collection, vec![relation])?.is_empty() {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::Conflict, "this contradicts what is already known about these versions"))
        }
    }

    /// Stores many statements at once and returns the ones that contradict what
    /// is known or each other, which are not stored. The older of two
    /// contradicting ones counts.
    pub fn relate_all(&self, collection: CollectionId, mut new: Vec<BuildRelation>) -> Result<Vec<BuildRelation>> {
        new.sort_by_key(|r| (Reverse(r.basis), r.recorded_unix, r.subject, r.object, r.kind));
        self.write(|tx| {
            let known = relations_of(tx, collection)?;
            let (history, said): (Vec<_>, _) = known.into_iter().partition(|r| r.basis > RelationBasis::Person);
            let (new_history, new_said) = new.split_at(new.partition_point(|r| r.basis > RelationBasis::Person));
            RELATIONS.check(history.iter().chain(&said).chain(&new).map(|r| r.contributor))?;

            let mut rejected = Vec::new();
            let mut add = |graph: &mut VersionGraph, relations: &[BuildRelation]| {
                for relation in relations {
                    if graph.add(relation.clone()).is_ok() {
                        insert_relation(tx, collection, relation)?;
                    } else {
                        rejected.push(relation.clone());
                    }
                }
                Ok::<_, Error>(())
            };
            let (mut graph, _) = VersionGraph::from_relations(history);
            add(&mut graph, new_history)?;
            if !new_said.is_empty() {
                let known = graph.relations().iter().cloned().chain(said).collect();
                add(&mut VersionGraph::from_relations(known).0, new_said)?;
            }
            Ok(rejected)
        })
    }

    /// Makes what is known about a build agree with the newest release that
    /// `publisher` signed for it; `None` is this device. That replaces what
    /// earlier releases of the same build by the same publisher established,
    /// also by leaving something out. `published` counts as the moment it was
    /// shared if that is the earliest one known.
    ///
    /// True if anything changed. [`ErrorKind::LimitExceeded`], changing
    /// nothing, when there is too much about these versions already.
    pub fn apply_release(
        &self,
        collection: CollectionId,
        build: BuildId,
        publisher: Option<DeviceId>,
        published: i64,
        claims: Vec<VersionClaim>,
        relations: Vec<BuildRelation>,
    ) -> Result<bool> {
        for claim in &claims {
            claim.fact.validate()?;
        }
        let key = collection.0.as_bytes();
        let contributor = publisher.map_or(Vec::new(), |device| device.0.to_vec());
        let history = |tx: &Connection| -> Result<Vec<BuildRelation>> {
            let query = "SELECT relation FROM relations \
                         WHERE collection = ?1 AND subject = ?2 AND basis = 1 AND contributor = ?3";
            rows(tx, query, params![key, build.0, contributor], |r| json(r, 0))
        };
        self.batch(|| {
            let mut changed = self.write(|tx| {
                let query = "UPDATE versions SET shared = ?3 WHERE collection = ?1 AND build = ?2 \
                             AND (shared IS NULL OR shared > ?3)";
                let earlier = execute(tx, query, params![key, build.0, published])? > 0;
                let corrected = change_claims(tx, collection, build, |all| {
                    let (before, mut rest): (Vec<_>, Vec<_>) = std::mem::take(all)
                        .into_iter()
                        .partition(|c| c.source == MetadataSource::Release && c.contributor == publisher);
                    if same_members(&before, &claims) {
                        return Ok(false);
                    }
                    for claim in claims {
                        record_claim(&mut rest, claim);
                    }
                    CLAIMS.check(rest.iter().map(|c| c.contributor))?;
                    *all = rest;
                    Ok(true)
                })?;
                Ok(earlier || corrected)
            })?;
            let before = self.read(history)?;
            if !same_members(&before, &relations) {
                self.write(|tx| {
                    let query = "DELETE FROM relations \
                                 WHERE collection = ?1 AND subject = ?2 AND basis = 1 AND contributor = ?3";
                    execute(tx, query, params![key, build.0, contributor])
                })?;
                // What contradicts the releases of others is left out again.
                self.relate_all(collection, relations)?;
                changed |= !same_members(&before, &self.read(history)?);
            }
            Ok(changed)
        })
    }

    /// Withdraws a person's statement about two builds, in either direction.
    /// `None` is this device.
    pub fn unrelate(
        &self,
        collection: CollectionId,
        a: BuildId,
        b: BuildId,
        contributor: Option<DeviceId>,
    ) -> Result<()> {
        let contributor = contributor.map_or(Vec::new(), |d| d.0.to_vec());
        self.write(|tx| {
            execute(
                tx,
                "DELETE FROM relations WHERE collection = ?1 AND basis = 0 AND contributor = ?4 \
                 AND ((subject = ?2 AND object = ?3) OR (subject = ?3 AND object = ?2))",
                params![collection.0.as_bytes(), a.0, b.0, contributor],
            )
            .map(drop)
        })
    }

    /// The known order of a collection's builds, and the statements that
    /// contradict stronger ones.
    pub fn version_graph(&self, collection: CollectionId) -> Result<(VersionGraph, Vec<BuildRelation>)> {
        self.read(|c| relations_of(c, collection)).map(VersionGraph::from_relations)
    }

    /// Marks a version as kept, pinned or not.
    pub fn keep_version(&self, collection: CollectionId, build: BuildId, pinned: bool) -> Result<()> {
        self.write(|tx| {
            execute(
                tx,
                "INSERT INTO kept VALUES (?1, ?2, ?3) ON CONFLICT DO UPDATE SET pinned = excluded.pinned",
                params![collection.0.as_bytes(), build.0, pinned],
            )
            .map(drop)
        })
    }

    /// Stops keeping a version and releases the chunks kept for it, also if it
    /// was the safety copy. The version stays in the history.
    pub fn forget_kept_version(&self, collection: CollectionId, build: BuildId) -> Result<()> {
        self.write(|tx| {
            let query = "DELETE FROM kept WHERE collection = ?1 AND build = ?2";
            execute(tx, query, params![collection.0.as_bytes(), build.0])?;
            let query = "UPDATE collections SET copied = NULL WHERE id = ?1 AND copied = ?2";
            execute(tx, query, params![collection.0.as_bytes(), build.0])?;
            crate::store::delete_owner(tx, crate::Owner::Version { collection, build })
        })
    }

    /// The kept versions, most recently installed first. A retention policy or
    /// the user keeps each of them, so there are few.
    pub fn kept_versions(&self, collection: CollectionId) -> Result<Vec<KeptVersion>> {
        self.read(|c| {
            let query = "SELECT k.build, k.pinned, v.installed FROM kept k LEFT JOIN versions v \
                         ON v.collection = k.collection AND v.build = k.build \
                         WHERE k.collection = ?1 ORDER BY v.installed DESC, k.build";
            rows(c, query, [collection.0.as_bytes()], |r| {
                Ok(KeptVersion { build: BuildId(bytes32(r, 0)?), pinned: r.get(1)?, installed: r.get(2)? })
            })
        })
    }
}
