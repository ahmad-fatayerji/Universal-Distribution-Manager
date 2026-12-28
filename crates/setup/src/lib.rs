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
mod registry;
mod remove;
mod shortcut;
mod silent;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
#[cfg(test)]
mod tests;

pub use entries::{Choices, Found, State, choose_folder, current_choices, detect, note_version};
pub use install::install;
pub use places::Places;
pub use remove::{continue_from_temp, is_installed_at, uninstall};
pub use silent::{Exit, launch, silent_install, silent_uninstall};

/// The programs of an installation, the app itself first.
pub const APP: &str = "udm.exe";
pub const HELPERS: [&str; 2] = ["udm-cli.exe", "udm-updater.exe"];

/// Whether a program of this installation is open, or an update of it is being
/// put in place.
pub fn in_use(folder: &std::path::Path) -> bool {
    install::programs_in_use(folder)
}
