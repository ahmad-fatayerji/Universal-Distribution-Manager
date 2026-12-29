//! What people say about the sample versions: names, dates and their order.

use udm_api::*;
use udm_core::version::{MetadataSource, RelationBasis, Resolved};

use super::seed::Item;
use super::state::{State, not_found};

fn said_here<T>(value: T) -> Resolved<T> {
    Resolved { value, confidence: Confidence::UserConfirmed, source: MetadataSource::Person, contributor: None }
}

/// Empty text withdraws this device's value.
fn text(value: &str) -> Option<Resolved<String>> {
    let value = value.trim();
    (!value.is_empty()).then(|| said_here(value.to_string()))
}

pub fn apply_edit(version: &mut VersionInfo, edit: &VersionEdit) {
    if let Some(number) = &edit.number {
        version.number = text(number);
    }
    if let Some(name) = &edit.name {
        version.custom_name = text(name);
    }
    if let Some(notes) = &edit.notes {
        version.notes = text(notes);
    }
    if let Some(released) = edit.release_date {
        version.dates.released = Some(said_here(released));
        version.conflicts.clear();
    }
    version.refresh_title();
}

fn official<T>(value: Option<&Resolved<T>>) -> bool {
    value.is_some_and(|value| value.confidence == Confidence::Official)
}

pub trait Titled {
    /// The person's own name for it first, then its number, then nothing.
    fn refresh_title(&mut self);
}

impl Titled for VersionInfo {
    fn refresh_title(&mut self) {
        let numbered = |number: &Resolved<String>| match number.value.starts_with(|c: char| c.is_ascii_digit()) {
            true => format!("V{}", number.value),
            false => number.value.clone(),
        };
        let named = self.custom_name.as_ref().map(|name| name.value.clone());
        self.title = named.or_else(|| self.number.as_ref().map(numbered));
    }
}

impl Item {
    /// What this version probably follows, as the engine finds it: of the versions
    /// that were here before, the latest one that is not known to be newer. The
    /// sample only knows how the others compare with the installed one.
    pub(super) fn predecessor(&self, version: &VersionInfo) -> Option<Predecessor> {
        let possible = self.versions.iter().filter(|before| {
            let held = before.is_current || before.kept_bytes > 0;
            held && before.build != version.build && (before.is_current || version.is_current)
        });
        let known = possible.filter_map(|before| {
            let known = match (version.relationship, before.relationship) {
                (Relationship::Newer(basis), _) | (_, Relationship::Older(basis)) => Some(basis),
                (Relationship::Unknown, _) | (_, Relationship::Unknown)
                    if before.dates.first_seen <= version.dates.first_seen =>
                {
                    None
                }
                _ => return None,
            };
            Some(Predecessor { version: before.label(), known })
        });
        let seen = |before: &Predecessor| {
            self.versions.iter().find(|version| version.build == before.version.build).map(|v| v.dates.first_seen)
        };
        known.max_by_key(seen)
    }
}

impl State {
    pub(super) fn edit_version(&mut self, id: CollectionId, build: BuildId, edit: &VersionEdit) -> Result<()> {
        let item = self.item_mut(id)?;
        let version = item.versions.iter_mut().find(|v| v.build == build).ok_or_else(not_found)?;
        // What is official stays in use over what is entered here.
        let mut edit = edit.clone();
        let mut overruled = Vec::new();
        if official(version.number.as_ref()) && edit.number.take().is_some() {
            overruled.push("number");
        }
        if official(version.dates.released.as_ref()) && edit.release_date.take().is_some() {
            overruled.push("release date");
        }
        apply_edit(version, &edit);
        if version.is_current {
            item.info.version = Some(version.label());
        }
        if overruled.is_empty() {
            return Ok(());
        }
        let message = format!(
            "the publisher's signed {} stays in use; what you entered is noted beside it",
            overruled.join(" and ")
        );
        Err(Error::new(ErrorKind::NotPossible, message))
    }

    /// `subject` is `choice` than `object`. What is shown is always relative to
    /// the installed version, so only statements about that one are kept here.
    pub(super) fn relate_versions(
        &mut self,
        id: CollectionId,
        subject: BuildId,
        choice: RelationChoice,
        object: BuildId,
    ) -> Result<()> {
        let item = self.item_mut(id)?;
        let installed = item.current().map(|v| v.build);
        let (other, choice) = match installed {
            Some(build) if build == object => (subject, choice),
            Some(build) if build == subject => (
                object,
                match choice {
                    RelationChoice::Newer => RelationChoice::Older,
                    RelationChoice::Older => RelationChoice::Newer,
                    other => other,
                },
            ),
            _ => return Ok(()),
        };
        let version = item.versions.iter_mut().find(|v| v.build == other).ok_or_else(not_found)?;
        let contradicts = matches!(
            (version.relationship, choice),
            (Relationship::Newer(RelationBasis::ReleaseHistory), RelationChoice::Older)
                | (Relationship::Older(RelationBasis::ReleaseHistory), RelationChoice::Newer)
        );
        if contradicts {
            return Err(Error::new(ErrorKind::Conflict, "the release history says otherwise"));
        }
        // The same said once more by somebody else changes nothing.
        let released = matches!(
            version.relationship,
            Relationship::Newer(RelationBasis::ReleaseHistory) | Relationship::Older(RelationBasis::ReleaseHistory)
        );
        if released && matches!(choice, RelationChoice::Newer | RelationChoice::Older) {
            return Ok(());
        }
        version.order_from = matches!(choice, RelationChoice::Newer | RelationChoice::Older).then(|| "You".into());
        version.relationship = match choice {
            RelationChoice::Newer => Relationship::Newer(RelationBasis::Person),
            RelationChoice::Older => Relationship::Older(RelationBasis::Person),
            RelationChoice::Alternative => Relationship::Alternative,
            RelationChoice::Divergent => Relationship::Divergent,
            RelationChoice::Clear => Relationship::Unknown,
        };
        Ok(())
    }
}
