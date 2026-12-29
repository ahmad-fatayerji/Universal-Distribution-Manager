//! The sentences and small decisions of the item page, apart from drawing.

use udm_api::{
    ItemDetail, ItemStatus, JobInfo, JobKind, JobOutcome, JobState, PeerRef, Presence, Relationship, UnixTime,
    VersionInfo, format,
};
use udm_core::version::MetadataSource;

/// What [`VersionInfo::order_from`] says if it was the user.
pub const ME: &str = "You";

/// What the button of another version does not say about its order: that it is not
/// known, or who else says it.
pub fn order_words(version: &VersionInfo) -> Option<String> {
    let known = match version.relationship {
        Relationship::Divergent | Relationship::Alternative => return Some("Neither one is newer".into()),
        Relationship::Unknown | Relationship::Same => return Some("Which one is newer is not known".into()),
        Relationship::Newer(_) => "Newer",
        Relationship::Older(_) => "Older",
    };
    let said_by = version.order_from.as_ref().filter(|who| *who != ME)?;
    Some(format!("{known} than the installed one, according to {said_by}"))
}

/// Whether the folder can take another task right now.
pub fn is_idle(status: &ItemStatus) -> bool {
    !matches!(status, ItemStatus::Busy | ItemStatus::Preparing | ItemStatus::Missing | ItemStatus::NeedsRecovery)
}

/// A folder that was linked to receive into, with nothing in it so far. While
/// something is on its way there it is being prepared as one that is read for the
/// first time is; but of that one no version is known.
pub fn is_still_empty(data: &ItemDetail) -> bool {
    data.item.file_count == 0
        && (data.item.status != ItemStatus::Preparing || !data.versions.is_empty())
        && !data.versions.iter().any(|version| version.is_current)
}

pub fn day(at: UnixTime) -> String {
    crate::ui::local_day(at).to_string()
}

/// The files that were last found to differ from the installed version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Damage {
    different: u64,
    missing: u64,
}

impl Damage {
    /// From the jobs of one item, the newest first: what the latest check found,
    /// unless something wrote or recorded the files since.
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
        // Of two that ended in the same second the first is the later one.
        let latest = jobs
            .filter(|job| touches(job.kind) && matches!(job.state, JobState::Completed(_)))
            .min_by_key(|job| std::cmp::Reverse(job.finished))?;
        let JobState::Completed(JobOutcome::Checked(report)) = &latest.state else { return None };
        let damage = Self { different: report.modified.len() as u64, missing: report.missing.len() as u64 };
        (!report.is_healthy()).then_some(damage)
    }

    /// "2 files are different and 1 file is missing"
    pub fn sentence(&self) -> String {
        let count = |count| format::plural(count, "file is", "files are");
        match (self.different, self.missing) {
            (0, missing) => format!("{} missing", count(missing)),
            (different, 0) => format!("{} different", count(different)),
            (different, missing) => format!("{} different and {} missing", count(different), count(missing)),
        }
    }
}

/// "Robin (online), Alex (offline)"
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
    use udm_api::{CheckReport, JobId, JobInfo, JobKind, JobOutcome, JobState, RelPath};

    use super::{Damage, check_pattern};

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
            person: None,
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
        assert_eq!(damage.sentence(), "3 files are different");
        let one = job(JobKind::Check, 2, checked(&["a.pak"]));
        let sentence = Damage::of([&one, &found].into_iter()).map(|damage| damage.sentence());
        assert_eq!(sentence.as_deref(), Some("1 file is different"));
        let gone = |modified: &[&str]| match checked(modified) {
            JobOutcome::Checked(report) => {
                JobOutcome::Checked(CheckReport { missing: report.modified.clone(), ..report })
            }
            other => other,
        };
        let both = Damage::of([&job(JobKind::Check, 2, gone(&["a.pak"]))].into_iter()).expect("damaged");
        assert_eq!(both.sentence(), "1 file is different and 1 file is missing");
        // Repaired, found healthy, or replaced by another version since.
        for later in [
            job(JobKind::Check, 3, checked(&[])),
            job(JobKind::SwitchVersion, 3, JobOutcome::Done),
            job(JobKind::Scan, 3, JobOutcome::Done),
        ] {
            assert_eq!(Damage::of([&found, &later].into_iter()), None);
        }
        let same_second = job(JobKind::Scan, 1, JobOutcome::Done);
        assert_eq!(Damage::of([&same_second, &found].into_iter()), None);
        // Sending it to somebody changes nothing here.
        let sent = job(JobKind::Upload, 3, JobOutcome::Done);
        assert!(Damage::of([&found, &sent].into_iter()).is_some());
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
