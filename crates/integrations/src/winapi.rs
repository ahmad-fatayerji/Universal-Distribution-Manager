//! The few Win32 calls this crate needs, behind safe functions.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::PCWSTR;

/// No real version resource comes near this.
const MAX_VERSION_BLOCK: u32 = 1024 * 1024;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Steam's installation folder as recorded in the registry, most specific first.
pub(crate) fn steam_paths() -> Vec<PathBuf> {
    [
        (HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
    ]
    .into_iter()
    .filter_map(|(hive, key, name)| registry_string(hive, key, name))
    .map(|path| PathBuf::from(path.replace('/', "\\")))
    .filter(|path| path.is_absolute())
    .collect()
}

fn registry_string(hive: HKEY, key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut buffer = [0u16; 1024];
    let mut size = size_of_val(&buffer) as u32;
    // SAFETY: the strings are NUL terminated and `size` is the byte size of
    // `buffer`, which the call never exceeds.
    let status = unsafe {
        RegGetValueW(
            hive,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let units = &buffer[..(size as usize / 2).min(buffer.len())];
    let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    Some(String::from_utf16_lossy(&units[..end])).filter(|s| !s.is_empty())
}

/// What an executable's version resource says.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ExeVersion {
    pub product_name: Option<String>,
    pub product_text: Option<String>,
    pub product: [u16; 4],
    pub file: [u16; 4],
}

/// The version resource of a file, or `None` when it has none.
pub(crate) fn exe_version(path: &Path) -> Option<ExeVersion> {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let path = PCWSTR(path.as_ptr());
    // SAFETY: `path` is NUL terminated and outlives both calls.
    let size = unsafe { GetFileVersionInfoSizeW(path, None) };
    if size == 0 || size > MAX_VERSION_BLOCK {
        return None;
    }
    let mut block = vec![0u8; size as usize];
    // SAFETY: the buffer is exactly `size` bytes long.
    unsafe { GetFileVersionInfoW(path, None, size, block.as_mut_ptr().cast()) }.ok()?;

    let fixed = query(&block, "\\", 1)?;
    if fixed.len() < size_of::<VS_FIXEDFILEINFO>() {
        return None;
    }
    // SAFETY: the slice is long enough; the read does not require alignment.
    let fixed: VS_FIXEDFILEINFO = unsafe { fixed.as_ptr().cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    if fixed.dwSignature != 0xFEEF_04BD {
        return None;
    }
    let parts = |high: u32, low: u32| [(high >> 16) as u16, high as u16, (low >> 16) as u16, low as u16];

    let table = query(&block, "\\VarFileInfo\\Translation", 1)
        .and_then(|t| t.first_chunk::<4>())
        .map(|t| format!("{:04x}{:04x}", u16::from_le_bytes([t[0], t[1]]), u16::from_le_bytes([t[2], t[3]])));
    let text = |name: &str| {
        // Text lengths are reported in UTF-16 units.
        let bytes = query(&block, &format!("\\StringFileInfo\\{}\\{name}", table.as_ref()?), 2)?;
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
        Some(String::from_utf16_lossy(&units[..end]))
    };
    Some(ExeVersion {
        product_name: text("ProductName"),
        product_text: text("ProductVersion"),
        product: parts(fixed.dwProductVersionMS, fixed.dwProductVersionLS),
        file: parts(fixed.dwFileVersionMS, fixed.dwFileVersionLS),
    })
}

/// One entry of a version block, as a slice cut off at the end of the block:
/// some linkers record text lengths that are too long.
fn query<'a>(block: &'a [u8], name: &str, unit: usize) -> Option<&'a [u8]> {
    let name = wide(name);
    let mut pointer = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: `block` was filled by GetFileVersionInfoW, the name is NUL
    // terminated and both out-pointers are valid.
    let found = unsafe { VerQueryValueW(block.as_ptr().cast(), PCWSTR(name.as_ptr()), &mut pointer, &mut len) };
    if !found.as_bool() {
        return None;
    }
    let start = (pointer as usize).checked_sub(block.as_ptr() as usize)?;
    let end = start.saturating_add((len as usize).saturating_mul(unit));
    block.get(start..end.min(block.len()))
}
