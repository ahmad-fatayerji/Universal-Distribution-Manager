//! Order and wording of the version history, apart from drawing.

use std::ops::Range;

use udm_api::{
    Availability, BuildId, Confidence, DateKind, Presence, Relationship, UnixTime, VersionInfo, format, peer_names,
};
use udm_core::version::Field;

use crate::ui::{date_words, local_day, local_offset_seconds, time_at};

/// One line of the page below its top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    /// Loading, or why it failed.
    Waiting,
    Empty,
    /// The details of a version that stands in the folder.
    Piece {
        build: BuildId,
        /// Its position in the item's versions.
        at: usize,
    },
    /// The words above the rows.
    Other,
    Version {
        build: BuildId,
        at: usize,
    },
}

impl Line {
    /// Whether it is about the same thing, wherever that is in the data now.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Version { build: a, .. }, Self::Version { build: b, .. })
            | (Self::Piece { build: a, .. }, Self::Piece { build: b, .. }) => a == b,
            _ => self == other,
        }
    }
}

/// What stands below the folder: the details of a version in it that are open,
/// then every version that is not in it.
pub fn lines(versions: &[VersionInfo], in_folder: &[BuildId], open: Option<BuildId>) -> Vec<Line> {
    if versions.is_empty() {
        return vec![Line::Empty];
    }
    let piece = open.filter(|open| in_folder.contains(open));
    let piece = piece.and_then(|build| {
        let at = versions.iter().position(|version| version.build == build)?;
        Some(Line::Piece { build, at })
    });
    let others: Vec<Line> = order(versions)
        .into_iter()
        .filter(|&at| !in_folder.contains(&versions[at].build))
        .map(|at| Line::Version { build: versions[at].build, at })
        .collect();
    let label = (!others.is_empty()).then_some(Line::Other);
    piece.into_iter().chain(label).chain(others).collect()
}

/// The lines of `old` that have to be replaced, and by how many of `new`.
pub fn changed_range(old: &[Line], new: &[Line]) -> (Range<usize>, usize) {
    let start = old.iter().zip(new).take_while(|(a, b)| a.same(b)).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a.same(b)).count();
    (start..old.len() - end, new.len() - end - start)
}

/// Positions in `versions`, latest release first and unknown dates last. Those on
/// a separate line of development come after all others: among them a date would
/// look like a place in the same history.
fn order(versions: &[VersionInfo]) -> Vec<usize> {
    let mut all: Vec<usize> = (0..versions.len()).collect();
    // `None` sorts last because `false < true`.
    all.sort_by_key(|&at| {
        let released = versions[at].dates.released.as_ref().map(|r| r.value.to_unix());
        (versions[at].relationship == Relationship::Divergent, released.is_none(), std::cmp::Reverse(released))
    });
    all
}

/// What the action of a row says. `None` for the installed one. *Go back* only
/// for what is known to be older.
pub fn action_label(version: &VersionInfo) -> Option<&'static str> {
    if version.is_current {
        return None;
    }
    let here = matches!(version.availability, Availability::Offline | Availability::Installed);
    Some(match version.relationship {
        Relationship::Older(_) => "Go back",
        _ if !here => "Get it",
        Relationship::Newer(_) => "Update",
        _ => "Switch",
    })
}

/// The one value at the right of a row: where the version is, or what it costs.
pub fn value_words(version: &VersionInfo) -> String {
    if version.is_current {
        return "Installed".into();
    }
    match (version.availability, version.download_bytes) {
        (Availability::Installed | Availability::Offline, _) => "On this PC".into(),
        (Availability::NeedsDownload, Some(0)) => "Nothing to download".into(),
        (Availability::NeedsDownload, bytes) => {
            let size = bytes.map_or_else(|| "Size not known yet".into(), format::bytes);
            match version.peers.as_slice() {
                [] => size,
                peers => format!("{size} from {}", peer_names(peers)),
            }
        }
        (Availability::Unavailable, _) => "Not available".into(),
    }
}

/// What people disagree about, which waits for the user to settle it.
pub fn dispute(version: &VersionInfo) -> Option<&'static str> {
    Some(match version.conflicts.first()?.field {
        Field::ReleaseDate => "Release date disputed",
        Field::Number => "Number disputed",
        Field::Name => "Name disputed",
        Field::Notes => "Notes disputed",
    })
}

/// The moment behind the date of a version. Somebody saw it happen, while a
/// release has only the day that people state.
fn moment(version: &VersionInfo) -> Option<UnixTime> {
    match version.dates.headline().kind {
        DateKind::Shared => version.dates.shared,
        DateKind::FirstSeen => Some(version.dates.first_seen),
        _ => None,
    }
}

/// The date of a version and what it is, or that people disagree about it: a date
/// that is disputed is not shown as if it were one. Where another one of `all` has
/// the same name and the same day, as when a folder without version numbers is
/// kept twice in an afternoon, the time tells them apart.
pub fn date_line(version: &VersionInfo, all: &[VersionInfo]) -> String {
    if let Some(dispute) = dispute(version) {
        return dispute.into();
    }
    let date = version.dates.headline();
    let Some(at) = moment(version) else { return date_words(&date) };
    let day = local_day(at);
    let is_twin = |other: &VersionInfo| {
        other.build != version.build
            && other.title() == version.title()
            && moment(other).is_some_and(|other| at.abs_diff(other) < 86_400 && local_day(other) == day)
    };
    let time = all.iter().any(is_twin).then(|| format!(", {}", time_at(at, local_offset_seconds)));
    format!("{} {day}{}", date.kind.label(), time.unwrap_or_default())
}

/// Whether a patch can be made from or to it: its files are on this PC.
pub fn files_here(version: &VersionInfo) -> bool {
    version.is_current || matches!(version.availability, Availability::Installed | Availability::Offline)
}

/// When a version was released, where that is more than a guess and nobody
/// disagrees.
fn released(version: &VersionInfo) -> Option<i64> {
    let date = version.dates.released.as_ref().filter(|date| date.confidence > Confidence::Estimate)?;
    dispute(version).is_none().then(|| date.value.to_unix())
}

/// The version before the installed one that is still on this PC: the only older
/// one, or the last one released of those whose release date is certain.
pub fn version_before(versions: &[VersionInfo]) -> Option<&VersionInfo> {
    let older = |v: &&VersionInfo| matches!(v.relationship, Relationship::Older(_)) && !v.is_current && files_here(v);
    let mut all = versions.iter().filter(older);
    match (all.next(), all.next()) {
        (only, None) => only,
        _ => versions.iter().filter(older).filter(|v| released(v).is_some()).max_by_key(|v| released(v)),
    }
}

/// What has to be known before the kept files of a version are removed.
pub fn removal_words(version: &VersionInfo) -> String {
    let mut text = format!(
        "{}, {}. Removing it frees {}.",
        version.title(),
        date_words(&version.dates.headline()),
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

    use super::{Line, action_label, changed_range, date_line, lines, order, value_words, version_before};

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
    fn versions_that_would_read_the_same_are_told_apart_by_the_time() {
        /// Noon in London, and the same day from Honolulu to Sydney.
        const NOON: i64 = 1_798_459_200;
        let kept = |build: u8, title: Option<&str>, first_seen| {
            let mut version = version(title, None, Relationship::Unknown);
            (version.build, version.dates.first_seen) = (BuildId([build; 32]), first_seen);
            version
        };
        let mut all = vec![kept(1, None, NOON), kept(2, None, NOON + 600), kept(3, Some("V2"), NOON)];
        all.push(kept(4, None, NOON - 5 * 86_400));
        let lines: Vec<String> = all.iter().map(|version| date_line(version, &all)).collect();
        assert!(lines[0].starts_with("First seen December 28, 2026, "), "{lines:?}");
        assert_ne!(lines[0], lines[1]);
        assert_eq!(lines[2], "First seen December 28, 2026", "its name says which one it is");
        assert_eq!(lines[3], "First seen December 23, 2026");
        // A release has no time of day.
        let released = [1, 2].map(|build| VersionInfo {
            build: BuildId([build; 32]),
            ..version(Some("V1"), Some(3), Relationship::Unknown)
        });
        assert_eq!(date_line(&released[0], &released), "Released December 3, 2026");
    }

    #[test]
    fn unknown_dates_come_last_and_other_lines_of_development_after_them() {
        let versions = [
            version(None, None, Relationship::Unknown),
            version(Some("b"), Some(2), Relationship::Unknown),
            version(Some("a"), Some(9), Relationship::Unknown),
            version(Some("c"), Some(20), Relationship::Divergent),
        ];
        assert_eq!(order(&versions), [2, 1, 0, 3]);
    }

    #[test]
    fn a_new_version_replaces_no_other_line() {
        let named = |build: u8, day| VersionInfo {
            build: BuildId([build; 32]),
            ..version(None, Some(day), Relationship::Unknown)
        };
        let rows = |versions: &[VersionInfo]| lines(versions, &[], None);
        let before = rows(&[named(1, 3), named(2, 1)]);
        let after = rows(&[named(3, 2), named(1, 3), named(2, 1)]);
        assert_eq!(before.len(), 3, "the words above and two rows");
        assert!(matches!(after[2], Line::Version { at: 0, .. }));
        // One line comes in between the two; those keep their place.
        assert_eq!(changed_range(&before, &after), (2..2, 1));
        assert_eq!(changed_range(&after, &before), (2..3, 0));
        assert_eq!(changed_range(&[], &after), (0..0, 4));
        assert_eq!(changed_range(&after, &after), (4..4, 0));
    }

    #[test]
    fn what_stands_in_the_folder_is_not_listed_again() {
        let named = |build: u8, day| VersionInfo {
            build: BuildId([build; 32]),
            ..version(None, Some(day), Relationship::Unknown)
        };
        let versions = [named(1, 3), named(2, 1)];
        let one = BuildId([1; 32]);
        assert_eq!(lines(&versions, &[one], None).len(), 2);
        assert!(matches!(lines(&versions, &[one], Some(one))[0], Line::Piece { at: 0, .. }), "its details first");
        assert_eq!(lines(&versions, &[one, BuildId([2; 32])], None), []);
    }

    #[test]
    fn a_row_says_where_the_version_is_or_what_it_costs() {
        let words = |availability, download_bytes| {
            value_words(&VersionInfo { availability, download_bytes, ..version(None, None, Relationship::Unknown) })
        };
        assert_eq!(words(Availability::NeedsDownload, Some(2048)), "2.0 KB");
        assert_eq!(words(Availability::NeedsDownload, Some(0)), "Nothing to download");
        assert_eq!(words(Availability::Offline, Some(0)), "On this PC");
        assert_eq!(words(Availability::Unavailable, None), "Not available");
        let installed = VersionInfo { is_current: true, ..version(None, None, Relationship::Same) };
        assert_eq!(value_words(&installed), "Installed");
        assert_eq!(action_label(&installed), None);
    }

    #[test]
    fn going_back_is_called_going_back() {
        let older = version(None, None, Relationship::Older(RelationBasis::Person));
        assert_eq!(action_label(&older), Some("Go back"));
        assert_eq!(action_label(&version(None, None, Relationship::Unknown)), Some("Get it"));
        let newer = VersionInfo {
            availability: Availability::Offline,
            ..version(None, None, Relationship::Newer(RelationBasis::Person))
        };
        assert_eq!(action_label(&newer), Some("Update"));
        let beside = VersionInfo { availability: Availability::Offline, ..version(None, None, Relationship::Unknown) };
        assert_eq!(action_label(&beside), Some("Switch"));
    }

    #[test]
    fn the_version_before_is_never_guessed() {
        let older = |build: u8, released, availability| VersionInfo {
            build: BuildId([build; 32]),
            availability,
            ..version(None, released, Relationship::Older(RelationBasis::Person))
        };
        let before = |versions: &[VersionInfo]| version_before(versions).map(|version| version.build.0[0]);
        let here = Availability::Offline;
        assert_eq!(before(&[older(1, None, here)]), Some(1), "there is only one");
        assert_eq!(before(&[older(1, None, Availability::NeedsDownload)]), None, "its files are not here");
        assert_eq!(before(&[older(1, Some(3), here), older(2, Some(9), here), older(3, None, here)]), Some(2));
        assert_eq!(before(&[older(1, None, here), older(2, None, here)]), None, "nothing says which");
    }
}
