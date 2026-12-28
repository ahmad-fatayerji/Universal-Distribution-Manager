//! The icon in the notification area, its menu and its notification, on a hidden
//! window of its own whose messages gpui's loop hands out. The window procedure
//! only reports what was asked for: the app acts on it later, outside of it.
//!
//! Whoever sends these messages, this window can do no more than its menu offers.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use futures::channel::mpsc::UnboundedSender;
use udm_api::{Error, ErrorKind, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_LARGE_ICON, NIIF_RESPECT_QUIET_TIME, NIIF_USER,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, QUNS_ACCEPTS_NOTIFICATIONS, QUNS_APP, SHQueryUserNotificationState, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, ChangeWindowMessageFilterEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, HICON, IMAGE_ICON, KillTimer, LR_DEFAULTCOLOR,
    LoadImageW, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSGFLT_ALLOW, PostMessageW, RegisterClassW, RegisterWindowMessageW,
    SM_CXICON, SM_CXSMICON, SYSTEM_METRICS_INDEX, SetForegroundWindow, SetMenuDefaultItem, SetTimer, SetWindowLongPtrW,
    TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WINDOW_EX_STYLE, WM_APP, WM_CLOSE,
    WM_CONTEXTMENU, WM_NULL, WM_TIMER, WNDCLASSW, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::{Tray, TrayEvent};

/// What the icon sends to the window.
const CALLBACK: u32 = WM_APP + 1;
const ICON_ID: u32 = 1;
const OPEN: usize = 1;
const SETTINGS: usize = 2;
const QUIT: usize = 3;
const CLASS: PCWSTR = w!("UDM tray");
/// The icon was chosen with the keyboard.
const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;

/// While Windows signs in or its taskbar starts anew, that may not answer yet.
/// It is asked again as often as this before the app is told.
const TRIES: u32 = 30;
const TRY_AGAIN: usize = 1;
const EVERY_MS: u32 = 2000;

/// The logo that `build.rs` puts into the program, at one size.
struct Logo {
    handle: HICON,
    size: i32,
}

impl Logo {
    fn load(size: i32) -> Result<Self> {
        // Resource 1 as a number in the place of a name.
        let logo = PCWSTR(std::ptr::without_provenance(1));
        // SAFETY: asks for a resource of this program.
        let loaded = unsafe {
            GetModuleHandleW(None)
                .and_then(|program| LoadImageW(Some(program.into()), logo, IMAGE_ICON, size, size, LR_DEFAULTCOLOR))
        };
        let handle = loaded.map_err(|error| failed("loading the logo", error))?;
        Ok(Self { handle: HICON(handle.0), size })
    }
}

impl Drop for Logo {
    fn drop(&mut self) {
        // SAFETY: loaded by us and not shared; the taskbar has a copy.
        let _ = unsafe { DestroyIcon(self.handle) };
    }
}

/// Behind the window, for as long as either is in use: the tray may go while its
/// menu is open, which runs a loop of its own inside the window procedure.
struct State {
    /// What the icon is called.
    name: &'static str,
    events: UnboundedSender<TrayEvent>,
    logo: RefCell<Option<Logo>>,
    /// The larger one of the notification.
    notice_logo: RefCell<Option<Logo>>,
    /// Sent to every window when the taskbar starts anew, and when the main screen
    /// gets another scale.
    taskbar_created: u32,
    work: RefCell<Option<String>>,
    menu_open: Cell<bool>,
    /// How often it is still tried to put the icon up; 0 when nothing is awaited.
    tries_left: Cell<u32>,
}

pub struct WindowsTray {
    window: HWND,
    state: Rc<State>,
}

/// Copies as much as fits, on a whole character, and ends with a zero.
fn put(into: &mut [u16], text: &str) {
    let mut at = 0;
    for letter in text.chars() {
        let mut units = [0; 2];
        let units = letter.encode_utf16(&mut units);
        if at + units.len() >= into.len() {
            break;
        }
        into[at..at + units.len()].copy_from_slice(units);
        at += units.len();
    }
    into[at] = 0;
}

/// An icon's size on the main screen, where the taskbar with the clock is.
fn size_of_icon(kind: SYSTEM_METRICS_INDEX) -> i32 {
    let (mut dpi, mut same) = (96, 96);
    // SAFETY: only asks, and writes the two numbers.
    unsafe {
        let main = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let _ = GetDpiForMonitor(main, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
        GetSystemMetricsForDpi(kind, dpi).max(16)
    }
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: ICON_ID, ..Default::default() }
}

impl State {
    fn send(&self, event: TrayEvent) {
        let _ = self.events.unbounded_send(event);
    }

    fn tooltip(&self) -> String {
        match self.work.borrow().as_deref() {
            Some(work) => format!("{}\n{work}", self.name),
            None => self.name.into(),
        }
    }

    /// The icon as it should be now.
    fn shown(&self, window: HWND) -> NOTIFYICONDATAW {
        let mut data = icon_data(window);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = CALLBACK;
        data.hIcon = self.logo.borrow().as_ref().map(|logo| logo.handle).unwrap_or_default();
        put(&mut data.szTip, &self.tooltip());
        data
    }

    fn update(&self, window: HWND) -> bool {
        // SAFETY: the data is complete and says its own size. Fails where there is
        // no icon.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.shown(window)) }.as_bool()
    }

    /// Puts the icon up, or as it should be if it is there. `false` if the taskbar
    /// does not take it.
    fn put_up(&self, window: HWND) -> bool {
        let size = size_of_icon(SM_CXSMICON);
        let fits = self.logo.borrow().as_ref().is_some_and(|logo| logo.size == size);
        let other = if fits { None } else { Logo::load(size).ok() };
        // The one before stays until the taskbar has the other.
        let _before = other.and_then(|logo| self.logo.replace(Some(logo)));
        // SAFETY: as in `update`.
        if !self.update(window) && !unsafe { Shell_NotifyIconW(NIM_ADD, &self.shown(window)) }.as_bool() {
            return false;
        }
        let mut data = icon_data(window);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // Also for one that was there: a slow taskbar may have taken it without
        // saying so.
        // SAFETY: as in `update`.
        let _ = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) };
        true
    }

    /// Puts the icon up, now or as soon as there is a taskbar for it.
    fn settle(&self, window: HWND) {
        if self.put_up(window) {
            return self.stop_trying(window);
        }
        if self.tries_left.replace(TRIES) == 0 {
            // SAFETY: a timer of our own window, which ends with it.
            if unsafe { SetTimer(Some(window), TRY_AGAIN, EVERY_MS, None) } == 0 {
                self.tries_left.set(0);
                self.send(TrayEvent::Lost);
            }
        }
    }

    fn try_again(&self, window: HWND) {
        let left = self.tries_left.get().saturating_sub(1);
        if self.put_up(window) {
            self.stop_trying(window);
        } else if left == 0 {
            self.stop_trying(window);
            tracing::warn!("no taskbar takes the icon");
            self.send(TrayEvent::Lost);
        } else {
            self.tries_left.set(left);
        }
    }

    fn stop_trying(&self, window: HWND) {
        if self.tries_left.replace(0) > 0 {
            // SAFETY: set by `settle`.
            let _ = unsafe { KillTimer(Some(window), TRY_AGAIN) };
        }
    }

    fn show_menu(&self, window: HWND, at: POINT) {
        if self.menu_open.replace(true) {
            return;
        }
        // SAFETY: the menu is ours from here to where it is destroyed, the texts are
        // copied by each call, and the window is the one that this procedure serves.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                self.menu_open.set(false);
                return;
            };
            let _ = AppendMenuW(menu, MF_STRING, OPEN, w!("Open UDM"));
            let work = self.work.borrow().clone();
            if let Some(work) = work {
                // A single `&` would underline the letter after it.
                let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &HSTRING::from(work.replace('&', "&&")));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, SETTINGS, w!("Settings"));
            let _ = AppendMenuW(menu, MF_STRING, QUIT, w!("Quit UDM"));
            let _ = SetMenuDefaultItem(menu, OPEN as u32, 0);
            // Without this the menu stays when something else is clicked.
            let _ = SetForegroundWindow(window);
            let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
            let chosen = TrackPopupMenu(menu, flags, at.x, at.y, None, window, None);
            let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            chosen.0 as usize
        };
        self.menu_open.set(false);
        match chosen {
            OPEN => self.send(TrayEvent::Open),
            SETTINGS => self.send(TrayEvent::Settings),
            QUIT => self.send(TrayEvent::Quit),
            _ => {}
        }
    }

    /// What was done with the icon. With version 4 the low word of `lparam` says
    /// what happened and `wparam` where.
    fn icon_says(&self, window: HWND, wparam: WPARAM, lparam: LPARAM) {
        match (lparam.0 & 0xffff) as u32 {
            NIN_SELECT | KEY_SELECT => self.send(TrayEvent::Open),
            NIN_BALLOONUSERCLICK => self.send(TrayEvent::Settings),
            WM_CONTEXTMENU => {
                let coordinate = |shift: usize| i32::from((wparam.0 >> shift) as u16 as i16);
                self.show_menu(window, POINT { x: coordinate(0), y: coordinate(16) });
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: zero, or what `open` put there, which holds a count of its own until
    // `Drop` has taken it from the window. The one added here is for this call.
    let state = unsafe {
        let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *const State;
        (!state.is_null()).then(|| {
            Rc::increment_strong_count(state);
            Rc::from_raw(state)
        })
    };
    if let Some(state) = state {
        match message {
            CALLBACK => {
                state.icon_says(window, wparam, lparam);
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == TRY_AGAIN => {
                state.try_again(window);
                return LRESULT(0);
            }
            // Another program asks UDM to end. Left to Windows, this window would go,
            // and with it the icon that the hidden one is reached through.
            WM_CLOSE => {
                state.send(TrayEvent::Quit);
                return LRESULT(0);
            }
            _ if message == state.taskbar_created => state.settle(window),
            _ => {}
        }
    }
    // SAFETY: what Windows sent, passed on.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn failed(what: &str, error: windows::core::Error) -> Error {
    Error::new(ErrorKind::Io, format!("{what}: {error}"))
}

impl WindowsTray {
    /// The icon goes up at once, or as soon as there is a taskbar for it. Call on
    /// the thread that runs the message loop.
    pub fn new(name: &'static str, events: UnboundedSender<TrayEvent>) -> Result<Self> {
        let tray = Self::open(name, events, Some(Logo::load(size_of_icon(SM_CXSMICON))?))?;
        tray.state.settle(tray.window);
        Ok(tray)
    }

    /// Everything but the icon itself.
    fn open(name: &'static str, events: UnboundedSender<TrayEvent>, logo: Option<Logo>) -> Result<Self> {
        // SAFETY: the names are constants, and the window has a count of its own of
        // the state behind it, see `Drop`. A class that is already registered is left
        // as it is.
        unsafe {
            let program = GetModuleHandleW(None).map_err(|error| failed("finding this program", error))?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: program.into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassW(&class);
            // Never shown. Top level, or it would not hear of a new taskbar.
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!("UDM"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(program.into()),
                None,
            )
            .map_err(|error| failed("preparing the tray", error))?;
            let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
            // Run as administrator, it would not be let through from the taskbar.
            let _ = ChangeWindowMessageFilterEx(window, taskbar_created, MSGFLT_ALLOW, None);
            let state = Rc::new(State {
                name,
                events,
                logo: RefCell::new(logo),
                notice_logo: RefCell::default(),
                taskbar_created,
                work: RefCell::default(),
                menu_open: Cell::default(),
                tries_left: Cell::default(),
            });
            SetWindowLongPtrW(window, GWLP_USERDATA, Rc::into_raw(state.clone()) as isize);
            Ok(Self { window, state })
        }
    }
}

impl Tray for WindowsTray {
    fn is_there(&self) -> bool {
        self.state.put_up(self.window)
    }

    fn is_awaited(&self) -> bool {
        self.state.tries_left.get() > 0
    }

    fn show_work(&self, line: Option<&str>) {
        *self.state.work.borrow_mut() = line.map(str::to_owned);
        self.state.update(self.window);
    }

    fn notify(&self, title: &str, text: &str) -> bool {
        // During a full-screen game or a presentation, Windows would throw it away.
        // SAFETY: only asks.
        let state = unsafe { SHQueryUserNotificationState() };
        if state.is_ok_and(|state| state != QUNS_ACCEPTS_NOTIFICATIONS && state != QUNS_APP) {
            return false;
        }
        let logo = Logo::load(size_of_icon(SM_CXICON)).ok();
        let mut data = icon_data(self.window);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON | NIIF_RESPECT_QUIET_TIME;
        data.hBalloonIcon = logo.as_ref().map(|logo| logo.handle).unwrap_or_default();
        put(&mut data.szInfoTitle, title);
        put(&mut data.szInfo, text);
        // Kept until the next one: the taskbar reads it when it gets to it.
        *self.state.notice_logo.borrow_mut() = logo;
        // SAFETY: the data says its own size.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool()
    }
}

impl Drop for WindowsTray {
    fn drop(&mut self) {
        // SAFETY: the icon and the window are ours. The count is the one of `open`,
        // and no call that comes later can reach the state any more. One that runs
        // now, with its menu open, has its own; the menu goes with the window.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(self.window));
            let state = SetWindowLongPtrW(self.window, GWLP_USERDATA, 0) as *const State;
            let _ = DestroyWindow(self.window);
            if !state.is_null() {
                Rc::decrement_strong_count(state);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use futures::channel::mpsc;
    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, IsWindowVisible, SendMessageW};

    use super::*;

    #[test]
    fn a_long_name_is_cut_on_a_whole_character() {
        let mut into = [7u16; 6];
        put(&mut into, "abcd\u{1f600}ef");
        assert_eq!(String::from_utf16(&into[..4]).expect("whole characters"), "abcd");
        assert_eq!(into[4], 0);
        put(&mut into, "ab");
        assert_eq!(&into[..3], &[97, 98, 0]);
    }

    /// The window without its icon, so that nothing is shown on this computer.
    #[test]
    fn the_hidden_window_only_reports_and_stays_until_the_tray_goes() {
        let (sender, mut events) = mpsc::unbounded();
        let tray = WindowsTray::open("UDM", sender, None).expect("a hidden window");
        let (window, state) = (tray.window, Rc::downgrade(&tray.state));
        // SAFETY: our own window, on the thread that made it.
        let send = |message, what: u32| unsafe {
            SendMessageW(window, message, None, Some(LPARAM(what as isize)));
        };
        let is_there = || unsafe { IsWindow(Some(window)) }.as_bool();
        assert!(!unsafe { IsWindowVisible(window) }.as_bool());
        // As from `taskkill`, an installer or a program that closes others.
        send(WM_CLOSE, 0);
        assert!(is_there(), "the icon would go with it");
        for what in [NIN_SELECT, KEY_SELECT, NIN_BALLOONUSERCLICK, 0x1234] {
            send(CALLBACK, what);
        }
        for expected in [TrayEvent::Quit, TrayEvent::Open, TrayEvent::Open, TrayEvent::Settings] {
            assert_eq!(events.try_recv().ok(), Some(expected));
        }
        assert!(events.try_recv().is_err(), "nothing else");
        drop(tray);
        assert!(!is_there());
        assert!(state.upgrade().is_none(), "freed");
        send(CALLBACK, NIN_SELECT);
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn the_tooltip_has_the_name_and_the_work() {
        let (sender, _events) = mpsc::unbounded();
        let tray = WindowsTray::open("UDM, sample data", sender, None).expect("a hidden window");
        assert_eq!(tray.state.tooltip(), "UDM, sample data");
        *tray.state.work.borrow_mut() = Some("Updating Kit, 43 %".into());
        assert_eq!(tray.state.tooltip(), "UDM, sample data\nUpdating Kit, 43 %");
    }
}
