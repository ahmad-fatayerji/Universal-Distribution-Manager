//! Order and wording of the version history, apart from drawing.

use std::ops::Range;

use udm_api::{Availability, BuildId, Presence, Relationship, VersionInfo, format, peer_names};

/// One line of the page below its header and tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    /// Loading, or why it failed.
    Waiting,
    Empty,
    Heading,
    ApartHeading,
    Version {
        build: BuildId,
        /// Its position in the item's versions.
        at: usize,
        /// On a separate line of development.
        apart: bool,
    },
    Settings,
}

impl Line {
    /// Whether it is about the same thing, wherever that is in the data now.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Version { build: a, apart: x, .. }, Self::Version { build: b, apart: y, .. }) => a == b && x == y,
            _ => self == other,
        }
    }
}

pub fn lines(versions: &[VersionInfo], sort: VersionSort) -> Vec<Line> {
    if versions.is_empty() {
        return vec![Line::Empty];
    }
    let (main, apart) = order(versions, sort);
    let row = |apart| move |at: usize| Line::Version { build: versions[at].build, at, apart };
    let mut lines = vec![Line::Heading];
    lines.extend(main.into_iter().map(row(false)));
    if !apart.is_empty() {
        lines.push(Line::ApartHeading);
        lines.extend(apart.into_iter().map(row(true)));
    }
    lines.push(Line::Settings);
    lines
}

/// The lines of `old` that have to be replaced, and by how many of `new`.
pub fn changed_range(old: &[Line], new: &[Line]) -> (Range<usize>, usize) {
    let start = old.iter().zip(new).take_while(|(a, b)| a.same(b)).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a.same(b)).count();
    (start..old.len() - end, new.len() - end - start)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VersionSort {
    #[default]
    Released,
    Shared,
    Installed,
    Name,
}

impl VersionSort {
    pub const ALL: [Self; 4] = [Self::Released, Self::Shared, Self::Installed, Self::Name];

    pub fn label(self) -> &'static str {
        match self {
            Self::Released => "Release date",
            Self::Shared => "Sharing date",
            Self::Installed => "Installed",
            Self::Name => "Name",
        }
    }

    /// What the order means, so that nobody reads "top" as "newest" by mistake.
    pub fn explanation(self) -> &'static str {
        match self {
            Self::Released => "Latest release date first. Versions without a release date are at the end.",
            Self::Shared => "Most recently shared first. Versions that were never shared are at the end.",
            Self::Installed => "Most recently installed first. Versions that were never installed are at the end.",
            Self::Name => "By name, A to Z. Versions without a name are at the end.",
        }
    }
}

/// Positions in `versions` in the chosen order: the main line, and apart from it
/// those that are on a separate line of development.
fn order(versions: &[VersionInfo], sort: VersionSort) -> (Vec<usize>, Vec<usize>) {
    let mut all: Vec<usize> = (0..versions.len()).collect();
    // `None` sorts last because `false < true`.
    let latest = |date: Option<i64>| (date.is_none(), std::cmp::Reverse(date));
    match sort {
        VersionSort::Released => {
            all.sort_by_key(|&at| latest(versions[at].dates.released.as_ref().map(|r| r.value.to_unix())))
        }
        VersionSort::Shared => all.sort_by_key(|&at| latest(versions[at].dates.shared)),
        VersionSort::Installed => all.sort_by_key(|&at| latest(versions[at].dates.installed)),
        VersionSort::Name => all.sort_by_cached_key(|&at| {
            let title = &versions[at].title;
            (title.is_none(), title.as_ref().map(|t| t.to_lowercase()))
        }),
    }
    all.into_iter().partition(|&at| versions[at].relationship != Relationship::Divergent)
}

/// What the button that installs a version says. `None` for the installed one.
pub fn switch_label(version: &VersionInfo) -> Option<&'static str> {
    if version.is_current {
        return None;
    }
    Some(match (version.relationship, version.availability) {
        (Relationship::Older(_), _) => "Go back to this version",
        (_, Availability::Offline | Availability::Installed) => "Switch to this version",
        _ => "Receive this version",
    })
}

/// Whether it can be had, and what that takes. `None` for the installed one.
pub fn availability_words(version: &VersionInfo) -> Option<String> {
    if version.is_current {
        return None;
    }
    let label = version.availability.label();
    Some(match (version.availability, version.download_bytes) {
        (Availability::NeedsDownload, Some(bytes)) if bytes > 0 => format!("{label}: {}", format::bytes(bytes)),
        (Availability::NeedsDownload, None) => format!("{label}, size not known yet"),
        (Availability::NeedsDownload, _) => "Nothing to download".into(),
        _ => label.into(),
    })
}

/// What has to be known before the kept files of a version are removed.
pub fn removal_words(version: &VersionInfo) -> String {
    let mut text = format!(
        "{}, {}. Removing it frees {}.",
        version.title(),
        version.dates.headline(),
        format::bytes(version.kept_bytes)
    );
    let online: Vec<_> = version.peers.iter().filter(|peer| peer.presence != Presence::Offline).cloned().collect();
    text.push_str("\n\n");
    text.push_str(&match (online.as_slice(), version.peers.as_slice()) {
        ([], []) => "Nobody else offers it, so you may not be able to get it back.".to_string(),
        ([], away) => {
            format!("{} had it but cannot be reached now, so you may not be able to get it back.", peer_names(away))
        }
        (here, _) => format!(
            "{} still {} it, so you could download it again. That is no guarantee: it may be gone when you want it.",
            peer_names(here),
            if here.len() == 1 { "offers" } else { "offer" }
        ),
    });
    if version.pinned {
        text.push_str("\n\nYou marked it \u{201c}Always keep on this PC\u{201d}, so it is never removed by itself.");
    }
    text.push_str("\n\nYour folder does not change, and the version stays listed in the history.");
    text
}

#[cfg(test)]
mod tests {
    use udm_api::{Availability, BuildId, CalendarDate, Confidence, Relationship, VersionDates, VersionInfo};
    use udm_core::version::{MetadataSource, RelationBasis, Resolved};

    use super::{Line, VersionSort, availability_words, changed_range, lines, order, switch_label};

    fn version(title: Option<&str>, released: Option<u8>, relationship: Relationship) -> VersionInfo {
        VersionInfo {
            build: BuildId([0; 32]),
            title: title.map(Into::into),
            number: None,
            custom_name: None,
            notes: None,
            dates: VersionDates {
                released: released.map(|day| Resolved {
                    value: CalendarDate::new(2026, 12, day).expect("valid"),
                    confidence: Confidence::Official,
                    source: MetadataSource::Release,
                    contributor: None,
                }),
                shared: None,
                first_seen: 0,
                installed: None,
                scanned: None,
            },
            conflicts: Vec::new(),
            is_current: false,
            relationship,
            channel: None,
            peers: Vec::new(),
            availability: Availability::NeedsDownload,
            pinned: false,
            full_size: 0,
            file_count: 0,
            kept_bytes: 0,
            download_bytes: None,
        }
    }

    #[test]
    fn unknown_dates_and_names_come_last_and_other_lines_stand_apart() {
        let versions = [
            version(None, None, Relationship::Unknown),
            version(Some("b"), Some(2), Relationship::Unknown),
            version(Some("a"), Some(9), Relationship::Unknown),
            version(Some("c"), Some(20), Relationship::Divergent),
        ];
        assert_eq!(order(&versions, VersionSort::Released), (vec![2, 1, 0], vec![3]));
        assert_eq!(order(&versions, VersionSort::Name), (vec![2, 1, 0], vec![3]));
    }

    #[test]
    fn a_new_version_replaces_no_other_line() {
        let named = |build: u8, day| VersionInfo {
            build: BuildId([build; 32]),
            ..version(None, Some(day), Relationship::Unknown)
        };
        let before = lines(&[named(1, 3), named(2, 1)], VersionSort::Released);
        let after = lines(&[named(3, 2), named(1, 3), named(2, 1)], VersionSort::Released);
        assert_eq!(before.len(), 4);
        assert!(matches!(after[2], Line::Version { at: 0, .. }));
        // One line comes in between the two; those keep their place.
        assert_eq!(changed_range(&before, &after), (2..2, 1));
        assert_eq!(changed_range(&after, &before), (2..3, 0));
        assert_eq!(changed_range(&[], &after), (0..0, 5));
        assert_eq!(changed_range(&after, &after), (5..5, 0));
    }

    #[test]
    fn the_price_of_a_version_is_said_once() {
        let words = |availability, download_bytes| {
            availability_words(&VersionInfo {
                availability,
                download_bytes,
                ..version(None, None, Relationship::Unknown)
            })
        };
        assert_eq!(words(Availability::NeedsDownload, Some(2048)).as_deref(), Some("Requires download: 2.0 KB"));
        assert_eq!(words(Availability::NeedsDownload, Some(0)).as_deref(), Some("Nothing to download"));
        assert_eq!(words(Availability::Offline, Some(0)).as_deref(), Some("Available offline"));
        let installed = VersionInfo { is_current: true, ..version(None, None, Relationship::Same) };
        assert_eq!(availability_words(&installed), None);
    }

    #[test]
    fn going_back_is_called_going_back() {
        let older = version(None, None, Relationship::Older(RelationBasis::Person));
        assert_eq!(switch_label(&older), Some("Go back to this version"));
        let other = version(None, None, Relationship::Unknown);
        assert_eq!(switch_label(&other), Some("Receive this version"));
    }
}
