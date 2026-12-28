//! Which way closing, minimising, quitting and starting take. Nothing here
//! touches a window: the shell asks, then does.
//!
//! What does not ask: Windows shutting down, and an update of the app that has to
//! restart it, end UDM whether it has a window or not (`app.rs`).

use udm_api::{WhenClosed, WhenMinimized};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The window goes to the tray and UDM goes on.
    Hide,
    /// The window comes up and asks, because work would be lost.
    Ask,
    /// UDM ends, after its tasks have come to a safe point.
    Quit,
}

/// *Quit UDM*, wherever it is chosen.
pub fn on_quit(loses_work: bool) -> Way {
    match loses_work {
        true => Way::Ask,
        false => Way::Quit,
    }
}

/// The close button, `Alt+F4` and *Close window* in the taskbar. Going to the
/// tray loses nothing, so it never asks. Without a tray there would be no way
/// back, so closing quits.
pub fn on_close(when: WhenClosed, has_tray: bool, loses_work: bool) -> Way {
    match when {
        WhenClosed::Tray if has_tray => Way::Hide,
        _ => on_quit(loses_work),
    }
}

/// Whether a window that was just minimised leaves the taskbar.
pub fn hides_when_minimized(when: WhenMinimized, has_tray: bool) -> bool {
    has_tray && when == WhenMinimized::Tray
}

/// Whether a start shows no window. One that was given something to open has to
/// show it, and without a tray a hidden window could not be reached.
pub fn starts_hidden(background: bool, has_file: bool, has_tray: bool) -> bool {
    background && !has_file && has_tray
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: [bool; 2] = [false, true];

    #[test]
    fn closing_goes_to_the_tray_quits_or_asks() {
        use WhenClosed::{Quit, Tray};
        // When closed, is there a tray, would work be lost.
        let ways = [
            (Tray, true, false, Way::Hide),
            (Tray, true, true, Way::Hide),
            (Tray, false, false, Way::Quit),
            (Tray, false, true, Way::Ask),
            (Quit, true, false, Way::Quit),
            (Quit, true, true, Way::Ask),
            (Quit, false, false, Way::Quit),
            (Quit, false, true, Way::Ask),
        ];
        for (when, tray, work, way) in ways {
            assert_eq!(on_close(when, tray, work), way, "{when:?}, tray {tray}, work {work}");
        }
    }

    #[test]
    fn quitting_asks_only_where_work_would_be_lost() {
        assert_eq!(on_quit(false), Way::Quit);
        assert_eq!(on_quit(true), Way::Ask);
    }

    #[test]
    fn minimising_leaves_the_taskbar_only_for_a_tray_that_is_there() {
        for tray in BOTH {
            assert!(!hides_when_minimized(WhenMinimized::Taskbar, tray));
            assert_eq!(hides_when_minimized(WhenMinimized::Tray, tray), tray);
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
