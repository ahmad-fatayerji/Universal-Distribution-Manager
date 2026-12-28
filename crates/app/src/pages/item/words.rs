//! The sentences and small decisions of the item page, apart from drawing.

use udm_api::{
    ItemDetail, ItemStatus, JobInfo, JobKind, JobOutcome, JobState, PeerRef, Presence, Relationship, UnixTime, format,
    peer_names,
};
use udm_core::version::MetadataSource;

/// What the badge next to it does not say yet about the folder's state.
pub fn status_sentence(status: &ItemStatus) -> String {
    match status {
        ItemStatus::Preparing => {
            "Its files are being read for the first time. Versions and sharing come afterwards.".into()
        }
        ItemStatus::Ready => "Nobody offers a different version.".into(),
        ItemStatus::OtherVersionAvailable { version, relationship, download_bytes } => {
            let name = version.title.as_deref().unwrap_or("A version without a name");
            let cost = match download_bytes {
                Some(0) => ", nothing to download".into(),
                Some(bytes) => format!(", {} to download", format::bytes(*bytes)),
                None => String::new(),
            };
            let order = match relationship {
                Relationship::Newer(_) | Relationship::Older(_) => "",
                Relationship::Divergent | Relationship::Alternative => ". Neither one is newer.",
                Relationship::Unknown | Relationship::Same => ". Which one is newer is not known.",
            };
            format!("{name}{cost}{order}")
        }
        ItemStatus::ChangedLocally => "Some files are not as they were recorded.".into(),
        ItemStatus::NeedsRecovery => "Nothing is lost. Finish the update, or put the previous files back.".into(),
        ItemStatus::Missing => {
            "It was moved or renamed, or its drive is not connected. Nothing was deleted by this app.".into()
        }
        ItemStatus::Busy => "Other tasks for this folder wait until this one is done.".into(),
    }
}

/// Whether the folder can take another task right now.
pub fn is_idle(status: &ItemStatus) -> bool {
    !matches!(status, ItemStatus::Busy | ItemStatus::Preparing | ItemStatus::Missing | ItemStatus::NeedsRecovery)
}

/// A folder that was linked to receive into, with nothing in it so far.
pub fn is_still_empty(data: &ItemDetail) -> bool {
    data.item.file_count == 0
        && data.item.status != ItemStatus::Preparing
        && !data.versions.iter().any(|version| version.is_current)
}

pub fn day(at: UnixTime) -> String {
    crate::ui::local_day(at).to_string()
}

/// The files that were last found to differ from the installed version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Damage {
    pub files: u64,
    /// The first few, for a sentence.
    examples: Vec<String>,
}

impl Damage {
    /// From the jobs of one item: what the latest check found, unless something
    /// wrote or recorded the files since.
    pub fn of<'a>(jobs: impl Iterator<Item = &'a JobInfo>) -> Option<Self> {
        let touches = |kind| {
            matches!(
                kind,
                JobKind::Check
                    | JobKind::Scan
                    | JobKind::Download
                    | JobKind::InstallPatch
                    | JobKind::SwitchVersion
                    | JobKind::SwitchProfile
                    | JobKind::Recovery
            )
        };
        let latest = jobs
            .filter(|job| touches(job.kind) && matches!(job.state, JobState::Completed(_)))
            .max_by_key(|job| job.finished)?;
        let JobState::Completed(JobOutcome::Checked(report)) = &latest.state else { return None };
        (!report.is_healthy()).then(|| Self {
            files: (report.modified.len() + report.missing.len()) as u64,
            examples: report.modified.iter().chain(&report.missing).take(2).map(ToString::to_string).collect(),
        })
    }

    /// "3 files are not as recorded, for example data/a.pak and config.ini."
    pub fn sentence(&self) -> String {
        let count = format::plural(self.files, "file is", "files are");
        if self.files as usize <= self.examples.len() {
            return format!("{count} not as recorded: {}.", self.examples.join(" and "));
        }
        format!("{count} not as recorded, for example {}.", self.examples.join(" and "))
    }
}

/// "Ahmad and Alex also have this version."
pub fn who_else_has_it(peers: &[PeerRef]) -> String {
    match peers.len() {
        0 => "Nobody else is known to have this version.".into(),
        1 => format!("{} also has this version.", peer_names(peers)),
        _ => format!("{} also have this version.", peer_names(peers)),
    }
}

/// "Ahmad (online), Alex (offline)"
pub fn peers_with_presence(peers: &[PeerRef]) -> String {
    if peers.is_empty() {
        return "Only this PC".into();
    }
    let one = |peer: &PeerRef| {
        let how = match peer.presence {
            Presence::Direct => "online",
            Presence::Relayed => "online, connection may be slower",
            Presence::Offline => "offline",
        };
        format!("{} ({how})", peer.name)
    };
    peers.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// Where a piece of information comes from, in words.
pub fn source_words(source: &MetadataSource) -> String {
    match source {
        MetadataSource::Release => "from a release record".into(),
        MetadataSource::Launcher(launcher) => format!("read from {launcher}"),
        MetadataSource::Executable(path) => format!("read from the program file {}", path.as_str()),
        MetadataSource::VersionFile(path) => format!("read from {}", path.as_str()),
        MetadataSource::FileTimes => "guessed from file dates".into(),
        MetadataSource::Person => "entered by a person".into(),
    }
}

/// What the user typed into the exclusion field, made ready, or why it cannot be
/// used.
pub fn check_pattern(text: &str, patterns: &[String]) -> Result<String, &'static str> {
    let pattern = text.trim().replace('\\', "/");
    if pattern.is_empty() {
        return Err("Type a file name or pattern first.");
    }
    if pattern.chars().count() > 200 || pattern.chars().any(char::is_control) {
        return Err("This pattern is too long or contains unprintable characters.");
    }
    if pattern.starts_with('/') || pattern.contains(':') || pattern.split('/').any(|part| part == "..") {
        return Err("Use a path inside the folder, for example saves/** or *.log.");
    }
    if patterns.contains(&pattern) {
        return Err("This pattern is already in the list.");
    }
    Ok(pattern)
}

#[cfg(test)]
mod tests {
    use udm_api::{
        BuildId, CalendarDate, CheckReport, DateKind, DateLabel, ItemStatus, JobId, JobInfo, JobKind, JobOutcome,
        JobState, PeerRef, Presence, RelPath, Relationship, VersionLabel,
    };
    use udm_core::DeviceId;
    use udm_core::version::RelationBasis;

    use super::{Damage, check_pattern, status_sentence, who_else_has_it};

    fn job(kind: JobKind, finished: i64, outcome: JobOutcome) -> JobInfo {
        JobInfo {
            id: JobId::new(),
            kind,
            subject: "Tidewave".into(),
            collection: None,
            state: JobState::Completed(outcome),
            started: 0,
            finished: Some(finished),
            can_pause: false,
            can_cancel: false,
            can_retry: false,
            update: None,
        }
    }

    fn checked(modified: &[&str]) -> JobOutcome {
        JobOutcome::Checked(CheckReport {
            checked_files: 9,
            checked_bytes: 9,
            modified: modified.iter().map(|path| RelPath::parse(path).expect("valid")).collect(),
            missing: Vec::new(),
            extra: Vec::new(),
        })
    }

    #[test]
    fn damage_is_what_the_latest_check_found() {
        let found = job(JobKind::Check, 1, checked(&["a.pak", "b.pak", "c.pak"]));
        let damage = Damage::of([&found].into_iter()).expect("damaged");
        assert_eq!(damage.sentence(), "3 files are not as recorded, for example a.pak and b.pak.");
        let one = job(JobKind::Check, 2, checked(&["a.pak"]));
        let sentence = Damage::of([&one, &found].into_iter()).map(|damage| damage.sentence());
        assert_eq!(sentence.as_deref(), Some("1 file is not as recorded: a.pak."));
        // Repaired, found healthy, or replaced by another version since.
        for later in [
            job(JobKind::Check, 3, checked(&[])),
            job(JobKind::SwitchVersion, 3, JobOutcome::Done),
            job(JobKind::Scan, 3, JobOutcome::Done),
        ] {
            assert_eq!(Damage::of([&found, &later].into_iter()), None);
        }
        // Sending it to somebody changes nothing here.
        let sent = job(JobKind::Upload, 3, JobOutcome::Done);
        assert!(Damage::of([&found, &sent].into_iter()).is_some());
    }

    #[test]
    fn an_order_that_is_not_known_is_never_implied() {
        let date = CalendarDate::new(2026, 12, 28).expect("valid");
        let offered = |relationship| ItemStatus::OtherVersionAvailable {
            version: VersionLabel {
                build: BuildId([1; 32]),
                title: Some("V2".into()),
                date: DateLabel { kind: DateKind::Shared, date, confidence: None },
            },
            relationship,
            download_bytes: Some(0),
        };
        let unknown = status_sentence(&offered(Relationship::Unknown));
        assert_eq!(unknown, "V2, nothing to download. Which one is newer is not known.");
        for neither in [Relationship::Divergent, Relationship::Alternative] {
            assert_eq!(status_sentence(&offered(neither)), "V2, nothing to download. Neither one is newer.");
        }
        let newer = status_sentence(&offered(Relationship::Newer(RelationBasis::Person)));
        assert_eq!(newer, "V2, nothing to download");
    }

    #[test]
    fn people_are_named_with_the_right_verb() {
        let peer = |name: &str| PeerRef { id: DeviceId([1; 32]), name: name.into(), presence: Presence::Direct };
        assert_eq!(who_else_has_it(&[peer("Ahmad")]), "Ahmad also has this version.");
        assert_eq!(who_else_has_it(&[peer("Ahmad"), peer("Alex")]), "Ahmad and Alex also have this version.");
        assert!(who_else_has_it(&[]).starts_with("Nobody"));
    }

    #[test]
    fn exclusion_patterns_stay_inside_the_folder() {
        let have = vec!["*.log".to_string()];
        assert_eq!(check_pattern(" saves\\** ", &have), Ok("saves/**".into()));
        for bad in ["", "  ", "*.log", "../secret", "C:/x", "/etc"] {
            assert!(check_pattern(bad, &have).is_err(), "{bad}");
        }
    }
}
