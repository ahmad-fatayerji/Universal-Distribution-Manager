//! What Home lists and says about each folder, decided apart from how it is
//! drawn.

use udm_api::{
    BuildId, CollectionId, ItemStatus, JobInfo, JobKind, JobState, LibraryItem, Relationship, UNKNOWN_VERSION,
};

/// Longer names of versions do not fit on the button.
const BUTTON_NAME: usize = 16;

/// Indices of the folders that match the search: what waits for a decision
/// first, then the most recently opened, then those never opened, the latest
/// change first.
pub fn order(items: &[LibraryItem], recent: &[CollectionId], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let mut shown: Vec<usize> = (0..items.len())
        .filter(|&at| {
            let item = &items[at];
            query.is_empty()
                || item.name.to_lowercase().contains(&query)
                || item.path.to_string_lossy().to_lowercase().contains(&query)
        })
        .collect();
    let opened: std::collections::HashMap<_, _> = recent.iter().enumerate().map(|(at, id)| (*id, at)).collect();
    shown.sort_by_cached_key(|&at| {
        let item = &items[at];
        let settled = !matches!(item.status, ItemStatus::NeedsRecovery | ItemStatus::Missing);
        let place = opened.get(&item.id).copied().unwrap_or(usize::MAX);
        (settled, place, std::cmp::Reverse(item.last_changed), item.name.to_lowercase())
    });
    shown
}

/// The one thing to do from a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// The version on offer; `name` is all of what the button stands for.
    Get {
        build: BuildId,
        label: String,
        name: String,
    },
    /// The update that was interrupted.
    Recover,
    Find,
}

/// What a row says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub second: String,
    /// A dot in front of it: something waits for a decision.
    pub urgent: bool,
    pub action: Option<Action>,
}

/// What running work is called in a row.
fn doing(job: &JobInfo) -> &'static str {
    match (&job.state, job.kind) {
        (JobState::Paused(_), _) => "Paused",
        (JobState::Queued, _) => "Waiting",
        (_, JobKind::Scan) => "Reading files",
        (_, JobKind::Check) => "Checking files",
        (_, JobKind::Preview) => "Comparing",
        (_, JobKind::Download) => "Getting a version",
        (_, JobKind::Upload) => "Sending",
        (_, JobKind::InstallPatch) => "Applying a patch",
        (_, JobKind::SwitchVersion) => "Changing the version",
        (_, JobKind::SwitchProfile) => "Changing the add-ons",
        (_, JobKind::CreatePatch) => "Creating a patch",
        (_, JobKind::ImportPackage) => "Adding an add-on",
        (_, JobKind::Share) => "Getting ready to offer",
        (_, JobKind::Recovery) => "Finishing an update",
        (_, JobKind::Export) => "Saving a version file",
        _ => "Working",
    }
}

fn offer(build: BuildId, title: Option<&str>) -> Action {
    let title = title.unwrap_or("it");
    let name = format!("Get {title}");
    let label = if title.chars().count() > BUTTON_NAME { "Get it".to_string() } else { name.clone() };
    Action::Get { build, label, name }
}

/// What the row of a folder says while `job` runs for it, or while nothing does.
pub fn said(item: &LibraryItem, job: Option<&JobInfo>) -> Said {
    let installed = item.version.as_ref().map(|version| version.title.as_deref().unwrap_or(UNKNOWN_VERSION));
    let quiet = |second: String| Said { second, urgent: false, action: None };
    let waits = |second: &str, action| Said { second: second.into(), urgent: true, action: Some(action) };
    match &item.status {
        ItemStatus::NeedsRecovery => return waits("Update interrupted", Action::Recover),
        ItemStatus::Missing => return waits("Not found", Action::Find),
        _ => {}
    }
    if let Some(job) = job {
        return quiet(doing(job).into());
    }
    match &item.status {
        ItemStatus::Preparing => quiet("Reading files".into()),
        ItemStatus::Busy => quiet("Working".into()),
        ItemStatus::ChangedLocally => quiet(match installed {
            Some(name) => format!("{name}, files changed"),
            None => "Files changed".into(),
        }),
        // An older one is not announced here; going back is always possible.
        ItemStatus::OtherVersionAvailable { version, relationship, .. }
            if !matches!(relationship, Relationship::Older(_)) =>
        {
            Said {
                second: installed.unwrap_or("Nothing downloaded yet").into(),
                urgent: false,
                action: Some(offer(version.build, version.title.as_deref())),
            }
        }
        _ => quiet(installed.unwrap_or(UNKNOWN_VERSION).into()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use udm_api::{BuildId, CalendarDate, CollectionId, DateKind, DateLabel, ItemStatus, LibraryItem, VersionLabel};
    use udm_core::version::RelationBasis;

    use super::{Action, Relationship, order, said};

    fn item(name: &str, changed: i64) -> LibraryItem {
        LibraryItem {
            id: CollectionId::new(),
            name: name.into(),
            path: PathBuf::from(format!("D:/Stuff/{name}")),
            status: ItemStatus::Ready,
            version: None,
            size: 1,
            file_count: 1,
            history_bytes: 0,
            active_profile: None,
            shared_with: 0,
            origin: None,
            active_job: None,
            last_changed: changed,
        }
    }

    fn label(title: Option<&str>) -> VersionLabel {
        let date = DateLabel {
            kind: DateKind::Shared,
            date: CalendarDate::new(2026, 1, 1).expect("a date"),
            confidence: None,
        };
        VersionLabel { build: BuildId([1; 32]), title: title.map(Into::into), date }
    }

    #[test]
    fn what_waits_for_a_decision_comes_first_then_the_opened_ones() {
        let mut items = [item("old", 1), item("new", 9), item("seen", 2), item("just", 0)];
        let recent = [items[3].id, items[2].id];
        assert_eq!(order(&items, &recent, ""), [3, 2, 1, 0]);
        assert_eq!(order(&items, &recent, "stuff/ne"), [1]);
        items[0].status = ItemStatus::Missing;
        assert_eq!(order(&items, &recent, ""), [0, 3, 2, 1]);
    }

    #[test]
    fn a_row_says_its_version_and_what_is_not_normal() {
        let mut folder = item("x", 0);
        assert_eq!(said(&folder, None).second, "Unknown version");
        folder.version = Some(label(Some("V2")));
        let plain = said(&folder, None);
        assert_eq!((plain.second.as_str(), plain.urgent, plain.action), ("V2", false, None));
        folder.status = ItemStatus::ChangedLocally;
        assert_eq!(said(&folder, None).second, "V2, files changed");
        folder.status = ItemStatus::NeedsRecovery;
        assert_eq!(said(&folder, None).action, Some(Action::Recover));
        assert!(said(&folder, None).urgent);
    }

    #[test]
    fn only_an_offer_that_is_not_older_has_a_button() {
        let mut folder = item("x", 0);
        folder.version = Some(label(Some("V2")));
        let offered = |title, relationship| ItemStatus::OtherVersionAvailable {
            version: label(title),
            relationship,
            download_bytes: None,
        };
        let get = |folder: &LibraryItem| match said(folder, None).action {
            Some(Action::Get { label, name, .. }) => Some((label, name)),
            _ => None,
        };
        folder.status = offered(Some("V3"), Relationship::Newer(RelationBasis::ReleaseHistory));
        assert_eq!(get(&folder), Some(("Get V3".into(), "Get V3".into())));
        folder.status = offered(Some("The long winter update"), Relationship::Unknown);
        assert_eq!(get(&folder), Some(("Get it".into(), "Get The long winter update".into())));
        folder.status = offered(Some("V1"), Relationship::Older(RelationBasis::Person));
        assert_eq!(get(&folder), None);
    }
}
