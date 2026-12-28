//! What an add-on would consist of, as the review shows it: the groups, what is
//! ticked, and what that comes to. Nothing here draws.

use udm_api::{ImportChange, ImportFile, format};

/// The groups of the list. Files that look private come first, so that they are
/// seen before anything is added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Private,
    Added,
    Replaced,
    Removed,
}

impl Group {
    pub const ALL: [Self; 4] = [Self::Private, Self::Added, Self::Replaced, Self::Removed];

    pub fn label(self) -> &'static str {
        match self {
            Self::Private => "Possibly private",
            Self::Added => "Added",
            Self::Replaced => "Replaced",
            Self::Removed => "Removed",
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

pub struct File {
    pub name: String,
    /// For the search, made once.
    lower: String,
    pub change: ImportChange,
    pub bytes: u64,
    /// Why it looks private, if it does.
    pub private: Option<&'static str>,
}

impl File {
    pub fn group(&self) -> Group {
        match (self.private, self.change) {
            (Some(_), _) => Group::Private,
            (None, ImportChange::Added) => Group::Added,
            (None, ImportChange::Replaced) => Group::Replaced,
            (None, ImportChange::Removed) => Group::Removed,
        }
    }
}

/// The engine only says that a file looks private; the name says which kind it
/// seems to be.
fn why_private(path: &str) -> &'static str {
    let ends = |endings: &[&str]| endings.iter().any(|ending| path.ends_with(ending));
    let inside = |folders: &[&str]| path.split('/').rev().skip(1).any(|part| folders.contains(&part));
    if inside(&["saves", "savegames"]) || ends(&[".sav", ".save"]) {
        "Looks like a saved game"
    } else if inside(&["logs"]) || ends(&[".log", ".dmp"]) {
        "Looks like a log of what happened on this PC"
    } else if inside(&["config", "settings"]) || ends(&[".ini", ".cfg"]) {
        "Looks like your own settings"
    } else {
        "Looks like it could be private"
    }
}

pub fn files(found: Vec<ImportFile>) -> Vec<File> {
    found
        .into_iter()
        .map(|file| {
            let name = file.path.as_str().to_string();
            let lower = name.to_lowercase();
            let private = file.looks_private.then(|| why_private(&lower));
            File { name, lower, change: file.change, bytes: file.bytes, private }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    Heading(Group),
    File(usize),
}

/// The lines that a search leaves, and which files are in which group of them.
#[derive(Default)]
pub struct Shown {
    pub lines: Vec<Line>,
    pub groups: [Vec<usize>; 4],
}

pub fn shown(files: &[File], search: &str) -> Shown {
    let search = search.trim().to_lowercase().replace('\\', "/");
    let mut shown = Shown::default();
    for (at, file) in files.iter().enumerate() {
        if search.is_empty() || file.lower.contains(&search) {
            shown.groups[file.group().index()].push(at);
        }
    }
    for group in Group::ALL {
        let members = &shown.groups[group.index()];
        if !members.is_empty() {
            shown.lines.push(Line::Heading(group));
            shown.lines.extend(members.iter().map(|&at| Line::File(at)));
        }
    }
    shown
}

/// What the ticked files come to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Total {
    pub files: u64,
    /// What has to be stored: a removed file takes no room.
    pub bytes: u64,
}

impl Total {
    pub fn of(files: &[File], ticked: &[bool]) -> Self {
        let mut total = Self::default();
        for (file, _) in files.iter().zip(ticked).filter(|(_, ticked)| **ticked) {
            total.files += 1;
            if file.change != ImportChange::Removed {
                total.bytes = total.bytes.saturating_add(file.bytes);
            }
        }
        total
    }

    /// How many of `of` files, as long as that is not all of them.
    pub fn words(self, of: usize) -> String {
        let all = format::plural(of as u64, "file", "files");
        let size = format::bytes(self.bytes);
        match self.files == of as u64 {
            true => format!("{all} · {size}"),
            false => format!("{} of {all} · {size}", format::count(self.files)),
        }
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{ImportChange, ImportFile, RelPath};

    use super::{Group, Line, Total, files, shown, why_private};

    fn file(path: &str, change: ImportChange, bytes: u64, looks_private: bool) -> ImportFile {
        ImportFile { path: RelPath::parse(path).expect("valid"), change, bytes, looks_private }
    }

    #[test]
    fn private_files_come_first_and_the_search_keeps_the_groups() {
        let found = files(vec![
            file("data/Harbour.map", ImportChange::Replaced, 5, false),
            file("maps/old.map", ImportChange::Removed, 7, false),
            file("saves/slot1.sav", ImportChange::Added, 3, true),
        ]);
        let all = shown(&found, "");
        assert_eq!(all.lines[..2], [Line::Heading(Group::Private), Line::File(2)]);
        assert_eq!(
            all.lines[2..],
            [Line::Heading(Group::Replaced), Line::File(0), Line::Heading(Group::Removed), Line::File(1)]
        );
        assert_eq!(shown(&found, "DATA\\harb").lines, [Line::Heading(Group::Replaced), Line::File(0)]);
        assert!(shown(&found, "nothing").lines.is_empty());

        assert_eq!(found[2].private, Some("Looks like a saved game"));
        let total = Total::of(&found, &[true, true, false]);
        assert_eq!(total, Total { files: 2, bytes: 5 }, "a removal stores nothing");
        assert_eq!(total.words(3), "2 of 3 files · 5 B");
        assert_eq!(total.words(2), "2 files · 5 B");
    }

    #[test]
    fn the_reason_follows_the_name() {
        assert_eq!(why_private("config/video.ini"), "Looks like your own settings");
        assert_eq!(why_private("logs/a.txt"), "Looks like a log of what happened on this PC");
        assert_eq!(why_private("token.bin"), "Looks like it could be private");
    }
}
