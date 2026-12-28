//! What the user says about versions: names, numbers, dates, notes and order.
//! All of it is stored as this device's own claims and never changes content.

use udm_api::{RelationChoice, VersionEdit};
use udm_core::version::{BuildRelation, Field, MetadataSource, RelationBasis, RelationKind, VersionFact};
use udm_core::{BuildId, CollectionId, Confidence, Error, ErrorKind, Result, VersionClaim};

use super::field_of;
use crate::{Inner, items, now_unix};

type Fact = fn(String) -> VersionFact;

/// What the user typed is no file, so a value that breaks the rules is refused
/// rather than called unreadable.
fn refused(error: Error) -> Error {
    match error.kind() {
        ErrorKind::Malformed => Error::new(ErrorKind::NotPossible, error.to_string()),
        _ => error,
    }
}

/// [`ErrorKind::NotFound`] unless this is a version of the item.
fn check_known(engine: &Inner, id: CollectionId, build: BuildId) -> Result<()> {
    let known = engine.db.known_version(id, build)?.is_some()
        || items::lookup(engine, id)?.is_some_and(|item| item.installation.base_build == Some(build))
        || engine.db.offers(id)?.iter().any(|(offered, _)| *offered == build);
    if known {
        return Ok(());
    }
    Err(Error::new(ErrorKind::NotFound, "this version is not known"))
}

pub(crate) fn edit_version(engine: &Inner, id: CollectionId, build: BuildId, edit: VersionEdit) -> Result<()> {
    check_known(engine, id, build)?;
    let now = now_unix();
    let texts: [(Field, Option<String>, Fact); 3] = [
        (Field::Number, edit.number, VersionFact::Number),
        (Field::Name, edit.name, VersionFact::Name),
        (Field::Notes, edit.notes, VersionFact::Notes),
    ];
    engine
        .db
        .batch(|| {
            let said = engine.db.claims(id, build)?;
            let claim = |fact: VersionFact| {
                // Clocks differ. What the user says now is the last word on it, also
                // when somebody else's statement is dated later.
                let about = said.iter().filter(|claim| field_of(&claim.fact) == field_of(&fact));
                VersionClaim {
                    build,
                    source: MetadataSource::Person,
                    confidence: Confidence::UserConfirmed,
                    contributor: None,
                    recorded_unix: about.map(|claim| claim.recorded_unix).max().unwrap_or(now).max(now),
                    fact,
                }
            };
            for (field, text, fact) in texts {
                match text.as_deref().map(str::trim) {
                    None => {}
                    Some("") => engine.db.withdraw_own_claims(id, build, field)?,
                    Some(text) => {
                        engine.db.record_claim(id, claim(fact(text.to_owned())))?;
                    }
                }
            }
            if let Some(date) = edit.release_date {
                engine.db.record_claim(id, claim(VersionFact::ReleaseDate(date)))?;
            }
            Ok(())
        })
        .map_err(refused)?;
    items::description_changed(engine, id);
    Ok(())
}

/// Replaces this device's earlier statement about the two builds.
/// [`ErrorKind::Conflict`], changing nothing, if it contradicts what is known.
pub(crate) fn relate_versions(
    engine: &Inner,
    id: CollectionId,
    subject: BuildId,
    choice: RelationChoice,
    object: BuildId,
) -> Result<()> {
    check_known(engine, id, subject)?;
    check_known(engine, id, object)?;
    if subject == object {
        return Err(Error::new(ErrorKind::Conflict, "a version cannot be related to itself"));
    }
    let relation = |subject, kind, object| BuildRelation {
        subject,
        kind,
        object,
        basis: RelationBasis::Person,
        contributor: None,
        recorded_unix: now_unix(),
    };
    let stated = match choice {
        RelationChoice::Newer => Some(relation(subject, RelationKind::NewerThan, object)),
        RelationChoice::Older => Some(relation(object, RelationKind::NewerThan, subject)),
        RelationChoice::Alternative => Some(relation(subject, RelationKind::Alternative, object)),
        RelationChoice::Divergent => Some(relation(subject, RelationKind::Divergent, object)),
        RelationChoice::Clear => None,
    };
    engine.db.batch(|| {
        engine.db.unrelate(id, subject, object, None)?;
        match stated {
            Some(stated) => engine.db.relate(id, stated),
            None => Ok(()),
        }
    })?;
    items::description_changed(engine, id);
    Ok(())
}
