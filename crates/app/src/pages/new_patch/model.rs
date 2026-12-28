//! Names and places of a new patch.

use std::path::{Path, PathBuf};

use udm_api::{VersionInfo, format};

use crate::flows::pick::safe_name;
use crate::pages::item::date_line;

/// The name offered for the patch file.
pub fn file_name(name: &str, version: Option<&str>) -> String {
    format!("{}.udmpatch", safe_name(&format!("{name} {}", version.unwrap_or("update"))))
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

/// `name` in `folder`, numbered if something is there already: a patch never takes
/// the place of a file. Reads the disk: not on the UI thread.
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

/// The same for a file chosen in the system's dialog, which offers to replace one.
pub fn free_file(file: &Path) -> PathBuf {
    match (file.parent(), file.file_name().and_then(|name| name.to_str())) {
        (Some(folder), Some(name)) if file.exists() => free_path(folder, name),
        _ => file.to_path_buf(),
    }
}

/// Under the name of a version: "Project Meridian · 48 GB". Without a name the
/// date has to say which one of `all` it is.
pub fn version_line(folder: &str, version: &VersionInfo, all: &[VersionInfo]) -> String {
    let size = format::bytes(version.full_size);
    match version.title {
        Some(_) => format!("{folder} · {size}"),
        None => format!("{folder} · {} · {size}", date_line(version, all)),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{file_name, free_file, free_path, with_extension};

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
    }

    #[test]
    fn a_patch_never_replaces_a_file() {
        let folder = tempfile::tempdir().expect("a folder");
        let name = "A update.udmpatch";
        assert_eq!(free_path(folder.path(), name), folder.path().join(name));
        std::fs::write(folder.path().join(name), b"x").expect("written");
        assert_eq!(free_path(folder.path(), name), folder.path().join("A update 2.udmpatch"));
        std::fs::write(folder.path().join("A update 2.udmpatch"), b"x").expect("written");
        assert_eq!(free_path(folder.path(), name), folder.path().join("A update 3.udmpatch"));

        // The engine would refuse it, whatever was said in the system's dialog.
        assert_eq!(free_file(&folder.path().join(name)), folder.path().join("A update 3.udmpatch"));
        assert_eq!(free_file(&folder.path().join("B.udmpatch")), folder.path().join("B.udmpatch"));
    }
}
