//! The icon in the notification area, its menu and its notification, on a hidden
//! window of its own whose messages gpui's loop hands out. The window procedure
//! only reports what was asked for: the app acts on it later, outside of it.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use futures::channel::mpsc::UnboundedSender;
use udm_api::{Error, ErrorKind, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_RESPECT_QUIET_TIME, NIIF_USER, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, GWLP_USERDATA,
    GetSystemMetrics, GetWindowLongPtrW, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, PostMessageW, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SetForegroundWindow,
    SetMenuDefaultItem, SetWindowLongPtrW, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenu, WINDOW_EX_STYLE, WM_APP, WM_CONTEXTMENU, WM_NULL, WNDCLASSW, WS_POPUP,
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

/// Behind the window, for as long as it is there.
struct State {
    events: UnboundedSender<TrayEvent>,
    /// The logo that `build.rs` puts into the program.
    icon: HICON,
    /// Sent to every window when the taskbar starts anew.
    taskbar_created: u32,
    work: RefCell<Option<String>>,
    menu_open: Cell<bool>,
}

pub struct WindowsTray {
    window: HWND,
    /// Freed after the window, which points to it.
    state: *mut State,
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

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: ICON_ID, ..Default::default() }
}

fn tooltip(work: Option<&str>) -> String {
    match work {
        Some(work) => format!("UDM\n{work}"),
        None => "UDM".into(),
    }
}

/// The icon as it should be now.
fn shown(window: HWND, state: &State) -> NOTIFYICONDATAW {
    let mut data = icon_data(window);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = CALLBACK;
    data.hIcon = state.icon;
    put(&mut data.szTip, &tooltip(state.work.borrow().as_deref()));
    data
}

fn add(window: HWND, state: &State) -> bool {
    let mut data = shown(window, state);
    // SAFETY: the data is complete and says its own size.
    unsafe {
        if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            return false;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
    }
    true
}

fn show_menu(window: HWND, state: &State, at: POINT) {
    if state.menu_open.replace(true) {
        return;
    }
    // SAFETY: the menu is ours from here to where it is destroyed, the texts are
    // copied by each call, and the window is the one that this procedure serves.
    let chosen = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            state.menu_open.set(false);
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, OPEN, w!("Open UDM"));
        let work = state.work.borrow().clone();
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
    state.menu_open.set(false);
    let event = match chosen {
        OPEN => TrayEvent::Open,
        SETTINGS => TrayEvent::Settings,
        QUIT => TrayEvent::Quit,
        _ => return,
    };
    let _ = state.events.unbounded_send(event);
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: zero until `new` has put the state there, and freed only after the
    // window is destroyed.
    let state = unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *const State).as_ref() };
    if let Some(state) = state {
        if message == state.taskbar_created {
            add(window, state);
        }
        if message == CALLBACK {
            // With version 4 the low word says what happened and `wparam` where.
            match (lparam.0 & 0xffff) as u32 {
                NIN_SELECT | KEY_SELECT => {
                    let _ = state.events.unbounded_send(TrayEvent::Open);
                }
                NIN_BALLOONUSERCLICK => {
                    let _ = state.events.unbounded_send(TrayEvent::Settings);
                }
                WM_CONTEXTMENU => {
                    let coordinate = |shift: usize| i32::from((wparam.0 >> shift) as u16 as i16);
                    show_menu(window, state, POINT { x: coordinate(0), y: coordinate(16) });
                }
                _ => {}
            }
            return LRESULT(0);
        }
    }
    // SAFETY: what Windows sent, passed on.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn failed(what: &str, error: windows::core::Error) -> Error {
    Error::new(ErrorKind::Io, format!("{what}: {error}"))
}

impl WindowsTray {
    /// Call on the thread that runs the message loop.
    pub fn new(events: UnboundedSender<TrayEvent>) -> Result<Self> {
        // SAFETY: the names are constants; the state outlives the window, see
        // `Drop`. A class that is already registered is left as it is.
        unsafe {
            let program = GetModuleHandleW(None).map_err(|error| failed("finding this program", error))?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: program.into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassW(&class);
            let size = GetSystemMetrics(SM_CXSMICON);
            // Resource 1 as a number in the place of a name.
            let logo = PCWSTR(std::ptr::without_provenance(1));
            let icon = LoadImageW(Some(program.into()), logo, IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
                .map_err(|error| failed("loading the logo", error))?;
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
            let state = Box::into_raw(Box::new(State {
                events,
                icon: HICON(icon.0),
                taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
                work: RefCell::default(),
                menu_open: Cell::default(),
            }));
            SetWindowLongPtrW(window, GWLP_USERDATA, state as *const c_void as isize);
            let tray = Self { window, state };
            // Where there is no taskbar yet, it comes when one says that it
            // started.
            add(window, &*state);
            Ok(tray)
        }
    }

    fn state(&self) -> &State {
        // SAFETY: freed only in `Drop`.
        unsafe { &*self.state }
    }
}

impl Tray for WindowsTray {
    fn is_there(&self) -> bool {
        // Changing nothing fails where there is no icon.
        // SAFETY: the data says its own size.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &shown(self.window, self.state())) }.as_bool()
            || add(self.window, self.state())
    }

    fn show_work(&self, line: Option<&str>) {
        *self.state().work.borrow_mut() = line.map(str::to_owned);
        // SAFETY: as above.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &shown(self.window, self.state())) };
    }

    fn notify(&self, title: &str, text: &str) {
        let mut data = icon_data(self.window);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_USER | NIIF_RESPECT_QUIET_TIME;
        data.hBalloonIcon = self.state().icon;
        put(&mut data.szInfoTitle, title);
        put(&mut data.szInfo, text);
        // SAFETY: as above.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }
}

impl Drop for WindowsTray {
    fn drop(&mut self) {
        // SAFETY: the icon and the window are ours; after the window is gone the
        // procedure cannot reach the state any more.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(self.window));
            SetWindowLongPtrW(self.window, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.window);
            drop(Box::from_raw(self.state));
        }
    }
}

#[cfg(test)]
mod tests {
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
}
