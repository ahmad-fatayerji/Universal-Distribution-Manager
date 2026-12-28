//! The open tabs and the order of Home, kept in a small file in the app's data
//! folder. The file is read as anything from outside is: at most so much of it,
//! and what is not understood is left out.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use udm_api::CollectionId;

use crate::nav::Place;
use crate::store::RECENT_LIMIT;

pub const FILE_NAME: &str = "window.txt";
const HEADER: &str = "udm-window 1";
const MAX_BYTES: u64 = 64 * 1024;
const MAX_TABS: usize = 32;
const MAX_PATH: usize = 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    /// The tabs after Home.
    pub tabs: Vec<Place>,
    /// Which tab was in front; 0 is Home.
    pub active: usize,
    pub recent: Vec<CollectionId>,
    /// Where the last patch was saved.
    pub patch_folder: Option<PathBuf>,
}

fn saved_line(place: &Place) -> Option<String> {
    Some(match place {
        Place::Folder { id, .. } => format!("tab folder {id}"),
        Place::NewPatch(_) => "tab new-patch".into(),
        Place::ApplyPatch { file: None } => "tab apply".into(),
        Place::ApplyPatch { file: Some(file) } => format!("tab apply {}", file.to_str()?),
        Place::Home => return None,
    })
}

impl Session {
    pub fn write<'a>(
        places: impl IntoIterator<Item = &'a Place>,
        active: usize,
        recent: &[CollectionId],
        patch_folder: Option<&Path>,
    ) -> String {
        let mut text = format!("{HEADER}\n");
        // The position among the lines written, as some places are not kept.
        let (mut written, mut front) = (0, 0);
        for (at, place) in places.into_iter().enumerate() {
            let Some(line) = saved_line(place) else { continue };
            written += 1;
            if at == active {
                front = written;
            }
            text.push_str(&line);
            text.push('\n');
        }
        text.push_str(&format!("active {front}\n"));
        for id in recent.iter().take(RECENT_LIMIT) {
            text.push_str(&format!("recent {id}\n"));
        }
        if let Some(folder) = patch_folder.and_then(Path::to_str) {
            text.push_str(&format!("patches {folder}\n"));
        }
        text
    }

    pub fn parse(text: &str) -> Self {
        let mut session = Self::default();
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return session;
        }
        for line in lines {
            if let Some(rest) = line.strip_prefix("tab ") {
                let (kind, argument) = rest.split_once(' ').unwrap_or((rest, ""));
                let place = match kind {
                    "folder" => argument.parse().ok().map(|id| Place::Folder { id, tab: Default::default() }),
                    "new-patch" => Some(Place::NewPatch(Default::default())),
                    "apply" if argument.is_empty() => Some(Place::ApplyPatch { file: None }),
                    "apply" => (argument.len() <= MAX_PATH && Path::new(argument).is_absolute())
                        .then(|| Place::ApplyPatch { file: Some(PathBuf::from(argument)) }),
                    _ => None,
                };
                if let Some(place) = place
                    && session.tabs.len() < MAX_TABS
                    && (matches!(place, Place::NewPatch(_)) || !session.tabs.contains(&place))
                {
                    session.tabs.push(place);
                }
            } else if let Some(folder) = line.strip_prefix("patches ") {
                session.patch_folder =
                    (folder.len() <= MAX_PATH && Path::new(folder).is_absolute()).then(|| PathBuf::from(folder));
            } else if let Some(at) = line.strip_prefix("active ") {
                session.active = at.parse().unwrap_or(0);
            } else if let Some(id) = line.strip_prefix("recent ")
                && let Ok(id) = id.parse()
                && session.recent.len() < RECENT_LIMIT
                && !session.recent.contains(&id)
            {
                session.recent.push(id);
            }
        }
        session.active = session.active.min(session.tabs.len());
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
    use super::{MAX_TABS, Session};
    use crate::nav::{ItemTab, Place};

    fn folder(n: u8) -> Place {
        Place::Folder { id: format!("{n:032x}").parse().expect("an id"), tab: ItemTab::default() }
    }

    #[test]
    fn what_was_open_comes_back() {
        let places = [Place::Home, folder(1), Place::ApplyPatch { file: Some("D:/a.udmpatch".into()) }];
        let Place::Folder { id, .. } = folder(2) else { unreachable!("a folder") };
        let text = Session::write(&places, 2, &[id], Some("D:/patches".as_ref()));
        assert_eq!(Session::parse(&text).patch_folder.as_deref(), Some("D:/patches".as_ref()));
        let back = Session::parse(&text);
        assert_eq!(back.tabs, [folder(1), Place::ApplyPatch { file: Some("D:/a.udmpatch".into()) }]);
        assert_eq!((back.active, back.recent), (2, vec![id]));
    }

    #[test]
    fn the_file_is_not_trusted() {
        assert_eq!(Session::parse(""), Session::default());
        assert_eq!(Session::parse("something else\ntab new-patch"), Session::default());
        let text = format!(
            "udm-window 1\ntab folder nonsense\ntab apply relative\\path\ntab format C:\nactive 99\nrecent x\n{}",
            "tab new-patch\n".repeat(1000)
        );
        let session = Session::parse(&text);
        assert_eq!(session.tabs.len(), MAX_TABS);
        assert_eq!(session.active, MAX_TABS);
        assert!(session.recent.is_empty());
    }

    #[test]
    fn saving_replaces_the_file() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("data").join("window.txt");
        assert_eq!(Session::load(&path), Session::default());
        Session::save(&path, "udm-window 1\ntab new-patch\n").expect("saved");
        Session::save(&path, "udm-window 1\ntab apply\n").expect("saved again");
        assert_eq!(Session::load(&path).tabs, [Place::ApplyPatch { file: None }]);
    }
}
