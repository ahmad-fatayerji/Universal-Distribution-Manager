//! Shell shortcuts (`.lnk`), written and read through the shell's own object.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use udm_core::{Error, ErrorKind, Result};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile,
    STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{Interface, PCWSTR};

/// The shell needs COM on the thread that asks it.
struct Com(bool);

impl Com {
    fn enter() -> Self {
        // Or COM goes down after each shortcut, and with it the program if another
        // thread is making one: the shell of Windows 11 aborts when COM refuses it.
        udm_platform::keep_com();
        // SAFETY: paired with the uninitialisation below when it succeeded; a
        // thread that already uses COM in another way is left as it is.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: initialised by `enter` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn new_link() -> windows::core::Result<IShellLinkW> {
    // SAFETY: a plain in-process COM object.
    unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
}

/// Writes a shortcut to `target`, which starts in the folder of `target`.
pub fn write(link: &Path, target: &Path) -> Result<()> {
    let _com = Com::enter();
    let folder = target.parent().unwrap_or(target);
    let made = || -> windows::core::Result<()> {
        let shortcut = new_link()?;
        // SAFETY: the strings are zero-terminated and outlive the calls.
        unsafe {
            shortcut.SetPath(PCWSTR(wide(target).as_ptr()))?;
            shortcut.SetWorkingDirectory(PCWSTR(wide(folder).as_ptr()))?;
            shortcut.cast::<IPersistFile>()?.Save(PCWSTR(wide(link).as_ptr()), true)
        }
    };
    made().map_err(|error| {
        Error::new(ErrorKind::Io, format!("could not create the shortcut {}: {error}", link.display()))
    })
}

/// What a shortcut points to, if it can be read.
pub fn target(link: &Path) -> Option<PathBuf> {
    if !link.is_file() {
        return None;
    }
    let _com = Com::enter();
    let read = || -> windows::core::Result<PathBuf> {
        let shortcut = new_link()?;
        let mut path = [0u16; 1024];
        // SAFETY: the string is zero-terminated, and the buffer is as long as
        // the slice says.
        unsafe {
            shortcut.cast::<IPersistFile>()?.Load(PCWSTR(wide(link).as_ptr()), STGM_READ)?;
            shortcut.GetPath(&mut path, std::ptr::null_mut(), 0)?;
        }
        let length = path.iter().position(|&unit| unit == 0).unwrap_or(path.len());
        Ok(PathBuf::from(String::from_utf16_lossy(&path[..length])))
    };
    read().ok().filter(|path| !path.as_os_str().is_empty())
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Com::{APTTYPE, APTTYPEQUALIFIER, CoGetApartmentType};

    use super::*;

    /// Another thread may be making a shortcut too.
    #[test]
    fn whoever_has_made_a_shortcut_does_not_take_com_down() {
        let folder = tempfile::tempdir().expect("a folder");
        let (link, to) = (folder.path().join("UDM.lnk"), folder.path().join("udm.exe"));
        std::fs::write(&to, "a program").expect("written");
        write(&link, &to).expect("made");
        // The shell writes a short name in the path (`RUNNER~1`) out.
        assert!(target(&link).is_some_and(|read| crate::entries::same(&read, &to)));
        let (mut kind, mut how) = (APTTYPE::default(), APTTYPEQUALIFIER::default());
        // SAFETY: writes the two values. This thread has left COM again.
        unsafe { CoGetApartmentType(&mut kind, &mut how) }.expect("COM is still up");
    }
}
