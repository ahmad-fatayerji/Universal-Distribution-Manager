//! The versions of an item.

use serde_json::{Value, json};
use udm_api::{Availability, CalendarDate, CopyState, RelationChoice, VersionEdit, VersionInfo, format};
use udm_core::{Error, ErrorKind};

use super::storage::changer;
use super::words::{label_json, relationship, table};
use crate::args::{Relation, VersionCommand};
use crate::find;
use crate::report::{Failed, Report};
use crate::session::Session;

fn availability(availability: Availability) -> &'static str {
    match availability {
        Availability::Installed => "installed",
        Availability::Offline => "offline",
        Availability::NeedsDownload => "needsDownload",
        Availability::Unavailable => "unavailable",
    }
}

pub(super) fn version_json(version: &VersionInfo) -> Value {
    json!({
        "version": label_json(&version.label()),
        "number": version.number.as_ref().map(|number| &number.value),
        "name": version.custom_name.as_ref().map(|name| &name.value),
        "released": version.dates.released.as_ref().map(|date| date.value.iso()),
        "current": version.is_current,
        "relationship": relationship(version.relationship).0,
        "availability": availability(version.availability),
        "pinned": version.pinned,
        "size": version.full_size,
        "files": version.file_count,
        "keptBytes": version.kept_bytes,
        "downloadBytes": version.download_bytes,
    })
}

pub(super) fn text(versions: &[VersionInfo]) -> String {
    let mut rows = vec![["Id", "Version", "Date", "Status", "Availability", "Size"].map(str::to_owned).to_vec()];
    for version in versions {
        let pinned = if version.pinned { ", pinned" } else { "" };
        rows.push(vec![
            find::short(version.build),
            version.title().to_owned(),
            version.dates.headline().to_string(),
            format!("{}{pinned}", version.status().label()),
            version.availability.label().to_owned(),
            format::bytes(version.full_size),
        ]);
    }
    table(&rows)
}

pub fn list(session: &Session, typed: &str) -> Result<Report, Failed> {
    let item = find::item(&*session.backend, typed)?;
    let versions = session.backend.versions(item.id)?;
    let json = json!({ "versions": versions.iter().map(version_json).collect::<Vec<_>>() });
    Ok(Report::new(text(&versions), json))
}

pub fn change(session: &Session, command: VersionCommand) -> Result<Report, Failed> {
    let backend = &*session.backend;
    let pair = |item: &str, version: &str| -> udm_core::Result<_> {
        let item = find::item(backend, item)?;
        let version = find::version(backend, item.id, version)?;
        Ok((item.id, version))
    };
    match command {
        VersionCommand::Set { item, version, number, name, released, notes } => {
            let (item, version) = pair(&item, &version)?;
            let release_date = released
                .map(|text| {
                    let wrong = || Error::new(ErrorKind::NotPossible, "write the date as 2026-12-28");
                    CalendarDate::parse_iso(&text).ok_or_else(wrong)
                })
                .transpose()?;
            backend.edit_version(item, version.build, VersionEdit { number, name, release_date, notes })?;
            let changed = find::version(backend, item, &version.build.to_string())?;
            Ok(Report::new(format!("Saved: {}", changed.title()), version_json(&changed)))
        }
        VersionCommand::Relate { item, version, relation, other } => {
            let (id, subject) = pair(&item, &version)?;
            let object = find::version(backend, id, &other)?;
            let choice = match relation {
                Relation::Newer => RelationChoice::Newer,
                Relation::Older => RelationChoice::Older,
                Relation::Alternative => RelationChoice::Alternative,
                Relation::Different => RelationChoice::Divergent,
                Relation::Clear => RelationChoice::Clear,
            };
            backend.relate_versions(id, subject.build, choice, object.build)?;
            Ok(Report::done("Saved."))
        }
        VersionCommand::Pin { item, version } => {
            let (id, version) = pair(&item, &version)?;
            backend.set_version_pinned(id, version.build, true)?;
            let detail = backend.item(id)?;
            let mut text = format!("{} is kept until you unpin it.", version.title());
            let changer = changer(detail.item.origin.as_deref());
            match detail.copy {
                CopyState::Complete(_) => {}
                CopyState::Off => {
                    text += &format!(
                        " That holds when this app replaces it. To keep it also when {changer} does, run: keep ITEM --copy on"
                    );
                }
                CopyState::Making { .. } | CopyState::Behind { .. } => {
                    text += &format!(" When {changer} replaces it, that holds only once the safety copy is complete.");
                }
            }
            Ok(Report::done(text))
        }
        VersionCommand::Unpin { item, version } => {
            let (id, version) = pair(&item, &version)?;
            backend.set_version_pinned(id, version.build, false)?;
            Ok(Report::done(format!("{} is no longer pinned.", version.title())))
        }
    }
}
