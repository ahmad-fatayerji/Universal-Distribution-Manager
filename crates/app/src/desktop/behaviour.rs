//! Whether the window goes to the tray. Nothing here touches a window: the shell
//! asks, then does.
//!
//! Without an icon to come back through there would be no way to a window that is
//! hidden. What does not ask: Windows shutting down, and an update of the app that
//! has to restart it, end UDM whether its window is hidden or not (`app.rs`).

use udm_api::{WhenClosed, WhenMinimized};

/// The close button, `Alt+F4` and *Close window* in the taskbar. Where the window
/// does not go to the tray, UDM ends.
pub fn hides_when_closed(when: WhenClosed, has_tray: bool) -> bool {
    has_tray && when == WhenClosed::Tray
}

/// Whether a window that was just minimised leaves the taskbar.
pub fn hides_when_minimized(when: WhenMinimized, has_tray: bool) -> bool {
    has_tray && when == WhenMinimized::Tray
}

/// Whether a start shows no window. One that was given something to open has to
/// show it.
pub fn starts_hidden(background: bool, has_file: bool, has_tray: bool) -> bool {
    background && !has_file && has_tray
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: [bool; 2] = [false, true];

    #[test]
    fn the_window_goes_to_the_tray_only_if_that_is_chosen_and_there_is_one() {
        for tray in BOTH {
            assert_eq!(hides_when_closed(WhenClosed::Tray, tray), tray);
            assert!(!hides_when_closed(WhenClosed::Quit, tray));
            assert_eq!(hides_when_minimized(WhenMinimized::Tray, tray), tray);
            assert!(!hides_when_minimized(WhenMinimized::Taskbar, tray));
        }
    }

    #[test]
    fn only_a_quiet_start_with_a_tray_and_nothing_to_show_has_no_window() {
        for background in BOTH {
            for file in BOTH {
                for tray in BOTH {
                    let hidden = starts_hidden(background, file, tray);
                    assert_eq!(hidden, background && !file && tray, "{background} {file} {tray}");
                }
            }
        }
    }
}
