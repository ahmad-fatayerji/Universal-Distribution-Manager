//! Comparing folder locations and refusing places that must not be registered.

use std::path::{Component, Path, PathBuf};

use udm_core::{Error, ErrorKind, Result};

/// A location in a form in which every spelling of it compares equal: links
/// and short names resolved as far as the path exists, case ignored, one kind of
/// separator.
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
    let resolved = resolve(&std::path::absolute(path).unwrap_or_else(|_| path.to_owned()));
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

/// Follows links up to the first folder that is missing; from there on the
/// spelling has to do.
fn resolve(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|there| {
            let real = std::fs::canonicalize(there).ok()?;
            Some(real.join(path.strip_prefix(there).ok()?))
        })
        .unwrap_or_else(|| path.to_owned())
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

    /// Also covers short names such as `RUNNER~1`, which not every drive has.
    #[test]
    fn a_missing_folder_is_found_through_a_link_above_it() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real"), dir.path().join("link"));
        std::fs::create_dir(&real).unwrap();
        let made =
            std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&real).output().unwrap();
        assert!(made.status.success(), "{made:?}");
        assert_eq!(key(&link.join("not").join("there")), key(&real.join("Not").join("There")));
        assert!(key(&real).contains(&key(&link.join("missing"))));
        assert!(!key(&real).contains(&key(&dir.path().join("missing"))));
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
