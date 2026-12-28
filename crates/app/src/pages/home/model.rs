//! What Home lists and says about each folder, decided apart from how it is
//! drawn.

use udm_api::{CollectionId, ItemStatus, LibraryItem, Relationship, UNKNOWN_VERSION};

use crate::ui::Tone;

/// Indices of the folders that match the search: most recently opened first,
/// then those never opened, the latest change first.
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
        let place = opened.get(&item.id).copied().unwrap_or(usize::MAX);
        (place, std::cmp::Reverse(item.last_changed), item.name.to_lowercase())
    });
    shown
}

/// The one word in front of the installed version, when something is not normal,
/// and the dot for what waits for a decision. `percent` is that of its running work.
fn state(status: &ItemStatus, percent: Option<u8>) -> Option<(String, Option<Tone>)> {
    let waits = |word: &str, tone| Some((word.to_string(), Some(tone)));
    let working = |word: &str| Some((percent.map_or_else(|| word.to_string(), |p| format!("{p}%")), None));
    match status {
        ItemStatus::Ready | ItemStatus::OtherVersionAvailable { .. } => None,
        ItemStatus::Busy => working("Working"),
        ItemStatus::Preparing => working("Reading files"),
        // True, but nothing that has to be decided.
        ItemStatus::ChangedLocally => Some(("Changed".to_string(), None)),
        ItemStatus::NeedsRecovery => waits("Interrupted", Tone::Warning),
        ItemStatus::Missing => waits("Not found", Tone::Warning),
    }
}

/// The muted value at the right of a folder's row, and its dot.
pub fn value(item: &LibraryItem, percent: Option<u8>) -> (String, Option<Tone>) {
    // Named, and without the installed one beside it, which would be taken for the
    // one on offer. Going back is always possible and needs no word.
    if let ItemStatus::OtherVersionAvailable { version, relationship, .. } = &item.status
        && !matches!(relationship, Relationship::Older(_))
    {
        let title = version.title.as_deref().unwrap_or("Another version");
        return (format!("{title} available"), Some(Tone::Info));
    }
    let name = item.version.as_ref().map(|version| version.title.as_deref().unwrap_or(UNKNOWN_VERSION));
    match (state(&item.status, percent), name) {
        (Some((word, dot)), Some(name)) => (format!("{word} · {name}"), dot),
        (Some((word, dot)), None) => (word, dot),
        (None, Some(name)) => (name.to_string(), None),
        (None, None) => (String::new(), None),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use udm_api::{BuildId, CalendarDate, CollectionId, DateKind, DateLabel, ItemStatus, LibraryItem, VersionLabel};
    use udm_core::version::RelationBasis;

    use super::{Relationship, Tone, order, value};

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
    fn opened_folders_come_first_then_the_latest_changes() {
        let items = [item("old", 1), item("new", 9), item("seen", 2), item("just", 0)];
        let recent = [items[3].id, items[2].id];
        assert_eq!(order(&items, &recent, ""), [3, 2, 1, 0]);
        assert_eq!(order(&items, &recent, "stuff/ne"), [1]);
    }

    #[test]
    fn only_what_is_not_normal_is_said() {
        let mut folder = item("x", 0);
        assert_eq!(value(&folder, None), (String::new(), None));
        folder.version = Some(label(None));
        assert_eq!(value(&folder, None).0, "Unknown version");
        folder.version = Some(label(Some("V2")));
        assert_eq!(value(&folder, None), ("V2".into(), None));
        folder.status = ItemStatus::Busy;
        assert_eq!(value(&folder, Some(38)), ("38% · V2".into(), None));
        // Only what waits for a decision has a dot.
        folder.status = ItemStatus::ChangedLocally;
        assert_eq!(value(&folder, None), ("Changed · V2".into(), None));
        folder.status = ItemStatus::NeedsRecovery;
        assert_eq!(value(&folder, None), ("Interrupted · V2".into(), Some(Tone::Warning)));
        let offered = |title, relationship| ItemStatus::OtherVersionAvailable {
            version: label(title),
            relationship,
            download_bytes: None,
        };
        folder.status = offered(Some("V3"), Relationship::Newer(RelationBasis::ReleaseHistory));
        assert_eq!(value(&folder, None), ("V3 available".into(), Some(Tone::Info)));
        folder.status = offered(None, Relationship::Unknown);
        assert_eq!(value(&folder, None).0, "Another version available");
        folder.status = offered(Some("V1"), Relationship::Older(RelationBasis::Person));
        assert_eq!(value(&folder, None), ("V2".into(), None));
    }
}
