//! Comparing folder locations and refusing places that must not be registered.

use std::path::{Component, Path, PathBuf};

use udm_core::{Error, ErrorKind, Result};

/// A location in a form in which every spelling of it compares equal: links
/// resolved where the path exists, case ignored, one kind of separator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PathKey(Vec<String>);

impl PathKey {
    pub(crate) fn contains(&self, other: &PathKey) -> bool {
        other.0.starts_with(&self.0)
    }

    /// One is the other or lies inside it.
    pub(crate) fn overlaps(&self, other: &PathKey) -> bool {
        self.contains(other) || other.contains(self)
    }
}

pub(crate) fn key(path: &Path) -> PathKey {
    // A missing folder cannot be resolved; its spelling has to do.
    let resolved = std::fs::canonicalize(path).or_else(|_| std::path::absolute(path));
    let resolved = resolved.unwrap_or_else(|_| path.to_owned());
    let mut parts = Vec::new();
    for component in resolved.components() {
        match component {
            Component::Prefix(prefix) => {
                let text = prefix.as_os_str().to_string_lossy().to_lowercase();
                // `\\?\C:` and `C:` are the same place.
                let plain = text.strip_prefix(r"\\?\unc\").map(|share| format!(r"\\{share}"));
                parts.push(plain.unwrap_or_else(|| text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()));
            }
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(name) => parts.push(name.to_string_lossy().to_lowercase()),
        }
    }
    PathKey(parts)
}

/// The path as it is stored and shown: absolute, without a trailing separator.
pub(crate) fn absolute(path: &Path) -> Result<PathBuf> {
    let full = std::path::absolute(path).map_err(Error::io("could not resolve", path))?;
    Ok(full.components().collect())
}

/// Refuses drive roots, Windows itself, folders that hold other people's or all
/// programs' data, and the app's own folders.
pub(crate) fn check_allowed(path: &Path, is_file: bool, own: &[PathBuf]) -> Result<()> {
    let refuse = |why: &str| Err(Error::new(ErrorKind::NotPossible, format!("{}: {why}", path.display())));
    let wanted = key(path);
    let variable = |name: &str| std::env::var_os(name).map(|value| key(Path::new(&value)));
    if variable("SystemRoot").is_some_and(|windows| windows.contains(&wanted)) {
        return refuse("this belongs to Windows");
    }
    if !is_file {
        if path.parent().is_none() {
            return refuse("choose a folder, not a whole drive");
        }
        let shared =
            ["ProgramFiles", "ProgramFiles(x86)", "ProgramData", "USERPROFILE", "PUBLIC", "APPDATA", "LOCALAPPDATA"];
        if shared.iter().filter_map(|name| variable(name)).any(|folder| wanted.contains(&folder)) {
            return refuse("this is a system folder; choose the folder of one program or project inside it");
        }
    }
    if own.iter().any(|folder| key(folder).overlaps(&wanted)) {
        return refuse("this app keeps its own data here");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_of_one_place_are_equal() {
        let base = key(Path::new(r"C:\Data\Game"));
        for spelling in [r"c:\data\game", "C:/Data/Game/", r"\\?\C:\Data\Game", r"C:\Data\x\..\Game"] {
            assert_eq!(key(Path::new(spelling)), base, "{spelling}");
        }
        assert!(base.overlaps(&key(Path::new(r"C:\Data"))));
        assert!(!base.overlaps(&key(Path::new(r"C:\Data\Game2"))));
    }

    #[test]
    fn system_places_are_refused() {
        let windows = std::env::var("SystemRoot").unwrap();
        let profile = std::env::var("USERPROFILE").unwrap();
        let folder = |path: &str| check_allowed(Path::new(path), false, &[]);
        assert!(folder(r"C:\").is_err());
        assert!(folder(&windows).is_err());
        assert!(folder(&format!(r"{windows}\System32")).is_err());
        assert!(folder(&profile).is_err());
        assert!(folder(r"C:\Users").is_err());
        assert!(folder(&format!(r"{profile}\Projects\Thing")).is_ok());
        assert!(check_allowed(Path::new(r"D:\backup.bin"), true, &[]).is_ok(), "a file may lie on a drive root");
    }
}
