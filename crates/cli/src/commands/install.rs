//! Every change of a folder goes the same way: preview, say from what to what,
//! and install only with `--yes`. Also finishing or undoing interrupted ones.

use std::path::Path;

use serde_json::{Value, json};
use udm_api::{
    ChangeList, ConflictChoice, ConflictReason, InstallRequest, InstallSummary, JobOutcome, RecoveryAction,
    TransactionId, UpdatePreview, UpdateSource, format,
};
use udm_core::{Error, ErrorKind};

use super::words::{label_json, label_text, relationship, table};
use crate::args::{Conflicts, InstallChoices};
use crate::find;
use crate::report::{Failed, Report, exit};
use crate::session::Session;

fn change_json(change: &ChangeList) -> Value {
    let examples: Vec<String> = change.examples.iter().map(ToString::to_string).collect();
    json!({ "count": change.count, "bytes": change.bytes, "examples": examples })
}

fn preview_json(preview: &UpdatePreview) -> Value {
    let conflicts: Vec<Value> = preview
        .conflicts
        .iter()
        .map(|conflict| {
            let reason = match conflict.reason {
                ConflictReason::ModifiedLocally => "changedByYou",
                ConflictReason::UntrackedInTheWay => "fileInTheWay",
            };
            json!({ "path": conflict.path.to_string(), "reason": reason })
        })
        .collect();
    json!({
        "item": preview.item_name,
        "from": preview.from.as_ref().map(label_json),
        "to": label_json(&preview.to),
        "relationship": relationship(preview.relationship).0,
        "downloadBytes": preview.download_bytes,
        "fullSize": preview.full_size,
        "reusedBytes": preview.reused_bytes,
        "unavailableBytes": preview.unavailable_bytes,
        "temporaryBytes": preview.disk.peak_temporary,
        "changeInSize": preview.disk.final_change,
        "keptHistoryBytes": preview.disk.kept_history,
        "added": change_json(&preview.added),
        "modified": change_json(&preview.modified),
        "removed": change_json(&preview.removed),
        "moved": change_json(&preview.moved),
        "notRestored": change_json(&preview.not_restored),
        "switchedOff": preview.dropped_packages,
        "conflicts": conflicts,
        "openPrograms": preview.blocked_by,
    })
}

/// From what to what, which is said before anything else.
fn direction(preview: &UpdatePreview) -> String {
    format!(
        "{}\n  from: {}\n  to:   {} (compared with the installed version: {})",
        preview.item_name,
        preview.from.as_ref().map_or_else(|| "no version yet".to_owned(), label_text),
        label_text(&preview.to),
        relationship(preview.relationship).1,
    )
}

fn details(preview: &UpdatePreview) -> String {
    let mut text = String::new();
    for (title, change) in [
        ("Added", &preview.added),
        ("Changed", &preview.modified),
        ("Removed", &preview.removed),
        ("Moved", &preview.moved),
    ] {
        if change.count > 0 {
            let files = format::plural(change.count, "file", "files");
            text += &format!("  {title}: {files}, {}\n", format::bytes(change.bytes));
        }
    }
    text += &match preview.download_bytes {
        0 => "  To download: nothing\n".to_owned(),
        some => format!("  To download: {} of {}\n", format::bytes(some), format::bytes(preview.full_size)),
    };
    text += &format!("  Space needed while installing: {}\n", format::bytes(preview.disk.peak_temporary));
    if preview.disk.kept_history > 0 {
        text += &format!("  Extra space to keep the previous version: {}\n", format::bytes(preview.disk.kept_history));
    }
    if preview.not_restored.count > 0 {
        let files = format::plural(preview.not_restored.count, "file", "files");
        text +=
            &format!("  Cannot be put back, because the original is not on this PC: {files}. They stay as they are.\n");
        for path in &preview.not_restored.examples {
            text += &format!("    {path}\n");
        }
    }
    for name in &preview.dropped_packages {
        text += &format!("  Will be switched off, because it does not fit: {name}\n");
    }
    for conflict in &preview.conflicts {
        let why = match conflict.reason {
            ConflictReason::ModifiedLocally => "you changed it",
            ConflictReason::UntrackedInTheWay => "a file of yours is in the way",
        };
        text += &format!("  Conflict: {} ({why})\n", conflict.path);
    }
    for program in &preview.blocked_by {
        text += &format!("  Close this program first: {program}\n");
    }
    text
}

/// Where originals that are gone can come from.
fn how_to_get_back(launcher: Option<&str>) -> String {
    match launcher {
        Some(launcher) => format!("  To get them back, let {launcher} check the files of the game."),
        None => "  To get them back, repair or reinstall the program.".into(),
    }
}

fn summary_json(summary: &InstallSummary) -> Value {
    json!({
        "downloadedBytes": summary.downloaded_bytes,
        "reusedBytes": summary.reused_bytes,
        "fullSize": summary.full_size,
        "keptPrevious": summary.kept_previous,
    })
}

/// What was installed, and how much of it was here already.
fn installed_text(title: &str, summary: &InstallSummary) -> String {
    let reused = format::bytes(summary.reused_bytes);
    match summary.downloaded_bytes {
        0 => format!("Installed {title}. Nothing had to be downloaded."),
        some => format!("Installed {title}. Reused {reused}, obtained {}.", format::bytes(some)),
    }
}

fn run(session: &Session, source: UpdateSource, choices: &InstallChoices) -> Result<Report, Failed> {
    let profile = matches!(source, UpdateSource::Profile { .. });
    let JobOutcome::Preview(preview) = session.run(|b| b.preview_update(source))? else {
        return Err(Error::internal("a preview ended without a result").into());
    };
    let preview_json = preview_json(&preview);
    let report = |installed: bool, text: String, result: Value, code: u8| {
        Report::new(text, json!({ "installed": installed, "preview": preview_json, "result": result })).with_code(code)
    };
    session.say(&direction(&preview));
    let changes = [&preview.added, &preview.modified, &preview.removed, &preview.moved];
    // A profile is recorded even where it changes no file.
    if !profile && changes.iter().all(|change| change.count == 0) {
        return Ok(report(false, "The folder already holds this. Nothing to do.".into(), Value::Null, exit::DONE));
    }
    session.say(details(&preview).trim_end());
    if preview.not_restored.count > 0
        && let UpdateSource::Profile { item, .. } = preview.source
    {
        session.say(&how_to_get_back(session.backend.item(item)?.item.origin.as_deref()));
    }

    let stopped_by_conflicts = !preview.conflicts.is_empty() && matches!(choices.conflicts, Conflicts::Stop);
    let keep_previous = !choices.discard_previous && (choices.keep_previous || preview.keep_previous_default);
    let why = if preview.unavailable_bytes > 0 {
        Some("Some data is not available right now.")
    } else if !preview.blocked_by.is_empty() {
        Some("A program still uses the files.")
    } else if !preview.disk.is_sufficient(keep_previous) {
        Some("There is not enough free space.")
    } else if stopped_by_conflicts {
        Some("Choose what happens to your files with --conflicts keep-copies or overwrite.")
    } else {
        None
    };
    if let Some(why) = why {
        return Ok(report(false, format!("Nothing was changed. {why}"), Value::Null, exit::REFUSED));
    }
    if !choices.confirm.yes {
        let text = "Nothing was changed. Run again with --yes to install.".into();
        return Ok(report(false, text, Value::Null, exit::UNCONFIRMED));
    }
    let request = InstallRequest {
        preview: preview.id,
        keep_previous,
        conflicts: match choices.conflicts {
            Conflicts::Stop => ConflictChoice::Stop,
            Conflicts::KeepCopies => ConflictChoice::KeepCopies,
            Conflicts::Overwrite => ConflictChoice::Overwrite,
        },
    };
    let JobOutcome::Installed(summary) = session.run(|b| b.install(request))? else {
        return Err(Error::internal("an installation ended without a result").into());
    };
    let mut text = installed_text(preview.to.title(), &summary);
    if summary.kept_previous {
        text += " The previous version was kept.";
    }
    Ok(report(true, text, summary_json(&summary), exit::DONE))
}

pub fn switch(session: &Session, item: &str, version: &str, choices: &InstallChoices) -> Result<Report, Failed> {
    let item = find::item(&*session.backend, item)?.id;
    let build = find::version(&*session.backend, item, version)?.build;
    run(session, UpdateSource::Version { item, build }, choices)
}

pub fn restore(session: &Session, item: &str, choices: &InstallChoices) -> Result<Report, Failed> {
    let item = find::item(&*session.backend, item)?.id;
    run(session, UpdateSource::Restore { item }, choices)
}

pub(super) fn profile(
    session: &Session,
    item: udm_api::CollectionId,
    profile: Option<udm_api::ProfileId>,
    choices: &InstallChoices,
) -> Result<Report, Failed> {
    run(session, UpdateSource::Profile { item, profile }, choices)
}

pub(super) fn patch(session: &Session, file: &Path, folder: &Path, choices: &InstallChoices) -> Result<Report, Failed> {
    let full = |path: &Path| std::path::absolute(path).map_err(Error::io("could not resolve", path));
    run(session, UpdateSource::Patch { file: full(file)?, folder: full(folder)? }, choices)
}

pub fn recover(session: &Session, id: Option<&str>, finish: bool, restore: bool) -> Result<Report, Failed> {
    let interrupted = session.backend.interrupted_updates()?;
    let Some(id) = id else {
        let rows: Vec<Vec<String>> = interrupted
            .iter()
            .map(|update| vec![update.id.0.to_string(), update.item_name.clone(), update.path.display().to_string()])
            .collect();
        let text = if rows.is_empty() { "No update was interrupted.".to_owned() } else { table(&rows) };
        let updates: Vec<Value> = interrupted
            .iter()
            .map(|update| {
                json!({
                    "id": update.id.0.to_string(),
                    "item": update.item_name,
                    "path": update.path,
                    "canContinue": update.can_continue,
                    "canRestore": update.can_restore,
                })
            })
            .collect();
        return Ok(Report::new(text, json!({ "interrupted": updates })));
    };
    let action = match (finish, restore) {
        (true, false) => RecoveryAction::Continue,
        (false, true) => RecoveryAction::Restore,
        _ => {
            let message = "say --continue to finish the update or --restore to undo it";
            return Err(Error::new(ErrorKind::NotPossible, message).into());
        }
    };
    let found = interrupted.iter().find(|update| update.id.0.to_string() == id);
    let unknown = || Error::new(ErrorKind::NotFound, "there is no interrupted update with this id");
    let id: TransactionId = found.ok_or_else(unknown)?.id;
    session.run(|b| b.resolve_interrupted(id, action))?;
    Ok(Report::done(if finish { "The update was finished." } else { "The previous files were restored." }))
}
