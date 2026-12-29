//! What Windows says about how the app should look: the accent colour and
//! whether animations are wanted. Read off the UI thread; [`watch`] tells when
//! the accent changes while the app runs. And what the app says to Windows when
//! that shuts down: [`hold_shutdown`].

use gpui_kit::{Global, Window};

/// Windows' `AccentPalette`: Light3, Light2, Light1, Accent, Dark1, Dark2 and
/// Dark3.
pub type AccentPalette = [[u8; 3]; 7];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct System {
    pub accent: Option<AccentPalette>,
    pub reduce_motion: bool,
}

impl Global for System {}

/// Seven colours of four bytes each; the eighth entry is not part of the ramp.
/// The registry value is data from outside, so anything shorter is no palette.
fn parse_palette(bytes: &[u8]) -> Option<AccentPalette> {
    let mut palette = [[0; 3]; 7];
    let (entries, _) = bytes.get(..28)?.as_chunks::<4>();
    for (color, entry) in palette.iter_mut().zip(entries) {
        color.copy_from_slice(&entry[..3]);
    }
    Some(palette)
}

/// Seven colours as hex, separated by commas, from Light3 to Dark3.
#[cfg(feature = "driver")]
fn palette_of(text: &str) -> Option<AccentPalette> {
    let mut colors = text.split(',').map(|one| u32::from_str_radix(one.trim(), 16).ok());
    let mut palette = [[0; 3]; 7];
    for color in &mut palette {
        let [_, red, green, blue] = colors.next()??.to_be_bytes();
        *color = [red, green, blue];
    }
    Some(palette)
}

#[cfg(windows)]
mod windows_values {
    use std::ffi::c_void;

    use gpui_kit::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, RRF_RT_REG_BINARY, RegCloseKey, RegGetValueW,
        RegNotifyChangeKeyValue, RegOpenKeyExW,
    };
    use windows::Win32::System::Shutdown::ShutdownBlockReasonCreate;
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    use windows::core::{BOOL, HSTRING, w};

    const KEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent");

    pub fn palette() -> Option<super::AccentPalette> {
        let mut bytes = [0u8; 64];
        let mut length = bytes.len() as u32;
        // SAFETY: the buffer is as long as `length` says.
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                KEY,
                w!("AccentPalette"),
                RRF_RT_REG_BINARY,
                None,
                Some(bytes.as_mut_ptr().cast::<c_void>()),
                Some(&mut length),
            )
        };
        read.is_ok().then(|| super::parse_palette(bytes.get(..length as usize)?)).flatten()
    }

    pub fn animations() -> bool {
        let mut enabled = BOOL(1);
        // SAFETY: this query writes one BOOL.
        let asked = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&raw mut enabled).cast::<c_void>()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        asked.is_err() || enabled.as_bool()
    }

    pub fn hold_shutdown(window: &Window, reason: &str) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
        // SAFETY: the window is alive while it is borrowed, and this is the thread
        // that made it. The text is copied.
        let held = unsafe { ShutdownBlockReasonCreate(HWND(handle.hwnd.get() as *mut c_void), &HSTRING::from(reason)) };
        if let Err(error) = held {
            tracing::warn!(%error, "Windows may not wait for the tasks to stop");
        }
    }

    /// Blocks until the key changes, again and again, for as long as `changed`
    /// wants to hear of it.
    pub fn watch(mut changed: impl FnMut() -> bool) {
        let mut key = HKEY::default();
        // SAFETY: `key` receives the opened key, which is closed below.
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, KEY, None, KEY_NOTIFY, &mut key) }.is_err() {
            return;
        }
        loop {
            // SAFETY: a synchronous wait on an open key, without an event.
            let waited = unsafe { RegNotifyChangeKeyValue(key, false, REG_NOTIFY_CHANGE_LAST_SET, None, false) };
            if waited.is_err() || !changed() {
                break;
            }
        }
        // SAFETY: opened above and not used again.
        let _ = unsafe { RegCloseKey(key) };
    }
}

/// Call off the UI thread.
pub fn read() -> System {
    #[cfg(windows)]
    {
        let accent = windows_values::palette();
        // Pictures with other colours than those of this computer.
        #[cfg(feature = "driver")]
        let accent = std::env::var("UDM_ACCENT").ok().and_then(|text| palette_of(&text)).or(accent);
        System { accent, reduce_motion: !windows_values::animations() }
    }
    #[cfg(not(windows))]
    {
        System::default()
    }
}

/// Asks Windows, which is shutting down, to wait for this program: it ends one
/// that takes longer than a few seconds, unless that has given a reason. Windows
/// shows it with the choice to shut down anyway. Holds as long as the window.
pub fn hold_shutdown(window: &Window, reason: &str) {
    #[cfg(windows)]
    windows_values::hold_shutdown(window, reason);
    #[cfg(not(windows))]
    let _ = (window, reason);
}

/// Calls `changed` on a thread of its own whenever the accent may have changed,
/// until it returns `false`.
pub fn watch(changed: impl FnMut() -> bool + Send + 'static) {
    #[cfg(windows)]
    std::thread::spawn(move || windows_values::watch(changed));
    #[cfg(not(windows))]
    drop(changed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_palette_needs_all_seven_colours() {
        let mut bytes = [7u8; 32];
        bytes[12..16].copy_from_slice(&[0xe8, 0x11, 0x23, 0]);
        assert_eq!(parse_palette(&bytes).expect("a palette")[3], [0xe8, 0x11, 0x23]);
        assert_eq!(parse_palette(&bytes[..20]), None);
        assert_eq!(parse_palette(&[]), None);
    }
}
