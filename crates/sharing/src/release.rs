//! Signed release records: making them, checking them, and what may be
//! concluded from one.

use std::collections::{BTreeMap, HashSet};

use udm_core::limits::MAX_FILES;
use udm_core::release::{RELEASE_CONTEXT, ReleaseRecord, SignedBytes};
use udm_core::version::{BuildRelation, MetadataSource, RelationBasis, RelationKind, VersionFact};
use udm_core::{CalendarDate, CollectionId, Confidence, ContentHash, DeviceId, Error, ErrorKind, Result, VersionClaim};

use crate::signed::{CLOCK_SLACK, RecordType, require_signer};
use crate::{Access, Identity};

/// Most builds one release may name as directly preceding it.
pub const MAX_PREDECESSORS: usize = 64;
/// Largest sequence number and size: what a database can store and compare.
const MAX_NUMBER: u64 = i64::MAX as u64;

const RECORD: RecordType =
    RecordType { magic: *b"UDMRELSE", context: RELEASE_CONTEXT, max_bytes: 256 * 1024, what: "a release record" };

/// Signs a release as its publisher. Refuses records that others would reject.
pub fn sign_release(identity: &Identity, record: &ReleaseRecord) -> Result<SignedBytes> {
    if record.publisher != identity.device_id() {
        return Err(Error::new(ErrorKind::Unauthorized, "a release can only be signed by its publisher"));
    }
    validate(record, record.published_unix)?;
    RECORD.sign(identity, record)
}

/// Accepts a release from anywhere: bounded, canonical, signed by the publisher
/// it names, with plausible contents. It does not say that the publisher may
/// publish; [`VerifiedRelease::evidence`] decides that.
pub fn verify_release(signed: &SignedBytes, now_unix: i64) -> Result<VerifiedRelease> {
    let record: ReleaseRecord = RECORD.open(signed)?;
    require_signer(signed, record.publisher, RECORD.what)?;
    validate(&record, now_unix)?;
    Ok(VerifiedRelease { record, signed: signed.clone() })
}

fn validate(record: &ReleaseRecord, now_unix: i64) -> Result<()> {
    VersionFact::Name(record.collection_name.clone()).validate()?;
    if let Some(number) = &record.version_number {
        VersionFact::Number(number.clone()).validate()?;
    }
    if let Some(name) = &record.version_name {
        VersionFact::Name(name.clone()).validate()?;
    }
    if !record.notes.is_empty() {
        VersionFact::Notes(record.notes.clone()).validate()?;
    }
    record.scope.validate()?;
    let mut seen = HashSet::from([record.build]);
    if record.predecessors.len() > MAX_PREDECESSORS || !record.predecessors.iter().all(|p| seen.insert(*p)) {
        return Err(Error::malformed("a release record lists its predecessors wrongly"));
    }
    if record.published_unix < 0 || record.published_unix > now_unix.saturating_add(CLOCK_SLACK) {
        return Err(Error::malformed("a release record is dated in the future"));
    }
    let latest = CalendarDate::from_unix(record.published_unix.saturating_add(CLOCK_SLACK));
    if record.release_date.is_some_and(|(date, _)| latest.is_none_or(|latest| date > latest)) {
        return Err(Error::malformed("a release record has a release date after it was published"));
    }
    if !(1..=MAX_NUMBER).contains(&record.sequence)
        || record.total_size > MAX_NUMBER
        || record.file_count > MAX_FILES as u64
    {
        return Err(Error::malformed("a release record has impossible counts"));
    }
    Ok(())
}

/// A release whose signature and contents have been checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedRelease {
    record: ReleaseRecord,
    signed: SignedBytes,
}

/// What a release from an authorised publisher establishes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Evidence {
    pub claims: Vec<VersionClaim>,
    pub relations: Vec<BuildRelation>,
}

impl VerifiedRelease {
    pub fn record(&self) -> &ReleaseRecord {
        &self.record
    }

    /// The bytes to persist and to pass on.
    pub fn signed(&self) -> &SignedBytes {
        &self.signed
    }

    /// Identity of this record's content.
    pub fn record_hash(&self) -> ContentHash {
        ContentHash::of(&self.signed.payload)
    }

    /// Official claims and release-history relations, or nothing at all when
    /// the publisher may not publish in this collection.
    pub fn evidence(&self, access: &Access, recorded_unix: i64) -> Evidence {
        let record = &self.record;
        if !access.may_publish(record.publisher, record.collection) {
            return Evidence::default();
        }
        let contributor = (record.publisher != access.me).then_some(record.publisher);
        let claim = |fact, confidence| VersionClaim {
            build: record.build,
            fact,
            source: MetadataSource::Release,
            confidence,
            contributor,
            recorded_unix,
        };
        let mut claims: Vec<_> = [
            record.version_number.clone().map(VersionFact::Number),
            record.version_name.clone().map(VersionFact::Name),
            (!record.notes.is_empty()).then(|| VersionFact::Notes(record.notes.clone())),
        ]
        .into_iter()
        .flatten()
        .map(|fact| claim(fact, Confidence::Official))
        .collect();
        if let Some((date, confidence)) = record.release_date {
            // A publisher's guess stays a guess, however well it is signed.
            let confidence = if confidence == Confidence::Estimate { confidence } else { Confidence::Official };
            claims.push(claim(VersionFact::ReleaseDate(date), confidence));
        }
        let relations = record
            .predecessors
            .iter()
            .map(|&object| BuildRelation {
                subject: record.build,
                kind: RelationKind::NewerThan,
                object,
                basis: RelationBasis::ReleaseHistory,
                contributor,
                recorded_unix,
            })
            .collect();
        Evidence { claims, relations }
    }
}

/// How a release relates to those already seen from the same publisher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observation {
    /// Not seen before and the highest sequence so far.
    New,
    /// Not seen before, but lower than the highest: delivered late.
    Late,
    /// Exactly this record was seen before.
    Replayed,
    /// A different record with the same sequence number. The publisher, or
    /// someone holding their key, told two stories. The first one is kept.
    Conflicting { first: ContentHash },
    /// Too old to tell whether it was seen.
    Forgotten,
}

/// Sequence numbers remembered per publisher and collection.
const REMEMBERED: usize = 1024;

/// Detects replayed and conflicting records. Persist the releases that were
/// accepted and feed them back through [`SequenceTracker::observe`] after a
/// restart. Observe only publishers that may publish, which keeps it small.
#[derive(Debug, Default)]
pub struct SequenceTracker {
    seen: BTreeMap<(CollectionId, DeviceId), Seen>,
}

#[derive(Debug, Default)]
struct Seen {
    records: BTreeMap<u64, ContentHash>,
    /// Sequences at or below this may have been dropped from `records`.
    forgotten: u64,
}

impl SequenceTracker {
    pub fn observe(&mut self, release: &VerifiedRelease) -> Observation {
        let record = release.record();
        let hash = release.record_hash();
        let seen = self.seen.entry((record.collection, record.publisher)).or_default();
        if let Some(&first) = seen.records.get(&record.sequence) {
            return if first == hash { Observation::Replayed } else { Observation::Conflicting { first } };
        }
        if record.sequence <= seen.forgotten {
            return Observation::Forgotten;
        }
        let late = seen.records.last_key_value().is_some_and(|(&highest, _)| record.sequence < highest);
        seen.records.insert(record.sequence, hash);
        if seen.records.len() > REMEMBERED {
            seen.forgotten = seen.records.pop_first().map_or(0, |(sequence, _)| sequence);
        }
        if late { Observation::Late } else { Observation::New }
    }

    /// The sequence number for this publisher's next release: one more than the
    /// highest observed. `None` when the numbers are used up.
    pub fn next_sequence(&self, collection: CollectionId, publisher: DeviceId) -> Option<u64> {
        let highest = self.seen.get(&(collection, publisher)).and_then(|s| s.records.last_key_value());
        highest.map_or(Some(1), |(&sequence, _)| (sequence < MAX_NUMBER).then_some(sequence + 1))
    }
}

#[cfg(test)]
mod tests {
    use udm_core::release::Channel;
    use udm_core::{BuildId, ReleaseId, TrackedScope};

    use super::*;

    fn release(sequence: u64) -> VerifiedRelease {
        let publisher = DeviceId([1; 32]);
        let record = ReleaseRecord {
            id: ReleaseId(Default::default()),
            collection: CollectionId(Default::default()),
            collection_name: "Project".into(),
            build: BuildId([2; 32]),
            scope: TrackedScope::everything(),
            predecessors: Vec::new(),
            version_number: None,
            version_name: None,
            release_date: None,
            published_unix: 0,
            channel: Channel::Stable,
            notes: String::new(),
            publisher,
            sequence,
            total_size: 0,
            file_count: 0,
        };
        let payload = sequence.to_le_bytes().to_vec();
        VerifiedRelease { record, signed: SignedBytes { payload, signer: publisher, signature: Vec::new() } }
    }

    #[test]
    fn only_a_window_of_sequence_numbers_is_remembered() {
        let mut tracker = SequenceTracker::default();
        let newest = 2 * (REMEMBERED as u64 + 1);
        for sequence in (2..=newest).step_by(2) {
            assert_eq!(tracker.observe(&release(sequence)), Observation::New);
        }
        // One more was seen than is remembered.
        assert_eq!(tracker.observe(&release(2)), Observation::Forgotten, "neither new nor known to be a replay");
        assert_eq!(tracker.observe(&release(1)), Observation::Forgotten);
        assert_eq!(tracker.observe(&release(4)), Observation::Replayed);
        assert_eq!(tracker.observe(&release(5)), Observation::Late);
        assert_eq!(tracker.next_sequence(CollectionId(Default::default()), DeviceId([1; 32])), Some(newest + 1));
    }
}
