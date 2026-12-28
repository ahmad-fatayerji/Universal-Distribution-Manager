//! The order of the folders and where patches were last saved, kept in a small file in the app's data
//! folder. The file is read as anything from outside is: at most so much of it,
//! and what is not understood is left out.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use udm_api::CollectionId;

use crate::store::RECENT_LIMIT;

pub const FILE_NAME: &str = "window.txt";
const HEADER: &str = "udm-window 1";
const MAX_BYTES: u64 = 64 * 1024;
const MAX_PATH: usize = 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    pub recent: Vec<CollectionId>,
    /// Where the last patch was saved.
    pub patch_folder: Option<PathBuf>,
}

impl Session {
    pub fn write(recent: &[CollectionId], patch_folder: Option<&Path>) -> String {
        let mut text = format!("{HEADER}\n");
        for id in recent.iter().take(RECENT_LIMIT) {
            text.push_str(&format!("recent {id}\n"));
        }
        if let Some(folder) = patch_folder.and_then(Path::to_str) {
            text.push_str(&format!("patches {folder}\n"));
        }
        text
    }

    /// What is not understood, such as the tabs that older versions kept, is
    /// left out.
    pub fn parse(text: &str) -> Self {
        let mut session = Self::default();
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return session;
        }
        for line in lines {
            if let Some(folder) = line.strip_prefix("patches ") {
                session.patch_folder =
                    (folder.len() <= MAX_PATH && Path::new(folder).is_absolute()).then(|| PathBuf::from(folder));
            } else if let Some(id) = line.strip_prefix("recent ")
                && let Ok(id) = id.parse()
                && session.recent.len() < RECENT_LIMIT
                && !session.recent.contains(&id)
            {
                session.recent.push(id);
            }
        }
        session
    }

    /// Call off the UI thread. A file that is not there or cannot be read is an
    /// empty session.
    pub fn load(path: &Path) -> Self {
        let mut bytes = Vec::new();
        let read = std::fs::File::open(path).and_then(|file| file.take(MAX_BYTES).read_to_end(&mut bytes));
        match read {
            Ok(_) => Self::parse(&String::from_utf8_lossy(&bytes)),
            Err(_) => Self::default(),
        }
    }

    /// Call off the UI thread. Replaces the file in one step.
    pub fn save(path: &Path, text: &str) -> std::io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let next = path.with_extension("new");
        std::fs::write(&next, text)?;
        std::fs::rename(&next, path)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use super::Session;
    use udm_api::CollectionId;

    fn id(n: u8) -> CollectionId {
        format!("{n:032x}").parse().expect("an id")
    }

    #[test]
    fn what_was_kept_comes_back() {
        let text = Session::write(&[id(2), id(1)], Some("D:/patches".as_ref()));
        let back = Session::parse(&text);
        assert_eq!(back.recent, [id(2), id(1)]);
        assert_eq!(back.patch_folder.as_deref(), Some("D:/patches".as_ref()));
    }

    #[test]
    fn the_file_is_not_trusted() {
        assert_eq!(Session::parse(""), Session::default());
        assert_eq!(Session::parse("something else\nrecent x"), Session::default());
        let text = format!("udm-window 1\ntab new-patch\nactive 9\nrecent x\npatches relative\n{}", "?".repeat(2000));
        assert_eq!(Session::parse(&text), Session::default());
    }

    #[test]
    fn saving_replaces_the_file() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("data").join("window.txt");
        assert_eq!(Session::load(&path), Session::default());
        Session::save(&path, "udm-window 1\n").expect("saved");
        Session::save(&path, &Session::write(&[id(1)], None)).expect("saved again");
        assert_eq!(Session::load(&path).recent, [id(1)]);
    }
}
