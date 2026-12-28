//! What the library shows, decided apart from how it is drawn.

use udm_api::LibraryItem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Name,
    LastChanged,
    Size,
}

impl Sort {
    pub const ALL: [Self; 3] = [Self::Name, Self::LastChanged, Self::Size];

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::LastChanged => "Last changed",
            Self::Size => "Size",
        }
    }
}

/// Indices of the items that match the search, in the chosen order.
pub fn visible_items(items: &[LibraryItem], query: &str, sort: Sort) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let mut shown: Vec<usize> = (0..items.len())
        .filter(|&at| {
            let item = &items[at];
            query.is_empty()
                || item.name.to_lowercase().contains(&query)
                || item.path.to_string_lossy().to_lowercase().contains(&query)
        })
        .collect();
    match sort {
        Sort::Name => shown.sort_by_cached_key(|&at| items[at].name.to_lowercase()),
        Sort::LastChanged => shown.sort_by_key(|&at| std::cmp::Reverse(items[at].last_changed)),
        Sort::Size => shown.sort_by_key(|&at| std::cmp::Reverse(items[at].size)),
    }
    shown
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use udm_api::{CollectionId, ItemStatus};

    use super::*;

    fn item(name: &str, size: u64, changed: i64) -> LibraryItem {
        LibraryItem {
            id: CollectionId::new(),
            name: name.into(),
            path: PathBuf::from(format!("D:/Stuff/{name}")),
            status: ItemStatus::Ready,
            version: None,
            size,
            file_count: 1,
            history_bytes: 0,
            active_profile: None,
            shared_with: 0,
            origin: None,
            active_job: None,
            last_changed: changed,
        }
    }

    #[test]
    fn search_matches_name_or_path_and_sorting_is_by_the_named_criterion() {
        let items = [item("beta", 3, 1), item("Alpha", 1, 2)];
        assert_eq!(visible_items(&items, "", Sort::Name), [1, 0]);
        assert_eq!(visible_items(&items, "", Sort::Size), [0, 1]);
        assert_eq!(visible_items(&items, "", Sort::LastChanged), [1, 0]);
        assert_eq!(visible_items(&items, "  ALP ", Sort::Name), [1]);
        assert_eq!(visible_items(&items, "stuff", Sort::Name).len(), 2);
        assert!(visible_items(&items, "zzz", Sort::Name).is_empty());
    }
}
