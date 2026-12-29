//! Kept versions, space and cleaning up.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use udm_api::{CopyBehind, CopyState, JobInfo, JobKind, JobOutcome, RetentionPolicy, VersionLabel, format};
use udm_core::{CollectionId, Error, ErrorKind};

use super::words::table;
use crate::args::Toggle;
use crate::find;
use crate::report::{Failed, Report, exit, tell};
use crate::session::{POLL, ProgressLine, Session};

/// How often it is asked what the copy waits for while it is being made.
const ASK_AGAIN: Duration = Duration::from_secs(1);

/// `512`, `20GB`, `1.5 TB`.
pub(super) fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim().to_ascii_uppercase();
    let number_end = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let number: f64 = text[..number_end].parse().ok()?;
    let shift = match text[number_end..].trim() {
        "" | "B" => 0,
        "KB" => 10,
        "MB" => 20,
        "GB" => 30,
        "TB" => 40,
        _ => return None,
    };
    Some((number * (1u64 << shift) as f64) as u64)
}

pub(super) fn parse_policy(text: &str) -> udm_core::Result<RetentionPolicy> {
    let text = text.to_ascii_lowercase();
    let policy = match text.split_once(':') {
        Some(("last", count)) => count.parse().ok().map(RetentionPolicy::KeepLast),
        Some(("budget", size)) => parse_size(size).map(|max_bytes| RetentionPolicy::Budget { max_bytes }),
        Some(_) => None,
        None => match text.as_str() {
            "latest" => Some(RetentionPolicy::LatestOnly),
            "previous" => Some(RetentionPolicy::KeepPrevious),
            "all" => Some(RetentionPolicy::KeepAll),
            "pinned" => Some(RetentionPolicy::PinnedOnly),
            "list" => Some(RetentionPolicy::ListOnly),
            _ => None,
        },
    };
    let message = "choose latest, previous, last:N, all, pinned, list or budget:SIZE";
    policy.ok_or_else(|| Error::new(ErrorKind::NotPossible, message))
}

/// The word that [`parse_policy`] reads back.
pub(super) fn policy_word(policy: RetentionPolicy) -> String {
    match policy {
        RetentionPolicy::LatestOnly => "latest".into(),
        RetentionPolicy::KeepPrevious => "previous".into(),
        RetentionPolicy::KeepLast(count) => format!("last:{count}"),
        RetentionPolicy::KeepAll => "all".into(),
        RetentionPolicy::PinnedOnly => "pinned".into(),
        RetentionPolicy::ListOnly => "list".into(),
        RetentionPolicy::Budget { max_bytes } => format!("budget:{max_bytes}"),
    }
}

/// Who may change the folder, in words.
pub(super) fn changer(origin: Option<&str>) -> &str {
    origin.unwrap_or("another program")
}

fn copy_words(state: &CopyState) -> String {
    let can = |complete: &Option<VersionLabel>| match complete {
        Some(version) => format!(" {} can be restored.", version.title()),
        None => " No version can be restored from it yet.".to_owned(),
    };
    let going_on = "\"keep ITEM --copy on\" goes on with it";
    match state {
        CopyState::Off => "No safety copy.".into(),
        CopyState::Complete(version) => format!("Safety copy complete: {} can be restored.", version.title()),
        CopyState::Making { complete, .. } => {
            format!("The safety copy is not finished; {going_on}.{}", can(complete))
        }
        CopyState::Behind { complete, why } => {
            let why = match why {
                CopyBehind::FolderChanged => "the files changed; \"scan\" records them and copies them".into(),
                CopyBehind::LauncherUpdating => format!("the launcher is changing the files; {going_on} afterwards"),
                CopyBehind::FileInUse => format!("another program is using a file; {going_on} afterwards"),
                CopyBehind::NotConnected => "a drive is not connected".into(),
                CopyBehind::NotEnoughSpace { needed, free } => {
                    format!("it needs {} and {} are free", format::bytes(*needed), format::bytes(*free))
                }
                CopyBehind::NotMade => format!("it has not been finished; {going_on}"),
                CopyBehind::Failed => format!("making it failed; {going_on}"),
            };
            format!("The safety copy is not up to date: {why}.{}", can(complete))
        }
    }
}

fn copy_json(state: &CopyState) -> Value {
    let (word, complete) = match state {
        CopyState::Off => ("off", None),
        CopyState::Complete(version) => ("complete", Some(version)),
        CopyState::Making { complete, .. } => ("making", complete.as_ref()),
        CopyState::Behind { complete, .. } => ("behind", complete.as_ref()),
    };
    json!({ "state": word, "canRestore": complete.map(|version| version.title().to_owned()) })
}

/// Waits for the safety copy of an item, because the task ends with this
/// program: until it is complete, waits for something itself or cannot be made.
/// Ctrl+C leaves the rest for another time; what is stored by then stays.
fn finish_copy(session: &Session, id: CollectionId) -> Result<CopyState, Failed> {
    let mut line = ProgressLine::default();
    let state = loop {
        let state = session.backend.item(id)?.copy;
        if !matches!(state, CopyState::Making { .. }) || udm_platform::interrupted() {
            break state;
        }
        // Asking for the whole item can take longer than a look at the task.
        let until = Instant::now() + ASK_AGAIN;
        while Instant::now() < until && !udm_platform::interrupted() {
            let jobs = session.backend.jobs()?;
            let making = |job: &&JobInfo| job.kind == JobKind::KeepCopy && job.collection == Some(id);
            let Some(job) = jobs.iter().filter(making).find(|job| job.state.is_active()) else { break };
            line.show(session, job);
            std::thread::sleep(POLL);
        }
        // What was just recorded is taken up a moment later.
        std::thread::sleep(POLL);
    };
    line.clear();
    Ok(state)
}

/// The safety copies of what a command has recorded. One that cannot be made
/// does not make the command fail: that has done what it was asked to.
pub fn finish_copies(session: &Session) -> Result<(), Failed> {
    for id in session.take_recorded() {
        // It may be known under another id by now, or not at all.
        let Ok(detail) = session.backend.item(id) else { continue };
        if detail.copy != CopyState::Off {
            let state = finish_copy(session, id)?;
            if !matches!(state, CopyState::Complete(_)) {
                tell(&format!("{}: {}", detail.item.name, copy_words(&state)));
            }
        }
    }
    Ok(())
}

pub fn keep(session: &Session, item: &str, policy: Option<&str>, copy: Option<Toggle>) -> Result<Report, Failed> {
    let policy = policy.map(parse_policy).transpose()?;
    let item = find::item(&*session.backend, item)?;
    let mut said = Vec::new();
    if let Some(policy) = policy {
        session.backend.set_retention(item.id, policy)?;
        said.push("Saved. Nothing was removed; \"clean-up\" shows what could go now.".to_owned());
    }
    match copy {
        Some(Toggle::On) => {
            let needs = session.backend.keep_copy_needs(item.id)?;
            session.backend.set_keep_copy(item.id, true)?;
            session.say(&format!(
                "Keeping a copy so that you can go back after {} updates it. Needs up to {} in {} ({} free).",
                changer(item.origin.as_deref()),
                format::bytes(needs.bytes),
                needs.folder.display(),
                format::bytes(needs.free_bytes)
            ));
            finish_copy(session, item.id)?;
        }
        Some(Toggle::Off) => {
            session.backend.set_keep_copy(item.id, false)?;
            said.push("The safety copy is off. Nothing was removed; \"clean-up\" frees its space.".to_owned());
        }
        None => {}
    }
    let detail = session.backend.item(item.id)?;
    if copy != Some(Toggle::Off) && (policy.is_none() || copy.is_some()) {
        said.push(copy_words(&detail.copy));
    }
    if policy.is_none() && copy.is_none() {
        said.insert(0, format!("Earlier versions: {}", policy_word(detail.retention)));
    }
    let json = json!({ "retention": policy_word(detail.retention), "copy": copy_json(&detail.copy) });
    Ok(Report::new(said.join("\n"), json))
}

pub fn overview(session: &Session) -> Result<Report, Failed> {
    let overview = session.backend.storage_overview()?;
    let mut rows =
        vec![["Item", "Installed", "Kept versions", "Add-ons", "As full copies"].map(str::to_owned).to_vec()];
    for item in &overview.items {
        rows.push(vec![
            item.name.clone(),
            format::bytes(item.installed_bytes),
            format!("{} ({})", format::bytes(item.history_bytes), item.kept_versions),
            format::bytes(item.profile_bytes),
            format::bytes(item.logical_history_bytes),
        ]);
    }
    let copies: String = overview
        .items
        .iter()
        .filter(|item| item.copy_bytes > 0)
        .map(|item| format!("\nSafety copy of {}: {}", item.name, format::bytes(item.copy_bytes)))
        .collect();
    let text = format!(
        "{}{copies}\nApp data: {}\nTemporary: {}\nCan be freed: {}\nFree on the drive: {} of {}",
        table(&rows),
        format::bytes(overview.database_bytes),
        format::bytes(overview.temporary_bytes),
        format::bytes(overview.reclaimable_bytes),
        format::bytes(overview.disk_free),
        format::bytes(overview.disk_total),
    );
    let items: Vec<Value> = overview
        .items
        .iter()
        .map(|item| {
            json!({
                "id": item.id.to_string(),
                "name": item.name,
                "installedBytes": item.installed_bytes,
                "keptBytes": item.history_bytes,
                "copyBytes": item.copy_bytes,
                "addonBytes": item.profile_bytes,
                "fullCopyBytes": item.logical_history_bytes,
                "keptVersions": item.kept_versions,
            })
        })
        .collect();
    let json = json!({
        "items": items,
        "appDataBytes": overview.database_bytes,
        "temporaryBytes": overview.temporary_bytes,
        "reclaimableBytes": overview.reclaimable_bytes,
        "diskFree": overview.disk_free,
        "diskTotal": overview.disk_total,
    });
    Ok(Report::new(text, json))
}

pub fn clean_up(session: &Session, item: Option<&str>, yes: bool) -> Result<Report, Failed> {
    let id = item.map(|item| find::item(&*session.backend, item)).transpose()?.map(|item| item.id);
    let preview = session.backend.preview_cleanup(id)?;
    let removed: Vec<Value> =
        preview.removed_versions.iter().map(|(item, version)| json!({ "item": item, "version": version })).collect();
    let mut text = String::new();
    for (item, version) in &preview.removed_versions {
        text += &format!("Can no longer be restored: {item}, {version}\n");
    }
    for item in &preview.removed_copies {
        text += &format!("The safety copy of {item} would be removed\n");
    }
    let nothing = preview.freed_bytes == 0 && preview.removed_versions.is_empty() && preview.removed_copies.is_empty();
    let report = |cleaned: bool, text: String, freed: u64, code: u8| {
        let json = json!({
            "cleaned": cleaned,
            "removed": removed,
            "removedCopies": preview.removed_copies,
            "freedBytes": freed,
            "temporaryBytes": preview.temporary_bytes,
        });
        Ok(Report::new(text, json).with_code(code))
    };
    if nothing {
        return report(false, "There is nothing to free up.".into(), 0, exit::DONE);
    }
    if !yes {
        text += &format!("{} would be freed. Run again with --yes to do it.", format::bytes(preview.freed_bytes));
        return report(false, text, preview.freed_bytes, exit::UNCONFIRMED);
    }
    session.say(text.trim_end());
    let JobOutcome::CleanedUp { freed_bytes } = session.run(|b| b.clean_up(id))? else {
        return Err(Error::internal("cleaning up ended without a result").into());
    };
    report(true, format!("Freed {}.", format::bytes(freed_bytes)), freed_bytes, exit::DONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policies_and_sizes_are_read() {
        assert_eq!(parse_size("512"), Some(512));
        assert_eq!(parse_size("1.5 KB"), Some(1536));
        assert_eq!(parse_size("20gb"), Some(20 << 30));
        assert_eq!(parse_size("many"), None);
        assert_eq!(parse_policy("Last:3").unwrap(), RetentionPolicy::KeepLast(3));
        assert_eq!(parse_policy("budget:1GB").unwrap(), RetentionPolicy::Budget { max_bytes: 1 << 30 });
        assert_eq!(parse_policy("latest").unwrap(), RetentionPolicy::LatestOnly);
        for policy in [RetentionPolicy::KeepPrevious, RetentionPolicy::Budget { max_bytes: 3000 }] {
            assert_eq!(parse_policy(&policy_word(policy)).unwrap(), policy);
        }
        for wrong in ["", "last:x", "budget:", "some:1"] {
            assert!(parse_policy(wrong).is_err(), "{wrong}");
        }
    }
}
