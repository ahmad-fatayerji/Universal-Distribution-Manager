//! What Windows is told about an installation, and what can be read back from
//! it: the entry under installed apps, the shortcuts, the start at sign-in and
//! the file types. Everything read here may have been written by anybody.

use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};

use semver::Version;
use udm_core::{Error, ErrorKind, Result};
use windows::Win32::Storage::FileSystem::GetLongPathNameW;
use windows::core::PCWSTR;

use crate::places::Places;
use crate::registry::{self, DEFAULT};
use crate::{APP, HELPERS, shortcut};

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

/// How long the path of an installation may be. Windows starts programs with up
/// to 259 characters, also those in the updater's folder beside it.
const MAX_FOLDER: usize = 230;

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

/// `path` with the full names of its folders. Windows also knows most of them by
/// a short one, as in `C:\PROGRA~1`, and writes the full one into shortcuts. What
/// does not exist yet stays as it is.
pub fn long(path: &Path) -> PathBuf {
    if !path.as_os_str().to_string_lossy().contains('~') {
        return path.to_owned();
    }
    let found = path.ancestors().find_map(|known| Some((known, long_name(known)?)));
    match found {
        // Joining nothing would add a separator to the end.
        Some((known, full)) if known == path => full,
        Some((known, full)) => full.join(path.strip_prefix(known).expect("an ancestor is a prefix")),
        None => path.to_owned(),
    }
}

/// As Windows has it on the disk, if it is there.
fn long_name(path: &Path) -> Option<PathBuf> {
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // The longest path there can be, so asking once is enough.
    let mut full = vec![0; 1 << 15];
    // SAFETY: the name is zero-terminated, and the buffer is passed with its size.
    let length = unsafe { GetLongPathNameW(PCWSTR(name.as_ptr()), Some(&mut full)) } as usize;
    (1..full.len()).contains(&length).then(|| OsString::from_wide(&full[..length]).into())
}

fn parts(path: &Path) -> Vec<String> {
    long(path).components().map(|part| part.as_os_str().to_string_lossy().to_lowercase()).collect()
}

/// Whether two paths name the same folder, as Windows compares them.
pub fn same(a: &Path, b: &Path) -> bool {
    parts(a) == parts(b)
}

/// Whether `path` is `folder` or lies anywhere in it.
pub fn within(path: &Path, folder: &Path) -> bool {
    parts(path).starts_with(&parts(folder))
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

/// Whether Windows lists the installation in `folder`: only that one may remove
/// itself, never a portable copy.
pub fn is_installed_at(places: &Places, folder: &Path) -> bool {
    registered(places).is_some_and(|listed| same(&listed, folder))
}

pub fn detect(places: &Places, setup: &Version) -> Found {
    let listed = registered(places);
    let Some(folder) = listed.iter().chain([&places.program]).find(|folder| has_app(folder)).cloned() else {
        // Only the program may be gone: virus scanners delete what they do not
        // know. The new one goes to the same place.
        let folder = listed.filter(|folder| folder.is_dir() && check_folder(places, folder).is_ok());
        let folder = folder.unwrap_or_else(|| places.program.clone());
        return Found { state: State::Missing, folder, version: None };
    };
    let version = is_installed_at(places, &folder).then(|| listed_version(places)).flatten();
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

fn listed_version(places: &Places) -> Option<Version> {
    Version::parse(&registry::read_text(&places.uninstall_key(), "DisplayVersion")?).ok()
}

/// Nothing is there, or only what is ours: a setup that lost power, or an
/// installation without its main program.
fn free(folder: &Path) -> bool {
    let ours = |name: &str| {
        let name = name.strip_suffix(NEW_SUFFIX).or_else(|| name.strip_suffix(OLD_SUFFIX)).unwrap_or(name);
        [APP].iter().chain(&HELPERS).any(|known| known.eq_ignore_ascii_case(name))
    };
    match fs::read_dir(folder) {
        Ok(mut entries) => entries.all(|entry| entry.is_ok_and(|entry| entry.file_name().to_str().is_some_and(ours))),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Whether UDM may be put into `folder`: an empty one, or an earlier
/// installation. Its files are removed by name and swapped one by one, so it
/// must not be shared with anything else. The error says why not.
pub fn check_folder(places: &Places, folder: &Path) -> Result<()> {
    let why = if !folder.is_absolute() || folder.file_name().is_none() {
        "Choose an empty folder for UDM."
    } else if folder.as_os_str().encode_wide().count() > MAX_FOLDER {
        "The path of this folder is too long for a program. Choose a shorter one."
    } else if places.data.iter().any(|data| within(folder, data)) {
        // It would go together with the data.
        "UDM keeps its settings in this folder. Choose another one."
    } else if has_app(folder) || free(folder) {
        return Ok(());
    } else {
        "Choose an empty folder for UDM."
    };
    Err(Error::new(ErrorKind::NotPossible, why))
}

/// The folder to install into when the person picked `picked`: a `UDM` folder
/// of its own unless `picked` is empty or already one.
pub fn choose_folder(places: &Places, picked: &Path) -> Result<PathBuf> {
    if check_folder(places, picked).is_ok() {
        return Ok(picked.to_owned());
    }
    let own = picked.join("UDM");
    check_folder(places, &own).map(|()| own)
}

/// What an installation in `folder` has now, so that an update keeps it. A new
/// one opens UDM's files and nothing more.
pub fn current_choices(places: &Places, folder: &Path) -> Choices {
    let folder = folder.to_owned();
    let desktop = shortcut::target(&Places::link_in(&places.desktop)).is_some_and(|to| inside(&to, &folder));
    let startup = starts_from(&places.run_key(), RUN_NAME, &folder);
    // The version is listed last: without it, no setup has come to its end here
    // and nobody has decided against the files.
    let finished = is_installed_at(places, &folder) && listed_version(places).is_some();
    let (extension, class, _) = FILE_TYPES[0];
    let file_types = !finished
        || registry::read_text(&places.class_key(extension), DEFAULT).as_deref() == Some(class)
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
    if !is_installed_at(places, folder) || registry::read_text(&key, "DisplayVersion").as_ref() == Some(&version) {
        return;
    }
    if let Err(error) = registry::write(&key, "DisplayVersion", &version.as_str().into()) {
        tracing::warn!(%error, "Windows still lists the earlier version");
    }
}
