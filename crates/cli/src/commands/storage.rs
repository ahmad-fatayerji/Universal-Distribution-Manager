//! Kept versions, space and cleaning up.

use serde_json::{Value, json};
use udm_api::{JobOutcome, RetentionPolicy, format};
use udm_core::{Error, ErrorKind};

use super::words::table;
use crate::find;
use crate::report::{Failed, Report, exit};
use crate::session::Session;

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

pub fn keep(session: &Session, item: &str, policy: &str) -> Result<Report, Failed> {
    let policy = parse_policy(policy)?;
    let item = find::item(&*session.backend, item)?;
    session.backend.set_retention(item.id, policy)?;
    Ok(Report::done("Saved. Nothing was removed; \"clean-up\" shows what could go now."))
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
    let text = format!(
        "{}\nApp data: {}\nTemporary: {}\nCan be freed: {}\nFree on the drive: {} of {}",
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
    let nothing = preview.freed_bytes == 0 && preview.removed_versions.is_empty();
    let report = |cleaned: bool, text: String, freed: u64, code: u8| {
        let json = json!({
            "cleaned": cleaned,
            "removed": removed,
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
