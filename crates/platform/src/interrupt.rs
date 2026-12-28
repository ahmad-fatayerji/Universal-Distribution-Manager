//! Ctrl+C in a console program, turned into a flag so that work can stop at a
//! safe point instead of being killed in the middle.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use udm_core::{Error, Result};
use windows::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};
use windows::core::BOOL;

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Runs on a thread that Windows creates for the event.
unsafe extern "system" fn handle(event: u32) -> BOOL {
    let ours = event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT;
    if ours {
        INTERRUPTED.store(true, Ordering::Release);
    }
    // False leaves closing the window and logging off to Windows.
    BOOL::from(ours)
}

/// From now on Ctrl+C and Ctrl+Break no longer end the program; ask
/// [`interrupted`].
pub fn catch_interrupts() -> Result<()> {
    // SAFETY: the handler only stores to an atomic.
    unsafe { SetConsoleCtrlHandler(Some(handle), true) }
        .map_err(|e| Error::io("could not watch for Ctrl+C", "")(io::Error::from(e)))
}

pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Console::CTRL_CLOSE_EVENT;

    use super::*;

    #[test]
    fn only_the_keys_are_caught() {
        catch_interrupts().unwrap();
        // SAFETY: as Windows calls it.
        unsafe {
            assert!(!handle(CTRL_CLOSE_EVENT).as_bool());
            assert!(!interrupted());
            assert!(handle(CTRL_C_EVENT).as_bool());
        }
        assert!(interrupted());
    }
}
