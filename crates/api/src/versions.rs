use udm_core::version::{Field, MetadataSource, RelationBasis, Resolved, VersionFact};

use crate::*;

/// Shown wherever a build has no reliable name.
pub const UNKNOWN_VERSION: &str = "Unknown version";

/// A build as people see it, short enough for a list row or a button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionLabel {
    pub build: BuildId,
    /// `None` is shown as [`UNKNOWN_VERSION`].
    pub title: Option<String>,
    pub date: DateLabel,
}

impl VersionLabel {
    pub fn title(&self) -> &str {
        self.title.as_deref().unwrap_or(UNKNOWN_VERSION)
    }
}

/// A date never appears without saying which date it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateLabel {
    pub kind: DateKind,
    pub date: CalendarDate,
    /// Only a release date can be uncertain; the others are recorded facts.
    pub confidence: Option<Confidence>,
}

impl std::fmt::Display for DateLabel {
    /// `Released: December 28, 2026`, or `Released: December 28, 2026 (estimate)`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.kind.label(), self.date)?;
        if self.confidence == Some(Confidence::Estimate) { f.write_str(" (estimate)") } else { Ok(()) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DateKind {
    Released,
    Shared,
    FirstSeen,
    Installed,
    Scanned,
}

impl DateKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Released => "Released",
            Self::Shared => "Shared",
            Self::FirstSeen => "First seen",
            Self::Installed => "Installed",
            Self::Scanned => "Last scanned",
        }
    }
}

/// Five different dates. None ever stands in for another without its own label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionDates {
    pub released: Option<Resolved<CalendarDate>>,
    pub shared: Option<UnixTime>,
    pub first_seen: UnixTime,
    pub installed: Option<UnixTime>,
    pub scanned: Option<UnixTime>,
}

impl VersionDates {
    /// The date to show next to the name: the release date when it is more than
    /// a guess, otherwise the sharing date, otherwise when it was first seen.
    pub fn headline(&self) -> DateLabel {
        if let Some(released) = self.released.as_ref().filter(|r| r.confidence >= Confidence::Detected) {
            return DateLabel { kind: DateKind::Released, date: released.value, confidence: Some(released.confidence) };
        }
        let (kind, at) = match self.shared {
            Some(at) => (DateKind::Shared, at),
            None => (DateKind::FirstSeen, self.first_seen),
        };
        let epoch = CalendarDate::new(1970, 1, 1).expect("valid date");
        DateLabel { kind, date: CalendarDate::from_unix(at).unwrap_or(epoch), confidence: None }
    }
}

/// Everything known about one build of an item. Identical content held by
/// several people is one entry with several `peers`.
#[derive(Debug, Clone)]
pub struct VersionInfo {
    pub build: BuildId,
    /// `None` is shown as [`UNKNOWN_VERSION`].
    pub title: Option<String>,
    pub number: Option<Resolved<String>>,
    pub custom_name: Option<Resolved<String>>,
    pub notes: Option<Resolved<String>>,
    pub dates: VersionDates,
    /// Disagreements about the number or date, for the user to settle.
    pub conflicts: Vec<VersionConflict>,

    pub is_current: bool,
    /// This version compared with the installed one: `Newer` means this one is
    /// newer. `Unknown` when there is no reliable evidence.
    pub relationship: Relationship,
    /// Who says that it is newer or older: "You" or the name of a friend. `None`
    /// where the order is not known or takes the word of several people.
    pub order_from: Option<String>,
    pub channel: Option<Channel>,

    /// Authorised devices that offer this exact build.
    pub peers: Vec<PeerRef>,
    pub availability: Availability,
    pub pinned: bool,
    pub full_size: u64,
    pub file_count: u64,
    /// Space used on this device by keeping it; removing it frees this much.
    pub kept_bytes: u64,
    /// To switch to it from the installed version. `None` until compared.
    pub download_bytes: Option<u64>,
}

impl VersionInfo {
    pub fn title(&self) -> &str {
        self.title.as_deref().unwrap_or(UNKNOWN_VERSION)
    }

    pub fn label(&self) -> VersionLabel {
        VersionLabel { build: self.build, title: self.title.clone(), date: self.dates.headline() }
    }

    pub fn status(&self) -> VersionStatus {
        if self.is_current {
            return VersionStatus::Current;
        }
        match self.relationship {
            Relationship::Same => VersionStatus::Same,
            Relationship::Newer(_) => VersionStatus::Newer,
            Relationship::Older(_) => VersionStatus::Previous,
            Relationship::Alternative => VersionStatus::Alternative,
            Relationship::Divergent => VersionStatus::Different,
            Relationship::Unknown if self.title.is_none() => VersionStatus::Unknown,
            Relationship::Unknown => VersionStatus::Different,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VersionStatus {
    Current,
    Same,
    Newer,
    Previous,
    Different,
    Unknown,
    Alternative,
}

impl VersionStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Current => "Current version",
            Self::Same => "Same version",
            Self::Newer => "Newer version available",
            Self::Previous => "Previous version",
            Self::Different => "Different version available",
            Self::Unknown => "Unknown version",
            Self::Alternative => "Alternative build",
        }
    }
}

/// Whether a version can be installed right now. A stored file list is not a
/// promise: every block has to be accounted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Installed,
    Offline,
    NeedsDownload,
    /// Known, but no reachable device has all of the missing data.
    Unavailable,
}

impl Availability {
    pub fn label(self) -> &'static str {
        match self {
            Self::Installed => "Installed",
            Self::Offline => "Available offline",
            Self::NeedsDownload => "Requires download",
            Self::Unavailable => "Not available right now",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PeerRef {
    pub id: DeviceId,
    pub name: String,
    pub presence: Presence,
}

/// `Ahmad`, `Ahmad and Alex`, `Ahmad, Alex and 3 others`.
pub fn peer_names(peers: &[PeerRef]) -> String {
    match peers {
        [] => String::new(),
        [a] => a.name.clone(),
        [a, b] => format!("{} and {}", a.name, b.name),
        [a, b, c] => format!("{}, {} and {}", a.name, b.name, c.name),
        [a, b, rest @ ..] => format!("{}, {} and {} others", a.name, b.name, rest.len()),
    }
}

/// Why the app believes that one version is newer than another.
pub fn basis_label(basis: RelationBasis) -> &'static str {
    match basis {
        RelationBasis::ReleaseHistory => "From the release history",
        RelationBasis::Person => "Marked by a person",
    }
}

pub fn confidence_label(confidence: Option<Confidence>) -> &'static str {
    match confidence {
        Some(Confidence::Official) => "Officially verified",
        Some(Confidence::Detected) => "Automatically detected",
        Some(Confidence::UserConfirmed) => "Confirmed by a person",
        Some(Confidence::Estimate) => "Unverified estimate",
        None => "Unknown",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionConflict {
    pub field: Field,
    /// The value in use first. Settle it with [`Backend::edit_version`].
    pub options: Vec<ClaimOption>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimOption {
    pub value: VersionFact,
    /// "You" or a friend's name.
    pub contributor: String,
    pub source: MetadataSource,
    pub confidence: Confidence,
}

/// Values entered or confirmed by the user. `None` leaves a field as it is; an
/// empty text removes this device's own value for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionEdit {
    pub number: Option<String>,
    pub name: Option<String>,
    pub release_date: Option<CalendarDate>,
    pub notes: Option<String>,
}

/// "This version is … than that one."
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RelationChoice {
    Newer,
    Older,
    Alternative,
    Divergent,
    /// Withdraws this device's own statement.
    Clear,
}

/// Which future versions to follow. Off unless the user opts in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
pub enum FollowMode {
    #[default]
    Off,
    Notify,
    /// Install without asking. Requires a named, trusted publisher.
    Install,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Following {
    pub publisher: DeviceId,
    pub mode: FollowMode,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dates(released: Option<Confidence>, shared: Option<UnixTime>) -> VersionDates {
        VersionDates {
            released: released.map(|confidence| Resolved {
                value: CalendarDate::new(2026, 12, 28).unwrap(),
                confidence,
                source: MetadataSource::Person,
                contributor: None,
            }),
            shared,
            first_seen: 0,
            installed: None,
            scanned: None,
        }
    }

    #[test]
    fn a_date_is_always_labelled_as_what_it_is() {
        let day = 1_798_416_000;
        assert_eq!(dates(Some(Confidence::Official), Some(0)).headline().to_string(), "Released: December 28, 2026");
        assert_eq!(dates(Some(Confidence::Estimate), Some(day)).headline().to_string(), "Shared: December 28, 2026");
        assert_eq!(dates(None, None).headline().to_string(), "First seen: January 1, 1970");
    }

    #[test]
    fn names_are_joined_naturally() {
        let peer = |name: &str| PeerRef { id: DeviceId([0; 32]), name: name.into(), presence: Presence::Direct };
        let all: Vec<_> = ["Ahmad", "Alex", "Sam", "Kim", "Lee"].map(peer).into();
        assert_eq!(peer_names(&all[..1]), "Ahmad");
        assert_eq!(peer_names(&all[..2]), "Ahmad and Alex");
        assert_eq!(peer_names(&all[..3]), "Ahmad, Alex and Sam");
        assert_eq!(peer_names(&all), "Ahmad, Alex and 3 others");
    }
}
