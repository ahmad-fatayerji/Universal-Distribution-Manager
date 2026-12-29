//! Shell shortcuts (`.lnk`), written and read through the shell's own object.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use udm_core::{Error, ErrorKind, Result};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile,
    STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{Interface, PCWSTR};

/// One at a time: where many threads make shortcuts at the same moment, the
/// shell of Windows 11 fails inside `SetPath` and takes the program with it.
static SHELL: Mutex<()> = Mutex::new(());

/// The shell needs COM on the thread that asks it.
struct Com {
    entered: bool,
    _turn: MutexGuard<'static, ()>,
}

impl Com {
    fn enter() -> Self {
        // It guards no data that a panic could leave half done.
        let turn = SHELL.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: paired with the uninitialisation below when it succeeded; a
        // thread that already uses COM in another way is left as it is.
        let entered = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        Self { entered, _turn: turn }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.entered {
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
