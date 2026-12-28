//! Names and places of a new patch.

use std::path::{Path, PathBuf};

use udm_api::{VersionInfo, format};

/// A name for the patch file that every file system takes.
pub fn file_name(name: &str, version: Option<&str>) -> String {
    let text = format!("{name} {}", version.unwrap_or("update"));
    let clean: String =
        text.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c }).take(120).collect();
    format!("{}.udmpatch", clean.trim())
}

/// The system's dialog leaves the ending to whoever saves.
pub fn with_extension(path: &Path) -> PathBuf {
    match path.extension() {
        Some(extension) if extension.eq_ignore_ascii_case("udmpatch") => path.to_path_buf(),
        _ => {
            let mut name = path.as_os_str().to_owned();
            name.push(".udmpatch");
            name.into()
        }
    }
}

/// `name` in `folder`, numbered if something is there already, so that a name
/// nobody chose never replaces a file. Reads the disk: not on the UI thread.
pub fn free_path(folder: &Path, name: &str) -> PathBuf {
    let stem = name.strip_suffix(".udmpatch").unwrap_or(name);
    let mut path = folder.join(name);
    let mut number = 1u64;
    while path.try_exists().unwrap_or(false) {
        number += 1;
        path = folder.join(format!("{stem} {number}.udmpatch"));
    }
    path
}

/// The file for what was chosen in the system's dialog. That asked before
/// replacing a file, but only for the name without the ending that is added
/// here. Reads the disk as well.
pub fn chosen_path(chosen: &Path) -> PathBuf {
    let path = with_extension(chosen);
    match (path.parent(), path.file_name().and_then(|name| name.to_str())) {
        (Some(folder), Some(name)) if path != chosen => free_path(folder, name),
        _ => path,
    }
}

/// Under the name of a version: "Project Meridian · 48 GB"
pub fn version_line(folder: &str, version: &VersionInfo) -> String {
    format!("{folder} · {}", format::bytes(version.full_size))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{chosen_path, file_name, free_path, with_extension};

    #[test]
    fn a_patch_is_always_saved_as_a_patch() {
        assert_eq!(with_extension(Path::new("D:/x/update")), Path::new("D:/x/update.udmpatch"));
        assert_eq!(with_extension(Path::new("D:/x/v1.4")), Path::new("D:/x/v1.4.udmpatch"));
        assert_eq!(with_extension(Path::new("D:/x/a.UDMPATCH")), Path::new("D:/x/a.UDMPATCH"));
    }

    #[test]
    fn a_suggested_file_name_can_be_saved() {
        assert_eq!(file_name("Project Meridian", Some("V1.4.2")), "Project Meridian V1.4.2.udmpatch");
        assert_eq!(file_name("Tide: Water?", None), "Tide- Water- update.udmpatch");
        assert!(file_name(&"x".repeat(500), None).len() < 200);
    }

    #[test]
    fn a_suggested_name_never_replaces_a_file() {
        let folder = tempfile::tempdir().expect("a folder");
        let name = "A update.udmpatch";
        assert_eq!(free_path(folder.path(), name), folder.path().join(name));
        std::fs::write(folder.path().join(name), b"x").expect("written");
        assert_eq!(free_path(folder.path(), name), folder.path().join("A update 2.udmpatch"));
        std::fs::write(folder.path().join("A update 2.udmpatch"), b"x").expect("written");
        assert_eq!(free_path(folder.path(), name), folder.path().join("A update 3.udmpatch"));

        // Nobody was asked about the name with the ending.
        assert_eq!(chosen_path(&folder.path().join("A update")), folder.path().join("A update 3.udmpatch"));
        assert_eq!(chosen_path(&folder.path().join(name)), folder.path().join(name), "replacing it was confirmed");
    }
}
