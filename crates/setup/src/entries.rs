//! What Windows is told about an installation, and what can be read back from
//! it: the entry under installed apps, the shortcuts, the start at sign-in and
//! the file types. Everything read here may have been written by anybody.

use std::fs;
use std::path::{Path, PathBuf};

use semver::Version;
use udm_core::{Error, ErrorKind, Result};

use crate::places::Places;
use crate::registry::{self, DEFAULT};
use crate::{APP, shortcut};

/// Extension, class and what it is called.
pub const FILE_TYPES: [(&str, &str, &str); 3] = [
    (".udmpatch", "UDM.Patch", "UDM update file"),
    (".udmlist", "UDM.FileList", "UDM file list"),
    (".udmaddon", "UDM.Addon", "UDM add-on"),
];
pub const RUN_NAME: &str = "UDM";

/// Files that are ours while an installation is being swapped.
pub const NEW_SUFFIX: &str = ".setup-new";
pub const OLD_SUFFIX: &str = ".setup-old";

/// What the person picks. The entry in the Start menu is always made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choices {
    pub folder: PathBuf,
    pub desktop: bool,
    pub startup: bool,
    pub file_types: bool,
}

/// How what is installed stands to this setup, by release number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Missing,
    Older,
    Equal,
    Newer,
    /// Installed, but nothing says which release.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub state: State,
    /// Of the installation, or where a new one would go.
    pub folder: PathBuf,
    pub version: Option<Version>,
}

/// Whether two paths name the same folder, as Windows compares them.
pub fn same(a: &Path, b: &Path) -> bool {
    let parts = |path: &Path| -> Vec<String> {
        path.components().map(|part| part.as_os_str().to_string_lossy().to_lowercase()).collect()
    };
    parts(a) == parts(b)
}

/// Whether `file` lies directly in `folder`.
pub fn inside(file: &Path, folder: &Path) -> bool {
    file.parent().is_some_and(|parent| same(parent, folder))
}

/// The program a command line starts: what is quoted at its start.
pub fn program_of(command: &str) -> Option<PathBuf> {
    let quoted = command.strip_prefix('"')?;
    Some(PathBuf::from(&quoted[..quoted.find('"')?]))
}

pub fn has_app(folder: &Path) -> bool {
    folder.join(APP).is_file()
}

/// The folder Windows lists for UDM, if it names one.
pub fn registered(places: &Places) -> Option<PathBuf> {
    let folder = PathBuf::from(registry::read_text(&places.uninstall_key(), "InstallLocation")?);
    folder.is_absolute().then_some(folder)
}

pub fn detect(places: &Places, setup: &Version) -> Found {
    let listed = registered(places).filter(|folder| has_app(folder));
    let version = listed.as_ref().and_then(|_| {
        let text = registry::read_text(&places.uninstall_key(), "DisplayVersion")?;
        Version::parse(&text).ok()
    });
    let Some(folder) = listed.or_else(|| Some(places.program.clone()).filter(|folder| has_app(folder))) else {
        return Found { state: State::Missing, folder: places.program.clone(), version: None };
    };
    let state = match &version {
        None => State::Unknown,
        Some(installed) => match installed.cmp_precedence(setup) {
            std::cmp::Ordering::Less => State::Older,
            std::cmp::Ordering::Equal => State::Equal,
            std::cmp::Ordering::Greater => State::Newer,
        },
    };
    Found { state, folder, version }
}

/// Nothing is there, or only what a setup that was cut off has left.
fn free(folder: &Path) -> bool {
    match fs::read_dir(folder) {
        Ok(entries) => entries.into_iter().all(|entry| {
            entry.is_ok_and(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name.ends_with(NEW_SUFFIX) || name.ends_with(OLD_SUFFIX)
            })
        }),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Whether UDM may be put into `folder`: an empty one, or an earlier
/// installation. Its files are removed by name and swapped one by one, so it
/// must not be shared with anything else.
pub fn accepts(folder: &Path) -> bool {
    folder.is_absolute() && folder.file_name().is_some() && (has_app(folder) || free(folder))
}

/// The folder to install into when the person picked `picked`: a `UDM` folder
/// of its own unless `picked` is empty or already one.
pub fn choose_folder(picked: &Path) -> Result<PathBuf> {
    if accepts(picked) {
        return Ok(picked.to_owned());
    }
    let own = picked.join("UDM");
    if picked.is_absolute() && accepts(&own) {
        return Ok(own);
    }
    Err(Error::new(ErrorKind::NotPossible, "Choose an empty folder for UDM."))
}

/// What an installation in `folder` has now, so that an update keeps it. A new
/// one opens UDM's files and nothing more.
pub fn current_choices(places: &Places, folder: &Path) -> Choices {
    let folder = folder.to_owned();
    if !has_app(&folder) {
        return Choices { folder, desktop: false, startup: false, file_types: true };
    }
    let desktop = shortcut::target(&Places::link_in(&places.desktop)).is_some_and(|to| inside(&to, &folder));
    let startup = starts_from(&places.run_key(), RUN_NAME, &folder);
    let (extension, class, _) = FILE_TYPES[0];
    let file_types = registry::read_text(&places.class_key(extension), DEFAULT).as_deref() == Some(class)
        && starts_from(&command_key(places, class), DEFAULT, &folder);
    Choices { folder, desktop, startup, file_types }
}

pub fn command_key(places: &Places, class: &str) -> String {
    places.class_key(&format!(r"{class}\shell\open\command"))
}

/// Whether the command in a value starts a program of the installation in
/// `folder`.
pub fn starts_from(key: &str, name: &str, folder: &Path) -> bool {
    registry::read_text(key, name)
        .and_then(|command| program_of(&command))
        .is_some_and(|program| inside(&program, folder))
}

/// An installation that updated itself says so, or the next setup would take it
/// for the release it was first installed as. Only for the folder that Windows
/// lists; a portable copy tells nothing.
pub fn note_version(places: &Places, folder: &Path, version: &Version) {
    let key = places.uninstall_key();
    let version = version.to_string();
    if !registered(places).is_some_and(|listed| same(&listed, folder))
        || registry::read_text(&key, "DisplayVersion").as_ref() == Some(&version)
    {
        return;
    }
    if let Err(error) = registry::write(&key, "DisplayVersion", &version.as_str().into()) {
        tracing::warn!(%error, "Windows still lists the earlier version");
    }
}
