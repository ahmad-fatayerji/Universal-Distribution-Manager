//! Installing, updating and removing UDM for one user, without administrator
//! rights.
//!
//! The setup file is `udm.exe` itself with the other programs packed behind it
//! ([`package`]). Everything it touches is named by one value, [`Places`], so
//! that tests run entirely inside a folder and a registry key of their own.
//! Files are written beside their place and swapped in at the end; whatever
//! fails or is cancelled, what was installed before is as it was.

#[cfg(not(windows))]
compile_error!("udm-setup is only implemented for Windows");

mod changes;
mod entries;
mod install;
pub mod package;
mod places;
mod programs;
mod registry;
mod remove;
mod shortcut;
mod silent;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
#[cfg(test)]
mod tests;

pub use entries::{Choices, Found, State, choose_folder, current_choices, detect, is_installed_at, note_version};
pub use install::{Order, install};
pub use places::Places;
pub use programs::{Busy, busy};
pub use remove::{DATA, continue_from_temp, uninstall};
pub use silent::{Exit, launch, silent_install, silent_uninstall};

/// Lets this program load only libraries of Windows. A setup file lies among
/// other downloads, and Windows would prefer a library beside it to its own.
pub fn only_system_libraries() {
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
    // SAFETY: only sets where later loads look.
    if let Err(error) = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } {
        tracing::warn!(%error, "libraries are looked for as usual");
    }
}

/// The programs of an installation, the app itself first.
pub const APP: &str = "udm.exe";
pub const HELPERS: [&str; 2] = ["udm-cli.exe", "udm-updater.exe"];
