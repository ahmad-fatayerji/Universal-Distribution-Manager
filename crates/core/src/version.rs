//! What people call a build, when it was made, and how builds relate.
//!
//! None of this is identity. A [`BuildId`] says *what* the content is; this
//! module holds attributed claims *about* it, and never lets a claim change the
//! identity or lets a weak claim quietly replace a strong one.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{BuildId, DeviceId, Error, RelPath, Result};

pub const MAX_NAME_CHARS: usize = 120;
pub const MAX_NOTES_CHARS: usize = 20_000;

// --- Calendar dates --------------------------------------------------------

/// A day, without time or zone: what "released on December 28, 2026" means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "(u16, u8, u8)", into = "(u16, u8, u8)")]
pub struct CalendarDate {
    year: u16,
    month: u8,
    day: u8,
}

impl CalendarDate {
    pub fn new(year: u16, month: u8, day: u8) -> Option<Self> {
        let valid =
            (1970..=9999).contains(&year) && (1..=12).contains(&month) && (1..=days_in(year, month)).contains(&day);
        valid.then_some(Self { year, month, day })
    }

    /// The UTC day that contains a Unix timestamp.
    pub fn from_unix(seconds: i64) -> Option<Self> {
        // Howard Hinnant's civil_from_days.
        let z = seconds.div_euclid(86_400) + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
        let year = yoe + era * 400 + i64::from(month <= 2);
        Self::new(u16::try_from(year).ok()?, month, day)
    }

    /// Midnight UTC at the start of the day.
    pub fn to_unix(self) -> i64 {
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let mp = (i64::from(self.month) + 9) % 12;
        let doy = (153 * mp + 2) / 5 + i64::from(self.day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        (era * 146_097 + doe - 719_468) * 86_400
    }

    pub fn year(self) -> u16 {
        self.year
    }
    pub fn month(self) -> u8 {
        self.month
    }
    pub fn day(self) -> u8 {
        self.day
    }

    /// `2026-12-28`
    pub fn iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    pub fn parse_iso(text: &str) -> Option<Self> {
        let mut parts = text.trim().split('-');
        let date = Self::new(parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?)?;
        parts.next().is_none().then_some(date)
    }
}

fn days_in(year: u16, month: u8) -> u8 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => 29,
        2 => 28,
        _ => 31,
    }
}

/// `December 28, 2026`
impl fmt::Display for CalendarDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const MONTHS: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        write!(f, "{} {}, {}", MONTHS[usize::from(self.month) - 1], self.day, self.year)
    }
}

impl TryFrom<(u16, u8, u8)> for CalendarDate {
    type Error = &'static str;
    fn try_from((year, month, day): (u16, u8, u8)) -> std::result::Result<Self, Self::Error> {
        Self::new(year, month, day).ok_or("not a calendar date")
    }
}
impl From<CalendarDate> for (u16, u8, u8) {
    fn from(date: CalendarDate) -> Self {
        (date.year, date.month, date.day)
    }
}

// --- Claims ----------------------------------------------------------------

/// How much a claim can be relied on. Ordered: a claim never replaces one of
/// higher confidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Confidence {
    /// A guess, such as a file timestamp. Offered as a suggestion only.
    Estimate,
    /// Read from launcher data, an executable or a version file.
    Detected,
    /// A person confirmed or entered it.
    UserConfirmed,
    /// From a release record signed by someone allowed to publish in the
    /// collection, or from official metadata read on this device.
    Official,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MetadataSource {
    /// A signed release record.
    Release,
    /// Installed-launcher metadata, e.g. `Steam`.
    Launcher(String),
    /// Version resource of an executable.
    Executable(RelPath),
    /// An application-specific version file.
    VersionFile(RelPath),
    FileTimes,
    Person,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum VersionFact {
    /// An actual version number, e.g. `1.4.2`. Never invented.
    Number(String),
    /// A free-form name, e.g. `December Update`.
    Name(String),
    /// When this build was released or built. Not when it was shared, found,
    /// installed or scanned; those are separate timestamps.
    ReleaseDate(CalendarDate),
    Notes(String),
}

impl VersionFact {
    fn field(&self) -> Field {
        match self {
            Self::Number(_) => Field::Number,
            Self::Name(_) => Field::Name,
            Self::ReleaseDate(_) => Field::ReleaseDate,
            Self::Notes(_) => Field::Notes,
        }
    }

    pub fn validate(&self) -> Result<()> {
        let check = |text: &str, max: usize, multiline: bool| {
            let bad = text.trim().is_empty()
                || text.chars().count() > max
                || text.chars().any(|c| c.is_control() && !(multiline && matches!(c, '\n' | '\r' | '\t')));
            if bad {
                Err(Error::malformed("version information contains an empty, overlong or unprintable text"))
            } else {
                Ok(())
            }
        };
        match self {
            Self::Number(text) | Self::Name(text) => check(text, MAX_NAME_CHARS, false),
            Self::Notes(text) => check(text, MAX_NOTES_CHARS, true),
            Self::ReleaseDate(_) => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Field {
    Number,
    Name,
    ReleaseDate,
    Notes,
}

/// One attributed statement about a build.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct VersionClaim {
    pub build: BuildId,
    pub fact: VersionFact,
    pub source: MetadataSource,
    pub confidence: Confidence,
    /// `None` is this device.
    pub contributor: Option<DeviceId>,
    pub recorded_unix: i64,
}

impl VersionClaim {
    /// Applied to every claim received from another device. Nobody can grant
    /// themselves authority: "official" is only ever concluded locally, from a
    /// release record whose signer may publish.
    pub fn received_from(mut self, contributor: DeviceId) -> Self {
        self.contributor = Some(contributor);
        self.confidence = self.confidence.min(Confidence::UserConfirmed);
        self
    }

    /// A newer claim by the same contributor from the same kind of source is a
    /// correction and replaces the older one.
    fn corrects(&self, other: &Self) -> bool {
        self.build == other.build
            && self.contributor == other.contributor
            && self.source == other.source
            && self.fact.field() == other.fact.field()
            && self.recorded_unix >= other.recorded_unix
    }
}

/// Adds a claim, dropping what it corrects. Returns false, changing nothing,
/// when the set already holds this statement or a later correction of it.
pub fn record_claim(claims: &mut Vec<VersionClaim>, claim: VersionClaim) -> bool {
    if claims.iter().any(|old| *old == claim || (old.corrects(&claim) && old.recorded_unix > claim.recorded_unix)) {
        return false;
    }
    claims.retain(|old| !claim.corrects(old));
    claims.push(claim);
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved<T> {
    pub value: T,
    pub confidence: Confidence,
    pub source: MetadataSource,
    pub contributor: Option<DeviceId>,
}

/// Claims that disagree although each is more than a guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimConflict {
    pub field: Field,
    /// The claim in use first, then the others.
    pub claims: Vec<VersionClaim>,
}

/// The best current answer for one build.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionDescription {
    pub number: Option<Resolved<String>>,
    pub name: Option<Resolved<String>>,
    pub release_date: Option<Resolved<CalendarDate>>,
    pub notes: Option<Resolved<String>>,
    pub conflicts: Vec<ClaimConflict>,
}

impl VersionDescription {
    /// A name for people, or `None` when the version is unknown. Never made up:
    /// a build without a name or number is described by its release date only if
    /// that date is more than a guess.
    pub fn title(&self) -> Option<String> {
        if let Some(name) = &self.name {
            return Some(name.value.clone());
        }
        if let Some(number) = &self.number {
            let text = number.value.trim();
            let numeric = text.starts_with(|c: char| c.is_ascii_digit());
            return Some(if numeric { format!("V{text}") } else { text.to_owned() });
        }
        let date = self.release_date.as_ref().filter(|d| d.confidence >= Confidence::Detected)?;
        Some(format!("Build from {}", date.value))
    }
}

/// Picks the best claim per field: highest confidence, then this device over
/// others, then the most recent. What this device signed once does not count
/// against what its user has said since, or nobody could correct a release of
/// their own. Deterministic for any input order.
pub fn describe(build: BuildId, claims: &[VersionClaim]) -> VersionDescription {
    let mut fields: BTreeMap<Field, Vec<&VersionClaim>> = BTreeMap::new();
    for claim in claims.iter().filter(|c| c.build == build) {
        fields.entry(claim.fact.field()).or_default().push(claim);
    }
    for claims in fields.values_mut() {
        let own = |claim: &VersionClaim, source| claim.contributor.is_none() && claim.source == source;
        let said = claims.iter().copied().filter(|c| own(c, MetadataSource::Person)).max_by_key(|c| c.recorded_unix);
        let Some(said) = said else { continue };
        let corrected = |c: &VersionClaim| c.fact != said.fact && c.recorded_unix <= said.recorded_unix;
        claims.retain(|c| !(own(c, MetadataSource::Release) && corrected(c)));
    }
    let mut out = VersionDescription::default();
    for (field, mut ranked) in fields {
        ranked.sort_by(|a, b| {
            (b.confidence, a.contributor.is_some(), b.recorded_unix)
                .cmp(&(a.confidence, b.contributor.is_some(), a.recorded_unix))
                .then_with(|| a.fact.cmp(&b.fact))
                .then_with(|| a.contributor.cmp(&b.contributor))
        });
        let best = ranked[0];
        // A different name or note is a matter of taste; a different number or
        // date for identical content means somebody is wrong.
        if matches!(field, Field::Number | Field::ReleaseDate) {
            let mut seen = HashSet::from([&best.fact]);
            let others: Vec<_> =
                ranked[1..].iter().filter(|c| c.confidence >= Confidence::Detected && seen.insert(&c.fact)).collect();
            if best.confidence >= Confidence::Detected && !others.is_empty() {
                let claims = std::iter::once(best.clone()).chain(others.into_iter().map(|c| (*c).clone())).collect();
                out.conflicts.push(ClaimConflict { field, claims });
            }
        }
        match &best.fact {
            VersionFact::Number(value) => out.number = Some(resolved(best, value.clone())),
            VersionFact::Name(value) => out.name = Some(resolved(best, value.clone())),
            VersionFact::ReleaseDate(value) => out.release_date = Some(resolved(best, *value)),
            VersionFact::Notes(value) => out.notes = Some(resolved(best, value.clone())),
        }
    }
    out
}

fn resolved<T>(claim: &VersionClaim, value: T) -> Resolved<T> {
    Resolved { value, confidence: claim.confidence, source: claim.source.clone(), contributor: claim.contributor }
}

// --- Relationships ---------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RelationKind {
    /// `subject` is newer than `object`. "Older than" is stored reversed.
    NewerThan,
    /// Same age, different configuration.
    Alternative,
    /// Separate development branches.
    Divergent,
}

/// Why a relationship is believed. Ordered from weakest to strongest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RelationBasis {
    /// Somebody said so.
    Person,
    /// Predecessor links in signed release records.
    ReleaseHistory,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BuildRelation {
    pub subject: BuildId,
    pub kind: RelationKind,
    pub object: BuildId,
    pub basis: RelationBasis,
    pub contributor: Option<DeviceId>,
    pub recorded_unix: i64,
}

/// How one build compares with another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Relationship {
    /// Identical tracked content.
    Same,
    Newer(RelationBasis),
    Older(RelationBasis),
    Alternative,
    Divergent,
    /// Different content, order not known. Never guessed.
    Unknown,
}

/// Known relationships of one collection. Always acyclic.
#[derive(Debug, Clone, Default)]
pub struct VersionGraph {
    relations: Vec<BuildRelation>,
    /// Places in `relations`, by subject, ascending.
    by_subject: HashMap<BuildId, Vec<usize>>,
    /// Builds that something is newer than.
    outdated: HashSet<BuildId>,
}

impl VersionGraph {
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a graph from stored or received relations, strongest and oldest
    /// first. Returns the ones that contradict it, for the user to resolve.
    pub fn from_relations(mut relations: Vec<BuildRelation>) -> (Self, Vec<BuildRelation>) {
        relations.sort_by(|a, b| {
            (b.basis, a.recorded_unix, a.subject, a.object, a.kind).cmp(&(
                a.basis,
                b.recorded_unix,
                b.subject,
                b.object,
                b.kind,
            ))
        });
        let mut graph = Self::new();
        let rejected = relations.into_iter().filter(|r| graph.add(r.clone()).is_err()).collect();
        (graph, rejected)
    }

    pub fn relations(&self) -> &[BuildRelation] {
        &self.relations
    }

    /// Adds a relationship unless it contradicts what is known. The error names
    /// the relationships it contradicts.
    pub fn add(&mut self, relation: BuildRelation) -> std::result::Result<(), Contradiction> {
        let (a, b) = (relation.subject, relation.object);
        if a == b {
            return Err(Contradiction { existing: Vec::new() });
        }
        let existing = match relation.kind {
            RelationKind::NewerThan => {
                let mut against = self.path(b, a, RelationBasis::Person).unwrap_or_default();
                against.extend(self.unordered(a, b));
                against
            }
            kind => {
                let ordered = self.path(a, b, RelationBasis::Person).or_else(|| self.path(b, a, RelationBasis::Person));
                let mut against = ordered.unwrap_or_default();
                against.extend(self.unordered(a, b).filter(|r| r.kind != kind));
                against
            }
        };
        if !existing.is_empty() {
            return Err(Contradiction { existing });
        }
        let duplicate = |r: &BuildRelation| {
            (r.subject, r.kind, r.object, r.basis, r.contributor)
                == (a, relation.kind, b, relation.basis, relation.contributor)
        };
        if !self.about(a).any(duplicate) {
            if relation.kind == RelationKind::NewerThan {
                self.outdated.insert(b);
            }
            self.by_subject.entry(a).or_default().push(self.relations.len());
            self.relations.push(relation);
        }
        Ok(())
    }

    /// Compares `a` with `b`: `Newer` means `a` is newer.
    pub fn relationship(&self, a: BuildId, b: BuildId) -> Relationship {
        if a == b {
            return Relationship::Same;
        }
        if let Some((order, _)) = self.order(a, b) {
            return order;
        }
        match self.unordered(a, b).next().map(|r| r.kind) {
            Some(RelationKind::Alternative) => Relationship::Alternative,
            Some(_) => Relationship::Divergent,
            None if self.have_common_ancestor(a, b) => Relationship::Divergent,
            None => Relationship::Unknown,
        }
    }

    /// Which of the two is newer, where that is known, with the statements that
    /// say so.
    pub fn order(&self, a: BuildId, b: BuildId) -> Option<(Relationship, Vec<BuildRelation>)> {
        [RelationBasis::ReleaseHistory, RelationBasis::Person].into_iter().find_map(|basis| {
            let newer = self.path(a, b, basis).map(|steps| (Relationship::Newer(basis), steps));
            newer.or_else(|| self.path(b, a, basis).map(|steps| (Relationship::Older(basis), steps)))
        })
    }

    /// The relations with this subject, in the order they were added.
    fn about(&self, subject: BuildId) -> impl Iterator<Item = &BuildRelation> {
        self.by_subject.get(&subject).into_iter().flatten().map(|&at| &self.relations[at])
    }

    fn unordered(&self, a: BuildId, b: BuildId) -> impl Iterator<Item = BuildRelation> + '_ {
        let one_way = self.about(a).filter(move |r| r.object == b);
        let other_way = self.about(b).filter(move |r| r.object == a);
        one_way.chain(other_way).filter(|r| r.kind != RelationKind::NewerThan).cloned()
    }

    /// A chain of "newer than" steps from `newer` down to `older`, each at
    /// least as strong as `basis`.
    fn path(&self, newer: BuildId, older: BuildId, basis: RelationBasis) -> Option<Vec<BuildRelation>> {
        // The common case when a history is loaded from its start.
        if !self.outdated.contains(&older) {
            return None;
        }
        let mut came_from: HashMap<BuildId, &BuildRelation> = HashMap::new();
        let mut queue = VecDeque::from([newer]);
        while let Some(at) = queue.pop_front() {
            for relation in self.steps_down(at, basis) {
                if relation.object == newer || came_from.contains_key(&relation.object) {
                    continue;
                }
                came_from.insert(relation.object, relation);
                if relation.object == older {
                    let mut chain = Vec::new();
                    let mut at = older;
                    while at != newer {
                        let step = came_from[&at];
                        chain.push(step.clone());
                        at = step.subject;
                    }
                    chain.reverse();
                    return Some(chain);
                }
                queue.push_back(relation.object);
            }
        }
        None
    }

    fn steps_down(&self, at: BuildId, basis: RelationBasis) -> impl Iterator<Item = &BuildRelation> {
        self.about(at).filter(move |r| r.kind == RelationKind::NewerThan && r.basis >= basis)
    }

    /// Two builds that both descend from a third by signed release history, and
    /// are not ordered themselves, are on different branches.
    fn have_common_ancestor(&self, a: BuildId, b: BuildId) -> bool {
        let ancestors = |start| {
            let mut seen = BTreeSet::new();
            let mut queue = vec![start];
            while let Some(at) = queue.pop() {
                for relation in self.steps_down(at, RelationBasis::ReleaseHistory) {
                    if seen.insert(relation.object) {
                        queue.push(relation.object);
                    }
                }
            }
            seen
        };
        !ancestors(a).is_disjoint(&ancestors(b))
    }
}

/// The new relationship cannot be true together with these.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("this contradicts what is already known about these versions")]
pub struct Contradiction {
    pub existing: Vec<BuildRelation>,
}
