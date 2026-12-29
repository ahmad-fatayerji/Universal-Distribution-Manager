//! What the app has of the desktop beyond its window: the icon in the tray, the
//! entry that starts it with Windows, and hiding and showing the window. Each is
//! behind a small interface with a stand-in, so that tests and sample data never
//! change this computer.

pub mod autostart;
pub mod behaviour;
mod frame;
#[cfg(windows)]
mod others;
#[cfg(windows)]
mod windows_tray;

use std::rc::Rc;
use std::sync::Arc;

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{App, Global};

pub use self::autostart::{Autostart, StandInAutostart, StartState};
pub use self::frame::{bring_up, has_system_dialog, hide, is_minimized, is_on_screen};
#[cfg(any(test, feature = "driver"))]
pub use self::stand_in::StandInTray;

/// What is asked for through the icon or a notification of it, or by another
/// program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    Open,
    Settings,
    /// A click on the notification that was shown last.
    Notice,
    Quit,
    /// There is no taskbar to put the icon in, and none came for a while.
    Lost,
}

/// The icon beside the clock. It goes when this is dropped.
pub trait Tray {
    /// Whether there is an icon to come back through, right now.
    fn is_there(&self) -> bool;
    /// Whether one is still expected, as while Windows signs in. It comes, or
    /// [`TrayEvent::Lost`] does.
    fn is_awaited(&self) -> bool {
        false
    }
    /// The line about running work, in the tooltip and the menu.
    fn show_work(&self, line: Option<&str>);
    /// A notification of Windows. A click on it is a [`TrayEvent::Notice`]. `false`
    /// where nobody would see it now.
    fn notify(&self, title: &str, text: &str) -> bool;
}

/// Where there is no tray.
pub struct NoTray;

impl Tray for NoTray {
    fn is_there(&self) -> bool {
        false
    }
    fn show_work(&self, _: Option<&str>) {}
    fn notify(&self, _: &str, _: &str) -> bool {
        false
    }
}

#[derive(Clone)]
pub struct Desktop {
    pub tray: Rc<dyn Tray>,
    /// `None` where UDM cannot be started with Windows as it runs now.
    pub autostart: Option<Arc<dyn Autostart>>,
}

impl Global for Desktop {}

impl Default for Desktop {
    fn default() -> Self {
        Self { tray: Rc::new(NoTray), autostart: None }
    }
}

pub fn get(cx: &App) -> Desktop {
    cx.try_global::<Desktop>().cloned().unwrap_or_default()
}

/// The desktop of this user. `sample` data changes nothing on this computer, and
/// with a data folder of one's own the entry would start UDM on other data.
pub fn real(sample: bool, own_data: bool, events: UnboundedSender<TrayEvent>) -> Desktop {
    let autostart: Option<Arc<dyn Autostart>> = match (sample, own_data) {
        (true, _) => Some(Arc::new(StandInAutostart::default())),
        (false, true) => None,
        #[cfg(windows)]
        (false, false) => autostart::RunEntry::of_this_program().map(|entry| Arc::new(entry) as Arc<dyn Autostart>),
        #[cfg(not(windows))]
        (false, false) => None,
    };
    #[cfg(windows)]
    others::take_requests(&events);
    // Both can run beside each other, and only one of them has real folders.
    let name = if sample { "UDM, sample data" } else { "UDM" };
    Desktop { tray: tray(name, events), autostart }
}

fn tray(name: &'static str, events: UnboundedSender<TrayEvent>) -> Rc<dyn Tray> {
    // The hidden desktop of automated pictures has no taskbar; this stands in
    // for one, so that what follows from having a tray can be seen there.
    #[cfg(feature = "driver")]
    if std::env::var_os("UDM_TRAY").is_some_and(|value| value == "stand-in") {
        return Rc::new(StandInTray::default());
    }
    #[cfg(windows)]
    match windows_tray::WindowsTray::new(name, events) {
        Ok(tray) => return Rc::new(tray),
        Err(error) => tracing::warn!(%error, "no icon in the tray"),
    }
    #[cfg(not(windows))]
    drop((name, events));
    Rc::new(NoTray)
}

#[cfg(any(test, feature = "driver"))]
mod stand_in {
    use std::cell::{Cell, RefCell};

    use super::Tray;

    /// A tray that only remembers what it was told.
    #[derive(Default)]
    pub struct StandInTray {
        pub gone: Cell<bool>,
        /// Nobody would see a notification now.
        pub busy: Cell<bool>,
        pub work: RefCell<Option<String>>,
        pub notices: RefCell<Vec<(String, String)>>,
    }

    impl Tray for StandInTray {
        fn is_there(&self) -> bool {
            !self.gone.get()
        }
        fn show_work(&self, line: Option<&str>) {
            *self.work.borrow_mut() = line.map(str::to_owned);
        }
        fn notify(&self, title: &str, text: &str) -> bool {
            if self.busy.get() {
                return false;
            }
            self.notices.borrow_mut().push((title.into(), text.into()));
            true
        }
    }
}
