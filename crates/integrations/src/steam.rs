//! Read-only discovery of installed Steam applications.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use udm_core::{Error, ErrorKind, Result};

use crate::vdf::{self, Block, Value};

const MAX_LIBRARIES: usize = 64;
const MAX_APPS_PER_LIBRARY: usize = 4096;
/// Components Steam installs for itself rather than things a person registered.
const TOOL_APP_IDS: [u32; 4] = [228_980, 1_070_560, 1_391_110, 1_628_350];
const TOOL_NAME_PREFIXES: [&str; 2] = ["Steam Linux Runtime", "Steamworks Common"];
/// What follows "Proton " in the names of Valve's compatibility tool. There are
/// games whose names begin with that word, too.
const PROTON_VARIANTS: [&str; 6] = ["-", "Experimental", "Hotfix", "Next", "EasyAntiCheat", "BattlEye"];

/// Whether an installation is ready to be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallState {
    /// Completely installed and idle.
    Installed,
    /// Steam is changing it, or has paused while changing it.
    Updating,
    /// Not completely installed, or files are reported missing or damaged.
    Incomplete,
}

impl InstallState {
    /// Interprets the `StateFlags` of an application manifest.
    pub fn from_flags(flags: u32) -> Self {
        const FULLY_INSTALLED: u32 = 4;
        const DAMAGED: u32 = 32 | 128;
        // Update running, paused, started; uninstalling; reconfiguring,
        // validating, adding files, preallocating, downloading, staging,
        // committing and stopping.
        const BUSY: u32 = 256 | 512 | 1024 | 2048 | 0x00FF_0000;
        if flags & BUSY != 0 {
            Self::Updating
        } else if flags & FULLY_INSTALLED != 0 && flags & DAMAGED == 0 {
            Self::Installed
        } else {
            Self::Incomplete
        }
    }
}

/// One installed application, as Steam describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamApp {
    pub app_id: u32,
    pub name: String,
    /// Existing installation folder.
    pub folder: PathBuf,
    pub build_id: Option<u64>,
    pub last_updated_unix: Option<i64>,
    pub state_flags: u32,
}

impl SteamApp {
    pub fn state(&self) -> InstallState {
        InstallState::from_flags(self.state_flags)
    }
}

/// Every application of every library of the installed Steam, sorted by name.
/// Empty when Steam is not installed.
pub fn discover() -> Vec<SteamApp> {
    let mut seen = HashSet::new();
    let mut apps: Vec<SteamApp> =
        steam_dirs().iter().flat_map(|dir| discover_in(dir)).filter(|app| seen.insert(path_key(&app.folder))).collect();
    apps.sort_by_cached_key(|app| (app.name.to_lowercase(), app.app_id));
    apps
}

/// Like [`discover`], for a Steam installation in a known folder.
pub fn discover_in(steam_dir: &Path) -> Vec<SteamApp> {
    let mut apps = Vec::new();
    for library in libraries(steam_dir) {
        let steamapps = library.join("steamapps");
        for manifest in app_manifests(&steamapps) {
            match read_app(&steamapps, &manifest) {
                Ok(Some(app)) if !is_tool(&app) => apps.push(app),
                Ok(_) => {}
                Err(error) => tracing::warn!(path = %manifest.display(), %error, "skipped a Steam manifest"),
            }
        }
    }
    apps
}

/// The application installed in exactly `folder`, found from the library that
/// surrounds it (`<library>/steamapps/common/<name>`). Needs no registry, but
/// reads the library's manifests until it finds the right one.
pub fn app_for_folder(folder: &Path) -> Option<SteamApp> {
    look_up(folder).0
}

/// Whether Steam is changing the application in `folder`. Also true when it
/// cannot be told at this moment because Steam is writing a manifest.
pub(crate) fn is_updating(folder: &Path) -> bool {
    match look_up(folder) {
        (Some(app), _) => app.state() == InstallState::Updating,
        (None, in_flux) => in_flux,
    }
}

/// The application, and whether a manifest was locked or being replaced.
fn look_up(folder: &Path) -> (Option<SteamApp>, bool) {
    let named = |path: &Path, name: &str| path.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name));
    let common = folder.parent().filter(|path| named(path, "common"));
    let steamapps = common.and_then(Path::parent).filter(|path| named(path, "steamapps"));
    let (Some(steamapps), Some(wanted)) = (steamapps, folder.file_name()) else { return (None, false) };
    let mut in_flux = false;
    for manifest in app_manifests(steamapps) {
        match read_app(steamapps, &manifest) {
            Ok(Some(app)) if app.folder.file_name().is_some_and(|name| name.eq_ignore_ascii_case(wanted)) => {
                return (Some(app), false);
            }
            Err(e) => in_flux |= matches!(e.kind(), ErrorKind::FileInUse | ErrorKind::NotFound),
            Ok(_) => {}
        }
    }
    (None, in_flux)
}

fn steam_dirs() -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    crate::winapi::steam_paths().into_iter().filter(|p| p.is_dir() && seen.insert(path_key(p))).collect()
}

/// Case and separator insensitive, for removing duplicates.
fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn read_vdf(path: &Path) -> Result<Block> {
    let file = fs::File::open(path).map_err(Error::io("could not open", path))?;
    let mut bytes = Vec::new();
    file.take(vdf::MAX_VDF_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(Error::io("could not read", path))?;
    vdf::parse(&bytes)
}

/// The Steam folder itself plus every library it lists, existing ones only.
fn libraries(steam_dir: &Path) -> Vec<PathBuf> {
    let mut found = vec![steam_dir.to_owned()];
    for list in ["steamapps/libraryfolders.vdf", "config/libraryfolders.vdf"] {
        let Ok(root) = read_vdf(&steam_dir.join(list)) else { continue };
        let Some(folders) = root.block("libraryfolders") else { continue };
        for (key, value) in &folders.0 {
            if key.parse::<u32>().is_err() {
                continue;
            }
            // Old files hold the path directly, newer ones in a block.
            let path = match value {
                Value::Text(path) => Some(path.as_str()),
                Value::Block(block) => block.text("path"),
            };
            found.extend(path.map(PathBuf::from).filter(|p| p.is_absolute()));
        }
    }
    let mut seen = HashSet::new();
    found.retain(|p| seen.insert(path_key(p)) && p.join("steamapps").is_dir());
    found.truncate(MAX_LIBRARIES);
    found
}

fn app_manifests(steamapps: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(steamapps) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            name.starts_with("appmanifest_") && name.ends_with(".acf")
        })
        .map(|entry| entry.path())
        .take(MAX_APPS_PER_LIBRARY)
        .collect();
    found.sort();
    found
}

/// `None` when the manifest names no usable, existing folder.
fn read_app(steamapps: &Path, manifest: &Path) -> Result<Option<SteamApp>> {
    let root = read_vdf(manifest)?;
    let Some(state) = root.block("AppState") else { return Ok(None) };
    let number = |key| state.text(key).and_then(|v| v.parse::<u64>().ok());
    let (Some(app_id), Some(name), Some(dir)) =
        (number("appid").and_then(|v| u32::try_from(v).ok()), state.text("name"), state.text("installdir"))
    else {
        return Ok(None);
    };
    // The folder name comes from a file: it must name a direct child only.
    let mut parts = Path::new(dir).components();
    if !matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None)) {
        return Ok(None);
    }
    let folder = steamapps.join("common").join(dir);
    let name: String = name.chars().filter(|c| !c.is_control()).take(udm_core::version::MAX_NAME_CHARS).collect();
    if name.trim().is_empty() || !folder.is_dir() {
        return Ok(None);
    }
    Ok(Some(SteamApp {
        app_id,
        name,
        folder,
        build_id: number("buildid").filter(|id| *id > 0),
        last_updated_unix: number("LastUpdated").and_then(|v| i64::try_from(v).ok()).filter(|v| *v > 0),
        state_flags: number("StateFlags").and_then(|v| u32::try_from(v).ok()).unwrap_or(0),
    }))
}

fn is_tool(app: &SteamApp) -> bool {
    let proton = app.name.strip_prefix("Proton ").is_some_and(|rest| {
        rest.starts_with(|c: char| c.is_ascii_digit()) || PROTON_VARIANTS.iter().any(|v| rest.starts_with(v))
    });
    proton || TOOL_APP_IDS.contains(&app.app_id) || TOOL_NAME_PREFIXES.iter().any(|prefix| app.name.starts_with(prefix))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn add_app(library: &Path, id: u32, name: &str, dir: &str, flags: u32) -> PathBuf {
        let steamapps = library.join("steamapps");
        fs::create_dir_all(steamapps.join("common")).unwrap();
        let folder = steamapps.join("common").join(dir);
        fs::create_dir_all(&folder).unwrap();
        let text = format!(
            "\"AppState\"\n{{\n\"appid\" \"{id}\"\n\"name\" \"{name}\"\n\"installdir\" \"{dir}\"\n\
             \"StateFlags\" \"{flags}\"\n\"buildid\" \"1234567\"\n\"LastUpdated\" \"1700000000\"\n}}\n"
        );
        fs::write(steamapps.join(format!("appmanifest_{id}.acf")), text).unwrap();
        folder
    }

    #[test]
    fn finds_apps_across_libraries_and_skips_tools_and_damage() {
        let steam = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let folder = add_app(steam.path(), 10, "First Game", "First", 4);
        add_app(steam.path(), 228_980, "Steamworks Common Redistributables", "Redist", 4);
        add_app(steam.path(), 11, "Proton 9.0", "Proton", 4);
        add_app(steam.path(), 13, "Proton Experimental", "Proton - Experimental", 4);
        add_app(steam.path(), 14, "Proton Racer", "Racer", 4);
        add_app(second.path(), 20, "Second Game", "Second", 1026);
        let escaping = "\"AppState\" { \"appid\" \"30\" \"name\" \"Bad\" \"installdir\" \"..\" }";
        fs::write(steam.path().join("steamapps/appmanifest_30.acf"), escaping).unwrap();
        fs::write(steam.path().join("steamapps/appmanifest_31.acf"), "\"AppState\" {").unwrap();
        let escaped = second.path().to_string_lossy().replace('\\', "\\\\");
        let list = format!("\"libraryfolders\" {{ \"0\" {{ \"path\" \"{escaped}\" }} \"1\" \"Z:\\\\missing\" }}");
        fs::write(steam.path().join("steamapps/libraryfolders.vdf"), list).unwrap();

        let apps = discover_in(steam.path());
        let names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["First Game", "Proton Racer", "Second Game"]);
        assert_eq!(apps[0].build_id, Some(1_234_567));
        assert_eq!(apps[0].last_updated_unix, Some(1_700_000_000));
        assert_eq!(apps[0].state(), InstallState::Installed);
        assert_eq!(apps[2].state(), InstallState::Updating);
        assert_eq!(app_for_folder(&folder).unwrap().app_id, 10);
        assert_eq!(app_for_folder(steam.path()), None);
    }

    #[test]
    fn a_manifest_that_steam_is_writing_counts_as_updating() {
        use std::os::windows::fs::OpenOptionsExt;

        let steam = tempfile::tempdir().unwrap();
        let folder = add_app(steam.path(), 10, "Game", "Game", 4);
        assert!(!is_updating(&folder));
        let manifest = steam.path().join("steamapps/appmanifest_10.acf");
        let held = fs::OpenOptions::new().write(true).share_mode(0).open(&manifest).unwrap();
        assert!(is_updating(&folder));
        drop(held);
        assert!(!is_updating(&folder));
        // A manifest that stays damaged must not hold anything up for ever.
        fs::write(&manifest, "\"AppState\" {").unwrap();
        assert!(!is_updating(&folder));
    }

    #[test]
    fn state_flags_distinguish_ready_updating_and_incomplete() {
        use InstallState::*;
        for (flags, expected) in [
            (4, Installed),
            (68, Installed),
            (6, Installed),
            (1026, Updating),
            (0x10_0004, Updating),
            (2, Incomplete),
            (36, Incomplete),
        ] {
            assert_eq!(InstallState::from_flags(flags), expected, "{flags}");
        }
    }
}
