//! Taking the window from the screen and the taskbar, and bringing it back as it
//! was left. A test window has no handle, so nothing happens to it.

use gpui_kit::{App, Window};

pub fn hide(window: &Window) {
    if let Some(window) = native::handle(window) {
        native::hide(window);
    }
}

/// Puts the window on screen, minimised, hidden or behind others, at the size and
/// place it had. A place on a screen that is gone is exchanged for one that can
/// be reached.
pub fn bring_up(window: &Window, cx: &App) {
    if let Some(window) = native::handle(window) {
        // Not from here: Windows calls back into the app while it does this.
        cx.foreground_executor().spawn(async move { native::bring_up(window) }).detach();
    }
}

pub fn is_minimized(window: &Window) -> bool {
    native::handle(window).is_some_and(native::is_minimized)
}

/// Whether the window is on screen or in the taskbar, and not in the tray, as
/// Windows sees it. `None` for a test window.
pub fn is_on_screen(window: &Window) -> Option<bool> {
    native::handle(window).map(native::is_visible)
}

/// Whether a dialog of Windows, such as one for choosing a folder, waits above
/// the window. It would stay behind if the window went.
pub fn has_system_dialog(window: &Window) -> bool {
    native::handle(window).is_some_and(native::is_blocked)
}

/// Without a tray no window is ever hidden, and there is nothing to bring back.
#[cfg(not(windows))]
mod native {
    use std::convert::Infallible;

    use gpui_kit::Window;

    pub fn handle(_: &Window) -> Option<Infallible> {
        None
    }
    pub fn hide(never: Infallible) {
        match never {}
    }
    pub fn bring_up(never: Infallible) {
        match never {}
    }
    pub fn is_minimized(never: Infallible) -> bool {
        match never {}
    }
    pub fn is_visible(never: Infallible) -> bool {
        match never {}
    }
    pub fn is_blocked(never: Infallible) -> bool {
        match never {}
    }
}

#[cfg(windows)]
mod native {
    use std::ffi::c_void;

    use gpui_kit::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, IsIconic, IsWindowVisible, IsZoomed, SW_HIDE, SW_MAXIMIZE, SW_RESTORE, SW_SHOW,
        SW_SHOWNORMAL, SetWindowPlacement, ShowWindow, ShowWindowAsync, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
    };
    use windows::core::BOOL;

    /// So much of the title bar has to be on a screen to take hold of it.
    const HOLD: (i32, i32) = (120, 24);

    pub fn handle(window: &Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else { return None };
        Some(HWND(handle.hwnd.get() as *mut c_void))
    }

    // SAFETY, for all below: they are only given our own window, on its thread, and
    // Windows answers calls about one that is gone with an error.

    pub fn hide(window: HWND) {
        // Posted, so that nothing calls back into the app while it is updated.
        let _ = unsafe { ShowWindowAsync(window, SW_HIDE) };
    }

    pub fn is_minimized(window: HWND) -> bool {
        unsafe { IsIconic(window) }.as_bool()
    }

    pub fn is_visible(window: HWND) -> bool {
        unsafe { IsWindowVisible(window) }.as_bool()
    }

    pub fn is_blocked(window: HWND) -> bool {
        !unsafe { IsWindowEnabled(window) }.as_bool()
    }

    pub fn bring_up(window: HWND) {
        let moved = put_within_reach(window);
        unsafe {
            if IsIconic(window).as_bool() {
                // To what it was before it was minimised, perhaps maximised.
                let _ = ShowWindow(window, SW_RESTORE);
            } else if !IsWindowVisible(window).as_bool() {
                let _ = ShowWindow(window, SW_SHOW);
            }
        }
        if let Err(error) = moved {
            tracing::warn!(%error, "the place of the window is not known");
        }
    }

    /// The screens may have changed since the window was seen last.
    fn put_within_reach(window: HWND) -> windows::core::Result<()> {
        let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe { GetWindowPlacement(window, &mut placement) }?;
        let maximized = unsafe { IsZoomed(window) }.as_bool();
        let lost = maximized && unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONULL) }.is_invalid();
        let better = within_reach(placement.rcNormalPosition, &work_areas());
        if better.is_none() && !lost {
            return Ok(());
        }
        placement.rcNormalPosition = better.unwrap_or(placement.rcNormalPosition);
        // Maximised, it takes the screen that its place is on, so it goes there first.
        let to_maximized = maximized || placement.flags.contains(WPF_RESTORETOMAXIMIZED);
        placement.showCmd = SW_SHOWNORMAL.0 as u32;
        unsafe {
            SetWindowPlacement(window, &placement)?;
            if to_maximized {
                let _ = ShowWindow(window, SW_MAXIMIZE);
            }
        }
        Ok(())
    }

    /// What a window can use of each screen.
    fn work_areas() -> Vec<RECT> {
        unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, areas: LPARAM) -> BOOL {
            // SAFETY: the list that `work_areas` passes, which waits for the last call.
            let areas = unsafe { &mut *(areas.0 as *mut Vec<RECT>) };
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            // SAFETY: the structure says its own size.
            if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
                areas.push(info.rcWork);
            }
            true.into()
        }
        let mut areas: Vec<RECT> = Vec::new();
        let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM((&raw mut areas) as isize)) };
        areas
    }

    /// Where a window at `place` has to go, or `None` if it can be reached: moved as
    /// little as it takes, onto the nearest of `areas`, and no larger than that.
    fn within_reach(place: RECT, areas: &[RECT]) -> Option<RECT> {
        // The upper edge of the window, which one takes hold of.
        let bar = RECT { bottom: place.top + HOLD.1, ..place };
        let shared = |area: &RECT| {
            let width = bar.right.min(area.right) - bar.left.max(area.left);
            let height = bar.bottom.min(area.bottom) - bar.top.max(area.top);
            (width >= HOLD.0.min(bar.right - bar.left)) && height >= HOLD.1
        };
        if areas.is_empty() || areas.iter().any(shared) {
            return None;
        }
        let fitted = areas.iter().map(|area| {
            let (width, height) = (
                (place.right - place.left).min(area.right - area.left),
                (place.bottom - place.top).min(area.bottom - area.top),
            );
            let left = place.left.clamp(area.left, area.right - width);
            let top = place.top.clamp(area.top, area.bottom - height);
            RECT { left, top, right: left + width, bottom: top + height }
        });
        fitted.min_by_key(|fitted| {
            let (x, y) = (i64::from(fitted.left - place.left), i64::from(fitted.top - place.top));
            x * x + y * y
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const fn rect(left: i32, top: i32, width: i32, height: i32) -> RECT {
            RECT { left, top, right: left + width, bottom: top + height }
        }

        #[test]
        fn a_window_is_moved_only_if_its_title_bar_is_out_of_reach() {
            let main = rect(0, 0, 1920, 1032);
            let left = rect(-1920, 0, 1920, 1080);
            // On a screen, across two, half out at the side, and with its foot below.
            for place in [rect(100, 100, 1120, 740), rect(-500, 0, 1120, 740), rect(1700, 900, 1120, 740)] {
                assert_eq!(within_reach(place, &[main, left]), None, "{place:?}");
            }
            // The screen at the left is gone.
            assert_eq!(within_reach(rect(-1500, 200, 1120, 740), &[main]), Some(rect(0, 200, 1120, 740)));
            // Above everything, and too large for the screen that is left.
            let small = rect(0, 0, 1280, 680);
            assert_eq!(within_reach(rect(2000, -900, 1600, 900), &[small]), Some(rect(0, 0, 1280, 680)));
            // The nearest of two.
            assert_eq!(within_reach(rect(-4000, 10, 800, 600), &[main, left]), Some(rect(-1920, 10, 800, 600)));
            assert_eq!(within_reach(rect(-4000, 10, 800, 600), &[]), None, "no screen at all");
        }
    }
}
