//! The few things done with the registry, all below `HKEY_CURRENT_USER`.

use udm_core::{Error, ErrorKind, Result};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyW};
use windows::core::PCWSTR;
use windows_registry::{CURRENT_USER, Value};

/// The name of a key's unnamed value.
pub const DEFAULT: &str = "";

fn failed(action: &str, key: &str, code: i32, error: &dyn std::fmt::Display) -> Error {
    let kind = if code as u32 == 0x8007_0005 { ErrorKind::PermissionDenied } else { ErrorKind::Io };
    Error::new(kind, format!(r"could not {action} HKEY_CURRENT_USER\{key}: {error}"))
}

pub fn exists(key: &str) -> bool {
    CURRENT_USER.open(key).is_ok()
}

pub fn read(key: &str, name: &str) -> Option<Value> {
    CURRENT_USER.open(key).ok()?.get_value(name).ok()
}

pub fn read_text(key: &str, name: &str) -> Option<String> {
    String::try_from(read(key, name)?).ok()
}

pub fn write(key: &str, name: &str, value: &Value) -> Result<()> {
    let opened = CURRENT_USER.create(key).map_err(|e| failed("open", key, e.code().0, &e))?;
    opened.set_value(name, value).map_err(|e| failed("write", key, e.code().0, &e))
}

/// Removing what is not there is fine.
pub fn remove_value(key: &str, name: &str) -> Result<()> {
    if read(key, name).is_none() {
        return Ok(());
    }
    let opened = CURRENT_USER.options().read().write().open(key).map_err(|e| failed("open", key, e.code().0, &e))?;
    opened.remove_value(name).map_err(|e| failed("change", key, e.code().0, &e))
}

/// The key with everything in it.
pub fn remove_tree(key: &str) -> Result<()> {
    if !exists(key) {
        return Ok(());
    }
    CURRENT_USER.remove_tree(key).map_err(|e| failed("remove", key, e.code().0, &e))
}

/// The key, if it has neither values nor keys.
pub fn remove_if_empty(key: &str) -> Result<()> {
    if !is_empty(key) {
        return Ok(());
    }
    let name: Vec<u16> = key.encode_utf16().chain([0]).collect();
    // Not the whole tree: Windows refuses when another program has just put a
    // key of its own into this one.
    // SAFETY: the name is zero-terminated and outlives the call.
    let done = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(name.as_ptr())) };
    match done.ok() {
        Err(error) if is_empty(key) => Err(failed("remove", key, error.code().0, &error)),
        _ => Ok(()),
    }
}

/// Whether the key is there and holds nothing.
fn is_empty(key: &str) -> bool {
    CURRENT_USER.open(key).is_ok_and(|opened| {
        opened.keys().is_ok_and(|mut keys| keys.next().is_none())
            && opened.values().is_ok_and(|mut values| values.next().is_none())
    })
}
