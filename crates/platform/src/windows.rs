use std::ffi::OsString;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use udm_core::{Error, ErrorKind, Result};
use windows::Wdk::Storage::FileSystem::NtFlushBuffersFileEx;
use windows::Win32::Foundation::{ERROR_MORE_DATA, FILETIME, HANDLE, SYSTEMTIME};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FileBasicInfo, GetDiskFreeSpaceExW, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetFinalPathNameByHandleW, GetVolumeInformationW, GetVolumePathNameW,
    MOVE_FILE_FLAGS, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::Win32::System::IO::{DeviceIoControl, IO_STATUS_BLOCK};
use windows::Win32::System::Ioctl::{
    DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
    StorageDeviceSeekPenaltyProperty,
};
use windows::Win32::System::RestartManager::{
    CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources, RmStartSession,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END,
    THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTimeEx};
use windows::core::{PCWSTR, PWSTR};

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// [`wide`] for calls that only accept paths beyond the classic limit of 260
/// characters in their verbatim form.
fn wide_long(path: &Path) -> Vec<u16> {
    const LONG: usize = 240;
    let verbatim = |absolute: PathBuf| -> Option<PathBuf> {
        let text = absolute.to_str()?;
        Some(match text.strip_prefix(r"\\") {
            Some(rest) if rest.starts_with(['?', '.']) => return None,
            Some(share) => format!(r"\\?\UNC\{share}").into(),
            None => format!(r"\\?\{text}").into(),
        })
    };
    let long = path.as_os_str().len() >= LONG;
    match long.then(|| std::path::absolute(path).ok().and_then(verbatim)).flatten() {
        Some(path) => wide(&path),
        None => wide(path),
    }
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

/// Identifies the drive in the same way as [`FileStamp::volume`].
pub(crate) fn volume_serial(dir: &Path) -> io::Result<u32> {
    let dir = OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(dir)?;
    file_stamp(&dir).map(|stamp| stamp.volume)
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

/// What identifies one state of one file, read from an open handle. Times are
/// 100 ns ticks since 1601. Unlike the modification time, `changed` cannot be
/// put back by ordinary programs, so it exposes edits that restore the former.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileStamp {
    pub size: u64,
    pub modified: u64,
    pub changed: u64,
    pub volume: u32,
    pub file_id: u64,
}

impl FileStamp {
    /// Waits, for at most 20 ms, until every later write is certain to give the
    /// file another stamp. The clock of file times moves in steps, on NTFS of up
    /// to 16 ms, and a write in the same step as the last change leaves the
    /// times as they are. Content that is read after this belongs to this stamp
    /// for as long as the file has it. Not enough for file systems with coarser
    /// times, such as FAT.
    pub fn let_clock_pass(&self) {
        const STEP: Duration = Duration::from_millis(20);
        const TICKS_BEFORE_1970: u64 = 116_444_736_000_000_000;
        let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let now = TICKS_BEFORE_1970 + (since_1970.as_nanos() / 100) as u64;
        // A time in the future comes from another clock and says nothing.
        if let Some(age) = now.checked_sub(self.changed) {
            std::thread::sleep(STEP.saturating_sub(Duration::from_micros(age / 10)));
        }
    }
}

pub fn file_stamp(file: &File) -> io::Result<FileStamp> {
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let mut basic = FILE_BASIC_INFO::default();
    // SAFETY: the handle is open and the out-pointer is valid for the call.
    unsafe { GetFileInformationByHandle(handle, &mut info) }?;
    // SAFETY: the buffer is a FILE_BASIC_INFO and its exact size is passed.
    unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    }?;
    let join = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    Ok(FileStamp {
        size: join(info.nFileSizeHigh, info.nFileSizeLow),
        modified: basic.LastWriteTime as u64,
        changed: basic.ChangeTime as u64,
        volume: info.dwVolumeSerialNumber,
        file_id: join(info.nFileIndexHigh, info.nFileIndexLow),
    })
}

/// Renames over an existing file and returns after the rename is on disk. Both
/// paths must be on one volume; the swap is then a single metadata operation.
pub fn replace_file(from: &Path, to: &Path) -> Result<()> {
    move_file(from, to, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH).map_err(Error::io("could not replace", to))
}

/// Renames a file or folder within one volume, and fails with
/// [`io::ErrorKind::AlreadyExists`] rather than replace anything at `to`; the
/// file system decides that, so nothing can appear there in between. Changing
/// only the case of a name works. With `durable` it returns after the rename is
/// on disk; otherwise see [`keeps_order`].
pub fn move_new(from: &Path, to: &Path, durable: bool) -> io::Result<()> {
    move_file(from, to, if durable { MOVEFILE_WRITE_THROUGH } else { MOVE_FILE_FLAGS(0) })
}

fn move_file(from: &Path, to: &Path, flags: MOVE_FILE_FLAGS) -> io::Result<()> {
    let (source, target) = (wide_long(from), wide_long(to));
    // SAFETY: both buffers are NUL-terminated and outlive the call.
    unsafe { MoveFileExW(PCWSTR(source.as_ptr()), PCWSTR(target.as_ptr()), flags) }.map_err(io::Error::from)
}

/// Whether the file system holding `path` logs its metadata in one sequence:
/// renames, new files and folder changes then reach the disk in the order they
/// were made, and flushing a file that was just written makes every earlier
/// change durable. (Flushing an empty file does not: its log is then not
/// written.) Only claimed where it is known, which is NTFS.
pub fn keeps_order(path: &Path) -> bool {
    let Ok(volume) = volume(path) else { return false };
    let root = wide(&volume);
    let mut name = [0u16; 16];
    // SAFETY: the root is NUL-terminated and the buffer length is passed along.
    let known = unsafe { GetVolumeInformationW(PCWSTR(root.as_ptr()), None, None, None, None, Some(&mut name)) };
    known.is_ok() && String::from_utf16_lossy(&name).trim_end_matches('\0') == "NTFS"
}

/// Moves everything buffered for `file` to the drive, content and metadata, but
/// does not wait for the drive to empty its own cache. A later [`super::sync`]
/// of another file written on the drive does that for all of them at once, so
/// many small files need one slow flush instead of one each. The exception is a
/// file below about 1 KiB, whose content NTFS keeps in its own tables: writing
/// that out flushes the log every time, unless the file was longer at first.
pub fn write_out(file: &File) -> io::Result<()> {
    /// `FLUSH_FLAGS_NO_SYNC` of the Windows Driver Kit.
    const NO_SYNC: u32 = 2;
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: the handle is open, and the call completes before it returns
    // because the file was not opened for overlapped I/O.
    let code = unsafe { NtFlushBuffersFileEx(HANDLE(file.as_raw_handle()), NO_SYNC, std::ptr::null(), 0, &mut status) };
    // Some file systems do not offer this. The full flush covers them, and
    // reports real failures in familiar terms.
    if code.is_ok() { Ok(()) } else { file.sync_all() }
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
    let name = wide_long(existing(path));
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
    let name = wide_long(&absolute);
    let mut buffer = vec![0u16; name.len().max(260)];
    // SAFETY: the name is NUL-terminated and the buffer length is passed along.
    unsafe { GetVolumePathNameW(PCWSTR(name.as_ptr()), &mut buffer) }
        .map_err(|e| Error::io("could not find the drive of", path)(e.into()))?;
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    let found = OsString::from_wide(&buffer[..end]).to_ascii_lowercase();
    // The answer to a verbatim question is verbatim.
    Ok(
        match found
            .to_str()
            .and_then(|text| text.strip_prefix(r"\\?\"))
            .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
        {
            Some(drive) => drive.into(),
            None => found.into(),
        },
    )
}

/// Whether a rename between the two locations is possible. Mounted folders are
/// recognised as separate volumes.
pub fn same_volume(a: &Path, b: &Path) -> Result<bool> {
    Ok(volume(a)? == volume(b)?)
}

/// Whether the drive holding `path` is slow to move between files (a hard
/// disk), so that callers can avoid reading many files at once. `None` when the
/// drive cannot say, as for network shares.
pub fn seek_penalty(path: &Path) -> Option<bool> {
    let real = fs::canonicalize(existing(path)).ok()?;
    let real = real.to_str()?.strip_prefix(r"\\?\").map(PathBuf::from)?;
    let volume = volume(&real).ok()?;
    let drive = volume.to_str()?.strip_suffix('\\').filter(|d| d.len() == 2 && d.ends_with(':'))?;
    // Access 0 is enough for the query and needs no administrator rights.
    let device = OpenOptions::new().access_mode(0).open(format!(r"\\.\{drive}")).ok()?;
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let mut answer = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut returned = 0u32;
    // SAFETY: the handle is open, and both buffers are passed with their sizes.
    unsafe {
        DeviceIoControl(
            HANDLE(device.as_raw_handle()),
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const query).cast()),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some((&raw mut answer).cast()),
            size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
            Some(&mut returned),
            None,
        )
    }
    .ok()?;
    (returned as usize >= size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>()).then_some(answer.IncursSeekPenalty != 0)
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

/// Seconds to add to `unix` for the local time of day at that moment, with the
/// daylight saving rules that applied then. Zero if Windows does not know.
pub fn local_offset_seconds(unix: i64) -> i32 {
    const TICKS: i64 = 10_000_000;
    const EPOCH: i64 = 11_644_473_600;
    let offset = || -> Option<i64> {
        let ticks = u64::try_from(unix.checked_add(EPOCH)?.checked_mul(TICKS)?).ok()?;
        let time = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
        let (mut utc, mut local, mut shifted) = (SYSTEMTIME::default(), SYSTEMTIME::default(), FILETIME::default());
        // SAFETY: plain structures that outlive the calls.
        unsafe {
            FileTimeToSystemTime(&time, &mut utc).ok()?;
            SystemTimeToTzSpecificLocalTimeEx(None, &utc, &mut local).ok()?;
            SystemTimeToFileTime(&local, &mut shifted).ok()?;
        }
        let shifted = (u64::from(shifted.dwHighDateTime) << 32 | u64::from(shifted.dwLowDateTime)) as i64;
        Some(shifted / TICKS - EPOCH - unix)
    };
    offset().and_then(|seconds| i32::try_from(seconds).ok()).unwrap_or(0)
}

/// From now on the calling thread leaves the processor to others first.
pub fn lower_priority() {
    // SAFETY: the pseudo handle of the calling thread needs no closing. If it
    // fails, the work is done with the usual priority.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

/// Lets everybody else use the disk, the processor and the memory first while
/// the calling thread does `read`. Hold no lock that others wait for: on a busy
/// computer this can take long.
pub fn in_background<T>(read: impl FnOnce() -> T) -> T {
    struct Back;
    impl Drop for Back {
        fn drop(&mut self) {
            // SAFETY: as above. It fails only if the thread is not in this mode.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
        }
    }
    // SAFETY: as above. It fails if the thread is in this mode already, which
    // whoever began it ends.
    let begun = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }.is_ok();
    let _back = begun.then(|| Back);
    read()
}
