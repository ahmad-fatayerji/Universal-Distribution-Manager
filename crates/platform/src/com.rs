//! COM, the part of Windows that the shell and WMI are asked through.

use std::sync::Once;

use windows::Win32::System::Com::CoIncrementMTAUsage;

/// Keeps COM up from now on, for as long as the program runs.
///
/// Windows counts who has entered COM. When the last one leaves, it takes COM down
/// for the whole process and unloads the libraries behind it, whoever is still in
/// them: a thread that uses COM without having entered it, which works while
/// somebody else is in, or one that enters at that moment. The program then ends
/// with an access violation or an abort inside Windows, or the thread never comes
/// back. So call this before a thread is started that may use COM without entering
/// it, and before entering COM only for a moment.
pub fn keep_com() {
    static KEPT: Once = Once::new();
    KEPT.call_once(|| {
        // Never given back: nobody knows when the last such thread is done.
        // SAFETY: may be called on any thread, whether it entered COM or not.
        if let Err(error) = unsafe { CoIncrementMTAUsage() } {
            tracing::warn!(%error, "COM may go while something uses it");
        }
    });
}
