use std::ffi::OsString;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use udm_core::{Error, ErrorKind, Result};
use windows::Win32::Foundation::{ERROR_MORE_DATA, HANDLE};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED,
    GetDiskFreeSpaceExW, GetFinalPathNameByHandleW, GetVolumePathNameW, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::Win32::System::RestartManager::{
    CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources, RmStartSession,
};
use windows::core::{PCWSTR, PWSTR};

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Any reparse point: symbolic links, junctions, and cloud placeholders whose
/// content is not actually on this device.
pub fn is_link(metadata: &Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

pub(crate) fn open_no_follow(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path)
}

pub(crate) fn real_path_of_dir(path: &Path) -> io::Result<PathBuf> {
    let dir = OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(path)?;
    if !dir.metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    real_path(&dir)
}

/// Where an open handle really points, with all links resolved.
pub(crate) fn real_path(file: &File) -> io::Result<PathBuf> {
    let handle = HANDLE(file.as_raw_handle());
    let mut buffer = vec![0u16; 512];
    loop {
        // SAFETY: the handle is open for the duration of the call.
        let len = unsafe { GetFinalPathNameByHandleW(handle, &mut buffer, FILE_NAME_NORMALIZED) } as usize;
        match len {
            0 => return Err(io::Error::last_os_error()),
            len if len < buffer.len() => return Ok(OsString::from_wide(&buffer[..len]).into()),
            len => buffer.resize(len + 1, 0),
        }
    }
}

/// Renames over an existing file and returns after the rename is on disk. Both
/// paths must be on one volume; the swap is then a single metadata operation.
pub fn replace_file(from: &Path, to: &Path) -> Result<()> {
    let (source, target) = (wide(from), wide(to));
    // SAFETY: both buffers are NUL-terminated and outlive the call.
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(target.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| Error::io("could not replace", to)(e.into()))
}

pub fn set_read_only(path: &Path, read_only: bool) -> Result<()> {
    let mut permissions = fs::symlink_metadata(path).map_err(Error::io("could not inspect", path))?.permissions();
    if permissions.readonly() != read_only {
        permissions.set_readonly(read_only);
        fs::set_permissions(path, permissions).map_err(Error::io("could not change attributes of", path))?;
    }
    Ok(())
}

/// The closest ancestor that exists, for questions about a folder that is yet
/// to be created.
fn existing(path: &Path) -> &Path {
    path.ancestors().find(|p| p.exists()).unwrap_or(path)
}

fn space(path: &Path) -> Result<(u64, u64)> {
    let name = wide(existing(path));
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: the name is NUL-terminated and the out-pointers are valid.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(name.as_ptr()), Some(&mut free), Some(&mut total), None) }
        .map_err(|e| Error::io("could not read free space of", path)(e.into()))?;
    Ok((free, total))
}

/// Bytes the current user may still write, respecting quotas.
pub fn free_space(path: &Path) -> Result<u64> {
    space(path).map(|(free, _)| free)
}

pub fn volume_size(path: &Path) -> Result<u64> {
    space(path).map(|(_, total)| total)
}

fn volume(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(existing(path)).map_err(Error::io("could not resolve", path))?;
    let name = wide(&absolute);
    let mut buffer = vec![0u16; name.len().max(260)];
    // SAFETY: the name is NUL-terminated and the buffer length is passed along.
    unsafe { GetVolumePathNameW(PCWSTR(name.as_ptr()), &mut buffer) }
        .map_err(|e| Error::io("could not find the drive of", path)(e.into()))?;
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    Ok(OsString::from_wide(&buffer[..end]).to_ascii_lowercase().into())
}

/// Whether a rename between the two locations is possible. Mounted folders are
/// recognised as separate volumes.
pub fn same_volume(a: &Path, b: &Path) -> Result<bool> {
    Ok(volume(a)? == volume(b)?)
}

/// Names of programs that hold any of the files open. Uses the Restart Manager,
/// which only looks; it does not close anything.
pub fn processes_using(paths: &[PathBuf]) -> Result<Vec<String>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let fail = |code: u32| {
        let cause = io::Error::from_raw_os_error(code as i32);
        Error::new(ErrorKind::Io, format!("could not check which programs use the folder: {cause}"))
    };
    let mut session = 0u32;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    // SAFETY: `key` has the documented length, including the terminator.
    let code = unsafe { RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())) };
    if code.0 != 0 {
        return Err(fail(code.0));
    }
    let result = list_users(session, paths).map_err(fail);
    // SAFETY: the session was started above and is ended exactly once.
    let _ = unsafe { RmEndSession(session) };
    result
}

fn list_users(session: u32, paths: &[PathBuf]) -> std::result::Result<Vec<String>, u32> {
    let names: Vec<Vec<u16>> = paths.iter().map(|p| wide(p)).collect();
    let pointers: Vec<PCWSTR> = names.iter().map(|n| PCWSTR(n.as_ptr())).collect();
    // SAFETY: the pointers refer to NUL-terminated strings that outlive the call.
    let code = unsafe { RmRegisterResources(session, Some(&pointers), None, None) };
    if code.0 != 0 {
        return Err(code.0);
    }
    let mut found: Vec<RM_PROCESS_INFO> = Vec::new();
    loop {
        let (mut needed, mut count, mut reasons) = (0u32, found.len() as u32, 0u32);
        let buffer = (!found.is_empty()).then_some(found.as_mut_ptr());
        // SAFETY: `count` is the capacity of `buffer`; the function updates it to
        // the number of entries written.
        let code = unsafe { RmGetList(session, &mut needed, &mut count, buffer, &mut reasons) };
        if code == ERROR_MORE_DATA {
            // Programs can appear between two calls, so leave some room.
            found.resize(needed as usize + 4, RM_PROCESS_INFO::default());
            continue;
        }
        if code.0 != 0 {
            return Err(code.0);
        }
        found.truncate(count as usize);
        break;
    }
    let mut users: Vec<String> = found
        .iter()
        .map(|info| {
            let end = info.strAppName.iter().position(|c| *c == 0).unwrap_or(info.strAppName.len());
            String::from_utf16_lossy(&info.strAppName[..end])
        })
        .collect();
    users.sort();
    users.dedup();
    Ok(users)
}
