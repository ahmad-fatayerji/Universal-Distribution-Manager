//! What the settings sections decide, apart from how they look: reading what
//! was typed, and adding up the storage numbers.

use std::cmp::Reverse;
use std::path::Path;

use udm_api::{CollectionId, ItemStorage, RetentionPolicy, StorageOverview, format};

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;
const GB: u64 = 1024 * MB;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Kilobytes,
    Megabytes,
}

impl Unit {
    pub const ALL: [(Self, &'static str); 2] = [(Self::Kilobytes, "KB/s"), (Self::Megabytes, "MB/s")];

    fn bytes(self) -> u64 {
        match self {
            Self::Kilobytes => KB,
            Self::Megabytes => MB,
        }
    }
}

/// A limit in bytes per second as the number and unit to show.
pub fn limit_text(limit: Option<u64>) -> (String, Unit) {
    let Some(limit) = limit else { return (String::new(), Unit::Megabytes) };
    let unit = if limit >= MB { Unit::Megabytes } else { Unit::Kilobytes };
    let value = limit as f64 / unit.bytes() as f64;
    let text = format!("{value:.2}");
    (text.trim_end_matches('0').trim_end_matches('.').to_string(), unit)
}

/// What was typed as a limit. Empty means no limit.
pub fn parse_limit(text: &str, unit: Unit) -> Result<Option<u64>, &'static str> {
    let text = text.trim().replace(',', ".");
    if text.is_empty() {
        return Ok(None);
    }
    let Ok(value) = text.parse::<f64>() else {
        return Err("Enter a number, or leave it empty for no limit.");
    };
    let bytes = value * unit.bytes() as f64;
    if !bytes.is_finite() || bytes < (10 * KB) as f64 {
        return Err("Use at least 10 KB/s, or leave it empty for no limit.");
    }
    if bytes > (100_000 * MB) as f64 {
        return Err("That is more than any connection. Leave it empty for no limit.");
    }
    Ok(Some(bytes.round() as u64))
}

/// A custom relay address. Empty means the built-in ones.
pub fn parse_relay(text: &str) -> Result<Option<String>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let host = text.strip_prefix("https://").map(|rest| rest.split('/').next().unwrap_or_default());
    match host {
        Some(host) if !host.is_empty() && !text.contains(char::is_whitespace) && text.len() <= 200 => {
            Ok(Some(text.to_string()))
        }
        _ => Err("Enter an address that starts with https://, or leave it empty."),
    }
}

/// What a space limit shows in its field, in gigabytes.
pub fn budget_text(max_bytes: u64) -> String {
    (max_bytes / GB).to_string()
}

/// What was typed as a space limit in gigabytes.
pub fn parse_budget(text: &str) -> Result<RetentionPolicy, &'static str> {
    match text.trim().parse::<u64>() {
        Ok(gigabytes) if (1..=1_000_000).contains(&gigabytes) => {
            Ok(RetentionPolicy::Budget { max_bytes: gigabytes * GB })
        }
        _ => Err("Enter a whole number of GB, at least 1."),
    }
}

/// Whether kept versions may be stored in `folder`; `items` are the library's
/// folders, which must not contain their own history.
pub fn check_history_folder<'a>(folder: &Path, items: impl IntoIterator<Item = &'a Path>) -> Result<(), &'static str> {
    if !folder.is_absolute() {
        return Err("Choose a folder on this PC.");
    }
    let lower = |path: &Path| Path::new(&path.to_string_lossy().to_lowercase().replace('\\', "/")).to_path_buf();
    let folder = lower(folder);
    if items.into_iter().any(|item| folder.starts_with(lower(item))) {
        return Err("Choose a folder outside your library folders.");
    }
    Ok(())
}

/// One folder on the storage page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderSpace {
    pub id: CollectionId,
    pub name: String,
    pub installed: u64,
    pub kept_versions: u32,
    /// What the kept versions take, and what they would take as full copies.
    pub kept: u64,
    pub full_copies: u64,
    pub addons: u64,
    /// What the safety copy takes. The kept versions share most of that, and once
    /// it is finished `kept` has it too.
    pub copy: u64,
}

impl FolderSpace {
    fn versions(&self) -> Option<String> {
        (self.kept_versions > 0).then(|| format::plural(self.kept_versions.into(), "kept version", "kept versions"))
    }

    /// "3 kept versions use 6.0 GB instead of 93 GB", "64 GB copy"
    pub fn kept_words(&self) -> Option<String> {
        let all = format::bytes(self.kept.max(self.copy));
        let verb = if self.kept_versions == 1 { "uses" } else { "use" };
        match (self.versions(), self.copy) {
            (None, 0) => None,
            (None, _) => Some(format!("{all} copy")),
            (Some(versions), 0) => {
                Some(format!("{versions} {verb} {all} instead of {}", format::bytes(self.full_copies)))
            }
            // As one number: nobody could take apart what they share.
            (Some(versions), _) => Some(format!("{versions} and a copy use {all}")),
        }
    }
}

/// The numbers of the storage page, added up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Space {
    /// The user's folders, what is kept beyond them, everything else, and free room.
    pub installed: u64,
    pub extra: u64,
    pub other: u64,
    pub free: u64,
    pub temporary: u64,
    pub reclaimable: u64,
    pub kept: u64,
    pub full_copies: u64,
    /// Those that take the most beyond their own files first.
    pub folders: Vec<FolderSpace>,
}

pub fn space(overview: &StorageOverview) -> Space {
    let sum = |field: fn(&ItemStorage) -> u64| overview.items.iter().map(field).fold(0, u64::saturating_add);
    let installed = sum(|item| item.installed_bytes);
    let kept = sum(|item| item.history_bytes);
    // A copy shares what it can with the kept versions: what it takes beyond them
    // is the app's as well.
    let copies = sum(|item| item.copy_bytes.saturating_sub(item.history_bytes));
    // Version information and leftovers are the app's as well.
    let extra = [sum(|item| item.profile_bytes), overview.database_bytes, overview.temporary_bytes]
        .into_iter()
        .fold(kept.saturating_add(copies), u64::saturating_add);
    let mut folders: Vec<_> = overview
        .items
        .iter()
        .map(|item| FolderSpace {
            id: item.id,
            name: item.name.clone(),
            installed: item.installed_bytes,
            kept_versions: item.kept_versions,
            kept: item.history_bytes,
            full_copies: item.logical_history_bytes,
            addons: item.profile_bytes,
            copy: item.copy_bytes,
        })
        .collect();
    folders.sort_by_cached_key(|folder| {
        let extra = folder.kept.max(folder.copy).saturating_add(folder.addons);
        (Reverse(extra), Reverse(folder.installed), folder.name.to_lowercase())
    });
    let used = overview.disk_total.saturating_sub(overview.disk_free);
    Space {
        installed,
        extra,
        other: used.saturating_sub(installed).saturating_sub(extra),
        free: overview.disk_free,
        temporary: overview.temporary_bytes,
        reclaimable: overview.reclaimable_bytes,
        kept,
        full_copies: sum(|item| item.logical_history_bytes),
        folders,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use udm_api::{CollectionId, ItemStorage, RetentionPolicy, StorageOverview};

    use super::{Unit, budget_text, check_history_folder, limit_text, parse_budget, parse_limit, parse_relay, space};

    #[test]
    fn limits_read_back_what_they_show() {
        for limit in [None, Some(10 * 1024), Some(500 * 1024), Some(1024 * 1024), Some(2_621_440)] {
            let (text, unit) = limit_text(limit);
            assert_eq!(parse_limit(&text, unit), Ok(limit), "{limit:?}");
        }
        assert_eq!(parse_limit(" 1,5 ", Unit::Megabytes), Ok(Some(1_572_864)));
        for bad in ["fast", "0", "-3", "1", "nan", "inf"] {
            assert!(parse_limit(bad, Unit::Kilobytes).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_relay_is_an_https_address() {
        assert_eq!(parse_relay("  "), Ok(None));
        assert!(parse_relay("https://relay.example.com").is_ok());
        for bad in ["relay.example.com", "https://", "https://a b", "http://x"] {
            assert!(parse_relay(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_space_limit_is_a_whole_number_of_gigabytes() {
        let limit = parse_budget(" 50 ").expect("a limit");
        assert_eq!(limit, RetentionPolicy::Budget { max_bytes: 50 << 30 });
        assert_eq!(budget_text(50 << 30), "50");
        for bad in ["", "0", "-1", "2.5", "lots", "99999999999999999999"] {
            assert!(parse_budget(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn history_stays_outside_the_folders_it_keeps() {
        let games = [Path::new("D:\\Games\\Meridian")];
        assert!(check_history_folder(Path::new("history"), games).is_err());
        assert!(check_history_folder(Path::new("d:/games/meridian/old"), games).is_err());
        assert!(check_history_folder(Path::new("D:\\Games\\History"), games).is_ok());
    }

    #[test]
    fn a_copy_counts_once_with_what_it_shares() {
        let item = |history_bytes, copy_bytes, kept_versions| ItemStorage {
            id: CollectionId::new(),
            name: "a".into(),
            installed_bytes: 100,
            history_bytes,
            profile_bytes: 0,
            copy_bytes,
            logical_history_bytes: 0,
            kept_versions,
        };
        // The first is not finished, the last one is.
        let items = vec![item(30, 100, 1), item(0, 7, 0), item(50, 40, 2)];
        let space = space(&StorageOverview { items, ..StorageOverview::default() });
        assert_eq!(space.extra, 30 + 70 + 7 + 50);
        let words = space.folders.iter().map(|folder| folder.kept_words().unwrap_or_default()).collect::<Vec<_>>();
        assert_eq!(words, ["1 kept version and a copy use 100 B", "2 kept versions and a copy use 50 B", "7 B copy"]);
    }

    #[test]
    fn space_adds_up_and_lists_the_biggest_first() {
        let item = |name: &str, history, kept_versions| ItemStorage {
            id: CollectionId::new(),
            name: name.into(),
            installed_bytes: 100,
            history_bytes: history,
            profile_bytes: 0,
            copy_bytes: 0,
            logical_history_bytes: history * 10,
            kept_versions,
        };
        let overview = StorageOverview {
            items: vec![item("a", 5, 1), item("b", 0, 0), item("c", 9, 2)],
            database_bytes: 1,
            temporary_bytes: 2,
            reclaimable_bytes: 3,
            disk_free: 500,
            disk_total: 1_000,
        };
        let space = space(&overview);
        assert_eq!((space.installed, space.extra, space.full_copies), (300, 17, 140));
        assert_eq!(space.other, 500 - 317);
        assert_eq!(space.folders.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["c", "a", "b"]);
        assert_eq!(space.folders[1].kept_words().as_deref(), Some("1 kept version uses 5 B instead of 50 B"));
    }
}
