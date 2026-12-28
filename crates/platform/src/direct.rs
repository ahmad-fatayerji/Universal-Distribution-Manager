//! Opening and inspecting files with one system call each. The documented
//! Win32 functions need several per file, which dominates the time spent on
//! folders with many small files.
//!
//! Links are refused by the kernel while it walks the path, so there is no
//! moment at which a folder could be swapped for a junction. Everything here is
//! a shortcut only: `None` means "use the ordinary way", which also gives the
//! precise error.

use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;

use udm_core::RelPath;
use windows::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows::Wdk::Storage::FileSystem::{
    FILE_NON_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT, FILE_SEQUENTIAL_ONLY, FILE_STAT_INFORMATION,
    FILE_SYNCHRONOUS_IO_NONALERT, FileStatInformation, NtOpenFile, NtQueryInformationByName, NtQueryInformationFile,
};
use windows::Win32::Foundation::{HANDLE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, UNICODE_STRING};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE,
};
use windows::Win32::System::IO::IO_STATUS_BLOCK;
use windows::core::PWSTR;

use crate::FileStamp;

/// A folder on a local drive, by the name the kernel knows it by.
#[derive(Debug, Clone)]
pub(crate) struct Direct {
    /// `\??\C:\folder\`
    prefix: Vec<u16>,
    /// The same for everything below, because other drives can only be reached
    /// through a mount point, which is a link.
    volume: u32,
}

impl Direct {
    /// `real` is a path with every link resolved, as `\\?\C:\folder`.
    pub fn new(real: &Path, volume: u32) -> Option<Self> {
        let mut prefix: Vec<u16> = real.as_os_str().encode_wide().collect();
        let local = prefix.starts_with(&[92, 92, 63, 92]) && prefix.get(5..7) == Some(&[58, 92]);
        if !local {
            return None;
        }
        prefix[1] = u16::from(b'?');
        if prefix.last() != Some(&92) {
            prefix.push(92);
        }
        Some(Self { prefix, volume })
    }

    /// Calls `run` with the kernel's description of a file below the folder.
    fn with_name<R>(&self, path: &RelPath, run: impl FnOnce(&OBJECT_ATTRIBUTES) -> R) -> Option<R> {
        let mut name = Vec::with_capacity(self.prefix.len() + path.as_str().len());
        name.extend_from_slice(&self.prefix);
        name.extend(path.as_str().encode_utf16().map(|unit| if unit == u16::from(b'/') { 92 } else { unit }));
        let bytes = u16::try_from(name.len() * 2).ok()?;
        let text = UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: PWSTR(name.as_mut_ptr()) };
        let attributes = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            ObjectName: &text,
            Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
            ..Default::default()
        };
        Some(run(&attributes))
    }

    fn stamp_of(&self, stat: &FILE_STAT_INFORMATION) -> Option<FileStamp> {
        let other = FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_REPARSE_POINT.0;
        (stat.FileAttributes & other == 0).then_some(FileStamp {
            size: stat.EndOfFile as u64,
            modified: stat.LastWriteTime as u64,
            changed: stat.ChangeTime as u64,
            volume: self.volume,
            file_id: stat.FileId as u64,
        })
    }

    /// The stamp of an ordinary file, without opening it.
    pub fn stamp(&self, path: &RelPath) -> Option<FileStamp> {
        let mut stat = FILE_STAT_INFORMATION::default();
        let mut status = IO_STATUS_BLOCK::default();
        let code = self.with_name(path, |name| {
            // SAFETY: `name` and what it points to live through the call, and
            // the buffer is passed with its exact size.
            unsafe {
                NtQueryInformationByName(
                    name,
                    &mut status,
                    (&raw mut stat).cast(),
                    size_of::<FILE_STAT_INFORMATION>() as u32,
                    FileStatInformation,
                )
            }
        })?;
        if code.is_ok() { self.stamp_of(&stat) } else { None }
    }

    /// Opens an ordinary file for reading from start to end. Other programs may
    /// keep it open, change, rename and delete it.
    pub fn open(&self, path: &RelPath) -> Option<(File, FileStamp)> {
        let options =
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SEQUENTIAL_ONLY | FILE_SYNCHRONOUS_IO_NONALERT;
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let mut handle = HANDLE::default();
        let mut status = IO_STATUS_BLOCK::default();
        let code = self.with_name(path, |name| {
            // SAFETY: `name` and what it points to live through the call.
            unsafe { NtOpenFile(&mut handle, FILE_GENERIC_READ.0, name, &mut status, share.0, options.0) }
        })?;
        if code.is_err() {
            return None;
        }
        // SAFETY: the call succeeded, so this is an open handle that nothing
        // else owns.
        let file = unsafe { File::from_raw_handle(handle.0) };
        let stamp = self.stamp_of_open(&file)?;
        Some((file, stamp))
    }

    fn stamp_of_open(&self, file: &File) -> Option<FileStamp> {
        let mut stat = FILE_STAT_INFORMATION::default();
        let mut status = IO_STATUS_BLOCK::default();
        // SAFETY: the handle is open, and the buffer is passed with its size.
        let code = unsafe {
            NtQueryInformationFile(
                HANDLE(file.as_raw_handle()),
                &mut status,
                (&raw mut stat).cast(),
                size_of::<FILE_STAT_INFORMATION>() as u32,
                FileStatInformation,
            )
        };
        if code.is_ok() { self.stamp_of(&stat) } else { None }
    }
}
