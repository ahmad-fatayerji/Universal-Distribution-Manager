//! Keeps COM in use for as long as the program runs.
//!
//! iroh asks Windows for the default route through COM, on threads that never enter
//! it. As long as somebody else is in it, those threads work without being counted:
//! the library in between (`wmi`) holds COM itself only if it finds nobody there. When
//! the last one who is counted leaves, as after making a shortcut or at the end of the
//! app's window, Windows takes COM down and unloads the libraries that a question is
//! running in. That is an access violation, or a thread that never returns.

use std::sync::Once;

use windows::Win32::System::Com::CoIncrementMTAUsage;

/// Call before the first thread that may ask.
pub(crate) fn keep() {
    static KEPT: Once = Once::new();
    KEPT.call_once(|| {
        // Never given back: a question may outlive the node it was asked for.
        // SAFETY: may be called on any thread, whether it entered COM or not.
        if let Err(error) = unsafe { CoIncrementMTAUsage() } {
            tracing::warn!(%error, "COM may go while the network uses it");
        }
    });
}
