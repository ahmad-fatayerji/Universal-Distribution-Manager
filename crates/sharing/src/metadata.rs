//! A device's own version information about builds, signed for peers that hold
//! the same content.
//!
//! It is always a statement by that device: nothing in it can become official,
//! and nothing in it can speak for a third device.
//!
//! A bundle is complete: it replaces whatever the same device said about the
//! same collection in an older one, which is how a statement is withdrawn.
//!
//! Whoever is offered nothing but one version gets an *order* instead: how that
//! version compares with others. It replaces the older statements about the order
//! only, so what the versions are called, which came with the offers, stays.
//!
//! Ignore a bundle whose `issued_unix` is not later than the one already held,
//! or somebody could bring withdrawn statements back by repeating an old one.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use udm_core::release::SignedBytes;
use udm_core::version::{BuildRelation, MetadataSource, RelationBasis, VersionFact};
use udm_core::{BuildId, CollectionId, DeviceId, Error, ErrorKind, Result, VersionClaim};

use crate::Identity;
use crate::signed::{CLOCK_SLACK, RecordType, require_signer};

/// Most claims, and most relations, in one bundle.
pub const MAX_STATEMENTS: usize = 2_000;
const MAX_LAUNCHER_CHARS: usize = 64;

const BUNDLE: RecordType = RecordType {
    magic: *b"UDMMETAB",
    context: "udm metadata bundle v1",
    max_bytes: 4 * 1024 * 1024,
    what: "shared version information",
};

/// An app from before it takes it for a damaged bundle and leaves all as it is.
const ORDER: RecordType = RecordType {
    magic: *b"UDMORDER",
    context: "udm version order v1",
    max_bytes: BUNDLE.max_bytes,
    what: "the order of shared versions",
};

#[derive(Debug, Serialize, Deserialize)]
struct Body {
    collection: CollectionId,
    from: DeviceId,
    issued_unix: i64,
    claims: Vec<VersionClaim>,
    relations: Vec<BuildRelation>,
}

/// Signed version information as it travels between devices.
pub struct MetadataBundle;

/// What a verified bundle contributes, already attributed to its sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedMetadata {
    pub collection: CollectionId,
    pub from: DeviceId,
    /// By the sender's clock. Orders the bundles of one device.
    pub issued_unix: i64,
    /// It is complete about the order only and says nothing else.
    pub order_only: bool,
    pub claims: Vec<VersionClaim>,
    pub relations: Vec<BuildRelation>,
}

impl MetadataBundle {
    /// Signs this device's own statements. Claims and relations made by others
    /// (`contributor` set), and anything taken from release records or release
    /// history, are left out: releases travel as releases. Refuses what a
    /// recipient would refuse.
    pub fn sign(
        identity: &Identity,
        collection: CollectionId,
        claims: &[VersionClaim],
        relations: &[BuildRelation],
        now_unix: i64,
    ) -> Result<SignedBytes> {
        Self::sign_as(&BUNDLE, identity, collection, claims, relations, now_unix)
    }

    /// The same for what this device says about the order alone.
    pub fn sign_order(
        identity: &Identity,
        collection: CollectionId,
        relations: &[BuildRelation],
        now_unix: i64,
    ) -> Result<SignedBytes> {
        Self::sign_as(&ORDER, identity, collection, &[], relations, now_unix)
    }

    fn sign_as(
        record: &RecordType,
        identity: &Identity,
        collection: CollectionId,
        claims: &[VersionClaim],
        relations: &[BuildRelation],
        now_unix: i64,
    ) -> Result<SignedBytes> {
        let from = identity.device_id();
        let claims: Vec<_> = claims
            .iter()
            .filter(|c| c.contributor.is_none() && c.source != MetadataSource::Release)
            .map(|c| c.clone().received_from(from))
            .collect();
        let relations: Vec<_> = relations
            .iter()
            .filter(|r| r.contributor.is_none() && r.basis == RelationBasis::Person)
            .map(|r| BuildRelation { contributor: Some(from), ..r.clone() })
            .collect();
        check_counts(claims.len(), relations.len())?;
        claims.iter().try_for_each(check_texts)?;
        record.sign(identity, &Body { collection, from, issued_unix: now_unix, claims, relations })
    }

    /// Verifies a bundle and keeps what concerns builds in `held`. A bundle that
    /// speaks for another device is rejected whole. Times later than `now_unix`
    /// are cut back to it, so that nobody can make a statement permanently the
    /// most recent one.
    pub fn receive(signed: &SignedBytes, held: &HashSet<BuildId>, now_unix: i64) -> Result<ReceivedMetadata> {
        let order_only = signed.payload.starts_with(&ORDER.magic);
        let record = if order_only { &ORDER } else { &BUNDLE };
        let body: Body = record.open(signed)?;
        require_signer(signed, body.from, record.what)?;
        if order_only && !body.claims.is_empty() {
            return Err(Error::malformed("the order of shared versions says more than that"));
        }
        check_counts(body.claims.len(), body.relations.len())?;
        if body.issued_unix > now_unix.saturating_add(CLOCK_SLACK) {
            return Err(Error::malformed("shared version information is dated in the future"));
        }
        let from = body.from;
        let foreign = || Error::new(ErrorKind::Unauthorized, "shared version information speaks for someone else");

        let mut claims = Vec::new();
        for claim in body.claims {
            if claim.contributor != Some(from) || claim.source == MetadataSource::Release {
                return Err(foreign());
            }
            check_texts(&claim)?;
            if held.contains(&claim.build) {
                let recorded_unix = claim.recorded_unix.min(now_unix);
                claims.push(VersionClaim { recorded_unix, ..claim.received_from(from) });
            }
        }
        let mut relations = Vec::new();
        for relation in body.relations {
            if relation.contributor != Some(from) || relation.basis != RelationBasis::Person {
                return Err(foreign());
            }
            if relation.subject != relation.object
                && (held.contains(&relation.subject) || held.contains(&relation.object))
            {
                let recorded_unix = relation.recorded_unix.min(now_unix);
                relations.push(BuildRelation { recorded_unix, ..relation });
            }
        }
        let (collection, issued_unix) = (body.collection, body.issued_unix);
        Ok(ReceivedMetadata { collection, from, issued_unix, order_only, claims, relations })
    }
}

fn check_texts(claim: &VersionClaim) -> Result<()> {
    claim.fact.validate()?;
    if let MetadataSource::Launcher(name) = &claim.source
        && (name.chars().count() > MAX_LAUNCHER_CHARS || VersionFact::Name(name.clone()).validate().is_err())
    {
        return Err(Error::malformed("shared version information names its source wrongly"));
    }
    Ok(())
}

fn check_counts(claims: usize, relations: usize) -> Result<()> {
    if claims > MAX_STATEMENTS || relations > MAX_STATEMENTS {
        return Err(Error::new(ErrorKind::LimitExceeded, "too much version information at once"));
    }
    Ok(())
}
