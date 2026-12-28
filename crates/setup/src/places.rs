//! Where an installation lives: folders and the registry. Nothing else in this
//! crate asks Windows where something belongs.

use std::path::{Path, PathBuf};

use udm_core::{Error, ErrorKind, Result};

// Tests, and builds for them, leave out the only code that asks for the real
// folders.
#[cfg(any(test, feature = "test-places"))]
use directories as _;

/// Names the folder that stands in for this computer in a build for tests.
#[cfg(any(test, feature = "test-places"))]
pub const TEST_VARIABLE: &str = "UDM_SETUP_PLACES";

/// The registry key below `HKEY_CURRENT_USER` under which tests keep theirs.
#[cfg(any(test, feature = "test-places"))]
pub const TEST_REGISTRY: &str = r"Software\UDM-setup-tests";

/// Where Windows has this user's programs in the Start menu: it can be moved,
/// like the desktop.
#[cfg(not(any(test, feature = "test-places")))]
fn start_menu() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt as _;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Programs, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

    // SAFETY: the identifier is a constant, and the answer is a string that is
    // read once and then freed as documented.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None).ok()?;
        let found = std::ffi::OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.as_ptr().cast()));
        Some(found.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    /// Where UDM goes unless the person chooses another folder.
    pub program: PathBuf,
    pub start_menu: PathBuf,
    pub desktop: PathBuf,
    /// UDM's own data: removed only when the person asks for it.
    pub data: [PathBuf; 2],
    pub temp: PathBuf,
    /// What stands for `HKEY_CURRENT_USER\Software`.
    pub registry: String,
}

impl Places {
    /// This user's places.
    #[cfg(not(any(test, feature = "test-places")))]
    pub fn current() -> Result<Self> {
        let missing = || Error::new(ErrorKind::NotFound, "Windows did not say where programs belong");
        let base = directories::BaseDirs::new().ok_or_else(missing)?;
        let user = directories::UserDirs::new().ok_or_else(missing)?;
        Ok(Self {
            program: base.data_local_dir().join("Programs").join("UDM"),
            start_menu: start_menu().ok_or_else(missing)?,
            desktop: user.desktop_dir().ok_or_else(missing)?.to_owned(),
            data: [base.data_dir().join("UDM"), base.data_local_dir().join("UDM")],
            temp: std::env::temp_dir(),
            registry: "Software".into(),
        })
    }

    /// The places of a test: this build never touches the real ones.
    #[cfg(any(test, feature = "test-places"))]
    pub fn current() -> Result<Self> {
        let root = std::env::var_os(TEST_VARIABLE).map(PathBuf::from).filter(|root| root.is_absolute());
        root.map(|root| Self::below(&root)).ok_or_else(|| {
            let detail = format!("this build is for tests and needs {TEST_VARIABLE}, a folder to stand in");
            Error::new(ErrorKind::NotPossible, detail)
        })
    }

    /// Everything inside `root`, and a registry key named after it.
    #[cfg(any(test, feature = "test-places"))]
    pub fn below(root: &Path) -> Self {
        let name: String = root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
            .collect();
        Self {
            program: root.join(r"Programs\UDM"),
            start_menu: root.join("Start Menu"),
            desktop: root.join("Desktop"),
            data: [root.join(r"Roaming\UDM"), root.join(r"Local\UDM")],
            temp: root.join("Temp"),
            registry: format!(r"{TEST_REGISTRY}\{name}"),
        }
    }

    pub(crate) fn uninstall_key(&self) -> String {
        format!(r"{}\Microsoft\Windows\CurrentVersion\Uninstall\UDM", self.registry)
    }

    pub(crate) fn run_key(&self) -> String {
        format!(r"{}\Microsoft\Windows\CurrentVersion\Run", self.registry)
    }

    pub(crate) fn class_key(&self, name: &str) -> String {
        format!(r"{}\Classes\{name}", self.registry)
    }

    pub(crate) fn link_in(folder: &Path) -> PathBuf {
        folder.join("UDM.lnk")
    }
}
