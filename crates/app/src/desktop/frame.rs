//! Taking the window from the screen and the taskbar, and bringing it back as it
//! was left. A test window has no handle, so nothing happens to it.

use gpui_kit::Window;

#[cfg(windows)]
fn handle(window: &Window) -> Option<windows::Win32::Foundation::HWND> {
    use raw_window_handle::RawWindowHandle;

    let handle = raw_window_handle::HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return None };
    Some(windows::Win32::Foundation::HWND(handle.hwnd.get() as *mut std::ffi::c_void))
}

pub fn hide(window: &Window) {
    #[cfg(windows)]
    if let Some(window) = handle(window) {
        use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindowAsync};
        // SAFETY: our own window. Posted, so that nothing calls back into the
        // app while it is being updated.
        let _ = unsafe { ShowWindowAsync(window, SW_HIDE) };
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// Also restores a window that was minimised, to the size it had before that.
pub fn show(window: &Window) {
    #[cfg(windows)]
    if let Some(window) = handle(window) {
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SW_SHOW, ShowWindowAsync};
        // SAFETY: our own window, as above.
        unsafe {
            let command = if IsIconic(window).as_bool() { SW_RESTORE } else { SW_SHOW };
            let _ = ShowWindowAsync(window, command);
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

pub fn is_minimized(window: &Window) -> bool {
    #[cfg(windows)]
    if let Some(window) = handle(window) {
        // SAFETY: only asks about our own window.
        return unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(window) }.as_bool();
    }
    #[cfg(not(windows))]
    let _ = window;
    false
}
