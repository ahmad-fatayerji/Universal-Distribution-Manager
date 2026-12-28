//! What a patch file says about versions, and how far that is believed.
//!
//! Anybody can write anything into a file. A name in it could be a friend's, and
//! a signed release could have been copied out of another patch. So only a
//! release whose signature holds, and that is about the very version the patch
//! gives, speaks for its publisher; it is official only if that publisher may
//! publish the item. Everything else is what somebody unknown says.

use udm_core::release::SignedBytes;
use udm_core::version::{Field, MetadataSource, VersionFact};
use udm_core::{BuildId, CollectionId, Confidence, DeviceId, Result, VersionClaim};
use udm_patch::PatchHeader;
use udm_sharing::{Evidence, VerifiedRelease, verify_release};

use crate::versions::field_of;
use crate::{Inner, now_unix, sharing};

/// Whoever made the file.
const SOMEBODY: DeviceId = DeviceId([0; 32]);

pub(crate) struct Statements {
    /// To be stored with the versions once the patch is installed.
    pub claims: Vec<VersionClaim>,
    /// What the release establishes for the item, if its publisher may do that.
    pub official: Evidence,
    pub publisher: Option<DeviceId>,
    /// The release about the version the patch gives.
    pub release: Option<SignedBytes>,
}

impl Statements {
    /// Everything that is said, for a label.
    pub(crate) fn all(&self) -> Vec<VersionClaim> {
        self.claims.iter().chain(&self.official.claims).cloned().collect()
    }
}

/// The release a file carries, if it is genuine and about this version.
fn genuine(header: &PatchHeader) -> Option<VerifiedRelease> {
    let release = verify_release(header.release.as_ref()?, now_unix()).ok()?;
    let record = release.record();
    let same = record.build == header.target && header.collection.is_none_or(|id| id == record.collection);
    same.then_some(release)
}

/// What a release says, as the word of its publisher and no more than that.
fn word_of_the_publisher(release: &VerifiedRelease) -> Vec<VersionClaim> {
    let record = release.record();
    let facts = [
        record.version_number.clone().map(VersionFact::Number),
        record.version_name.clone().map(VersionFact::Name),
        (!record.notes.is_empty()).then(|| VersionFact::Notes(record.notes.clone())),
    ];
    let claim = |fact, confidence| VersionClaim {
        build: record.build,
        fact,
        source: MetadataSource::Release,
        confidence,
        contributor: Some(record.publisher),
        recorded_unix: record.published_unix.min(now_unix()),
    };
    let dated = record
        .release_date
        .map(|(date, confidence)| claim(VersionFact::ReleaseDate(date), confidence.min(Confidence::UserConfirmed)));
    facts.into_iter().flatten().map(|fact| claim(fact, Confidence::UserConfirmed)).chain(dated).collect()
}

/// `item` is the item the patch is for, if it is one of the library.
pub(crate) fn statements(engine: &Inner, header: &PatchHeader, item: Option<CollectionId>) -> Result<Statements> {
    let release = genuine(header);
    let mut claims = release.as_ref().map(word_of_the_publisher).unwrap_or_default();
    let signed: Vec<(BuildId, Field)> = claims.iter().map(|claim| (claim.build, field_of(&claim.fact))).collect();
    // A time in the future would make this the last word for ever.
    let now = now_unix();
    let unsigned = header.claims.iter().filter(|claim| !signed.contains(&(claim.build, field_of(&claim.fact))));
    claims.extend(unsigned.cloned().map(|claim| {
        let claim = claim.received_from(SOMEBODY);
        // Nor does it come from a release only because it says so.
        let source = match claim.source {
            MetadataSource::Release => MetadataSource::Person,
            source => source,
        };
        VersionClaim { source, recorded_unix: claim.recorded_unix.min(now), ..claim }
    }));
    let here = release.as_ref().filter(|release| Some(release.record().collection) == item);
    Ok(Statements {
        claims,
        official: here.map(|release| sharing::evidence(engine, release)).transpose()?.unwrap_or_default(),
        publisher: release.as_ref().map(|release| release.record().publisher),
        release: here.and(header.release.clone()),
    })
}
