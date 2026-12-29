//! Items: listing, adding, scanning, checking.

use std::path::PathBuf;

use serde_json::{Value, json};
use udm_api::{AddFolder, ItemStatus, JobOutcome, LibraryItem, LocalChanges, format};
use udm_core::Error;

use super::versions;
use super::words::{label_json, label_text, relationship, table};
use crate::find;
use crate::report::{Failed, Report, exit};
use crate::session::Session;

fn status(status: &ItemStatus) -> (&'static str, String) {
    match status {
        ItemStatus::Preparing => ("preparing", "Preparing".into()),
        ItemStatus::Ready => ("ready", "Ready".into()),
        ItemStatus::OtherVersionAvailable { version, relationship: order, .. } => {
            let words = match relationship(*order).0 {
                "newer" => "Newer version available",
                "older" => "Older version available",
                _ => "Different version available",
            };
            ("otherVersionAvailable", format!("{words}: {}", version.title()))
        }
        ItemStatus::ChangedLocally => ("changedLocally", "Files changed".into()),
        ItemStatus::NeedsRecovery => ("needsRecovery", "Update interrupted".into()),
        ItemStatus::Missing => ("missing", "Folder missing".into()),
        ItemStatus::Busy => ("busy", "Busy".into()),
    }
}

fn item_json(item: &LibraryItem) -> Value {
    json!({
        "id": item.id.to_string(),
        "name": item.name,
        "path": item.path,
        "status": status(&item.status).0,
        "version": item.version.as_ref().map(label_json),
        "size": item.size,
        "files": item.file_count,
        "keptBytes": item.history_bytes,
        "profile": item.active_profile,
    })
}

pub fn list(session: &Session) -> Result<Report, Failed> {
    let items = session.backend.library()?;
    let mut rows = vec![["Name", "Version", "Size", "Status", "Folder"].map(str::to_owned).to_vec()];
    for item in &items {
        rows.push(vec![
            item.name.clone(),
            item.version.as_ref().map_or_else(String::new, |version| version.title().to_owned()),
            format::bytes(item.size),
            status(&item.status).1,
            item.path.display().to_string(),
        ]);
    }
    let text = if items.is_empty() { "The library is empty.".to_owned() } else { table(&rows) };
    Ok(Report::new(text, json!({ "items": items.iter().map(item_json).collect::<Vec<_>>() })))
}

pub fn discover(session: &Session) -> Result<Report, Failed> {
    let games = session.backend.discover_games()?;
    let rows: Vec<Vec<String>> = games
        .iter()
        .map(|game| {
            let added = if game.already_added { "added" } else { "" };
            vec![game.name.clone(), game.launcher.clone(), added.to_owned(), game.path.display().to_string()]
        })
        .collect();
    let text = if games.is_empty() { "No games were found.".to_owned() } else { table(&rows) };
    let games: Vec<Value> = games
        .iter()
        .map(|game| {
            json!({ "name": game.name, "path": game.path, "launcher": game.launcher, "added": game.already_added })
        })
        .collect();
    Ok(Report::new(text, json!({ "games": games })))
}

pub fn add(session: &Session, path: PathBuf, name: Option<String>, exclude: Vec<String>) -> Result<Report, Failed> {
    let path = std::path::absolute(&path).map_err(Error::io("could not resolve", &path))?;
    let name = match name {
        Some(name) => name,
        None => session.backend.inspect_path(&path)?.name,
    };
    let (id, job) = session.backend.add_folder(AddFolder { path, name, exclude })?;
    session.wait(job)?;
    let item = session.backend.item(id)?.item;
    let version = item.version.as_ref().map_or_else(|| "nothing yet".to_owned(), label_text);
    let text = format!(
        "Added {} ({}, {}). Version: {version}",
        item.name,
        format::plural(item.file_count, "file", "files"),
        format::bytes(item.size),
    );
    Ok(Report::new(text, json!({ "item": item_json(&item) })))
}

pub fn remove(session: &Session, typed: &str, yes: bool) -> Result<Report, Failed> {
    let item = find::item(&*session.backend, typed)?;
    if !yes {
        let text = format!(
            "This forgets {} and everything kept of it. The files in {} stay.\nRun again with --yes to do it.",
            item.name,
            item.path.display()
        );
        return Ok(
            Report::new(text, json!({ "removed": false, "item": item_json(&item) })).with_code(exit::UNCONFIRMED)
        );
    }
    session.backend.remove_item(item.id)?;
    Ok(Report::new(format!("Removed {}.", item.name), json!({ "removed": true, "item": item_json(&item) })))
}

pub fn scan(session: &Session, typed: &str) -> Result<Report, Failed> {
    let item = find::item(&*session.backend, typed)?;
    let JobOutcome::Scanned { changed, build } = session.run(|b| b.scan(item.id))? else {
        return Err(Error::internal("a scan ended without saying what it found").into());
    };
    let version = find::version(&*session.backend, item.id, &build.to_string())?.label();
    let found = if changed { "A new version was recorded" } else { "Nothing changed" };
    Ok(Report::new(
        format!("{found}: {}", label_text(&version)),
        json!({ "changed": changed, "version": label_json(&version) }),
    ))
}

pub fn check(session: &Session, typed: &str) -> Result<Report, Failed> {
    let item = find::item(&*session.backend, typed)?;
    let JobOutcome::Checked(report) = session.run(|b| b.check_files(item.id))? else {
        return Err(Error::internal("a check ended without a result").into());
    };
    let mut text = format!(
        "Checked {} ({}).\n",
        format::plural(report.checked_files, "file", "files"),
        format::bytes(report.checked_bytes)
    );
    for (title, paths) in [("Changed", &report.modified), ("Missing", &report.missing), ("Additional", &report.extra)] {
        for path in paths {
            text += &format!("{title}: {path}\n");
        }
    }
    text += if report.is_healthy() { "All files of the version are as they should be." } else { "Files differ." };
    let names = |paths: &[udm_api::RelPath]| paths.iter().map(ToString::to_string).collect::<Vec<_>>();
    let json = json!({
        "healthy": report.is_healthy(),
        "files": report.checked_files,
        "bytes": report.checked_bytes,
        "changed": names(&report.modified),
        "missing": names(&report.missing),
        "additional": names(&report.extra),
    });
    let code = if report.is_healthy() { exit::DONE } else { exit::DIFFERENT };
    Ok(Report::new(text, json).with_code(code))
}

pub fn show(session: &Session, typed: &str) -> Result<Report, Failed> {
    let item = find::item(&*session.backend, typed)?;
    let detail = session.backend.item(item.id)?;
    let item = &detail.item;
    let version = item.version.as_ref().map_or_else(|| "not scanned yet".to_owned(), label_text);
    let mut text = format!(
        "{}\n  Folder: {}\n  Status: {}\n  Version: {version}\n  Size: {} in {}\n  Kept: {}\n\n",
        item.name,
        item.path.display(),
        status(&item.status).1,
        format::bytes(item.size),
        format::plural(item.file_count, "file", "files"),
        format::bytes(item.history_bytes),
    );
    if let Some(changes) = &detail.changes {
        text += &changes_text(changes);
    }
    text += &versions::text(&detail.versions);
    let json = json!({
        "item": item_json(item),
        "changes": detail.changes.as_ref().map(changes_json),
        "versions": detail.versions.iter().map(versions::version_json).collect::<Vec<_>>(),
    });
    Ok(Report::new(text, json))
}

fn changes_text(changes: &LocalChanges) -> String {
    let files = format::plural(changes.files.count, "file differs", "files differ");
    let mut text = format!("  Since it was recorded: {files}, {}\n", format::bytes(changes.files.bytes));
    for path in &changes.files.examples {
        text += &format!("    {path}\n");
    }
    if let Some(launcher) = &changes.updated_by {
        text += &format!("  {launcher} has updated the program since.\n");
    }
    if !changes.leave_out.is_empty() {
        text += &format!("  Could be left out: {}\n", changes.leave_out.join(", "));
    }
    text + "\n"
}

fn changes_json(changes: &LocalChanges) -> Value {
    json!({
        "files": changes.files.count,
        "bytes": changes.files.bytes,
        "examples": changes.files.examples.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "leaveOut": changes.leave_out,
        "updatedBy": changes.updated_by,
    })
}

pub fn rename(session: &Session, typed: &str, name: &str) -> Result<Report, Failed> {
    let item = find::item(&*session.backend, typed)?;
    session.backend.rename_item(item.id, name)?;
    Ok(Report::done(format!("Renamed {} to {}.", item.name, name.trim())))
}
