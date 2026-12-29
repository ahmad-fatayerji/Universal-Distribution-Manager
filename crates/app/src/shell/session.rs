//! The order of the folders, which offers were seen to end and which quiet lines were closed,
//! kept in a small file in the app's data folder. The file is read as anything from outside is: at most so much of it,
//! and what is not understood is left out.

use std::io::Read as _;
use std::path::Path;

use udm_api::{CollectionId, OfferId};

use crate::store::{RECENT_LIMIT, SEEN_LIMIT};

pub const FILE_NAME: &str = "window.txt";
const HEADER: &str = "udm-window 1";
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    pub recent: Vec<CollectionId>,
    pub seen: Vec<OfferId>,
    /// For each folder, what differed when its line about it was closed.
    pub dismissed: Vec<(CollectionId, u64)>,
}

impl Session {
    pub fn write(recent: &[CollectionId], seen: &[OfferId], dismissed: &[(CollectionId, u64)]) -> String {
        let mut text = format!("{HEADER}\n");
        for id in recent.iter().take(RECENT_LIMIT) {
            text.push_str(&format!("recent {id}\n"));
        }
        for id in seen.iter().rev().take(SEEN_LIMIT).rev() {
            text.push_str(&format!("seen {id}\n"));
        }
        for (id, what) in dismissed.iter().rev().take(RECENT_LIMIT).rev() {
            text.push_str(&format!("dismissed {id} {what:016x}\n"));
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
            if let Some(id) = line.strip_prefix("recent ")
                && let Ok(id) = id.parse()
                && session.recent.len() < RECENT_LIMIT
                && !session.recent.contains(&id)
            {
                session.recent.push(id);
            }
            if let Some(id) = line.strip_prefix("seen ")
                && let Ok(id) = id.parse()
                && session.seen.len() < SEEN_LIMIT
                && !session.seen.contains(&id)
            {
                session.seen.push(id);
            }
            if let Some((id, what)) = line.strip_prefix("dismissed ").and_then(|rest| rest.split_once(' '))
                && let (Ok(id), Ok(what)) = (id.parse(), u64::from_str_radix(what, 16))
                && session.dismissed.len() < RECENT_LIMIT
                && !session.dismissed.iter().any(|(known, _)| *known == id)
            {
                session.dismissed.push((id, what));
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
    use udm_api::{CollectionId, OfferId};

    fn id(n: u8) -> CollectionId {
        format!("{n:032x}").parse().expect("an id")
    }

    #[test]
    fn what_was_kept_comes_back() {
        let offer: OfferId = format!("{:032x}", 7).parse().expect("an id");
        let text = Session::write(&[id(2), id(1)], &[offer], &[(id(1), u64::MAX)]);
        let back = Session::parse(&text);
        assert_eq!((back.recent, back.seen), (vec![id(2), id(1)], vec![offer]));
        assert_eq!(back.dismissed, [(id(1), u64::MAX)]);
    }

    #[test]
    fn the_file_is_not_trusted() {
        assert_eq!(Session::parse(""), Session::default());
        assert_eq!(Session::parse("something else\nrecent x"), Session::default());
        let text = format!(
            "udm-window 1\ntab new-patch\nactive 9\nrecent x\nseen 9\npatches relative\ndismissed 9 x\n{}",
            "?".repeat(2000)
        );
        assert_eq!(Session::parse(&text), Session::default());
    }

    #[test]
    fn saving_replaces_the_file() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("data").join("window.txt");
        assert_eq!(Session::load(&path), Session::default());
        Session::save(&path, "udm-window 1\n").expect("saved");
        Session::save(&path, &Session::write(&[id(1)], &[], &[])).expect("saved again");
        assert_eq!(Session::load(&path).recent, [id(1)]);
    }
}
