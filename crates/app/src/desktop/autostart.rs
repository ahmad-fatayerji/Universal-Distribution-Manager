//! *Start with Windows*: the entry `UDM` under the `Run` key of this user, which
//! the setup writes too. It is shown and changed only if it starts this very
//! program; one of another copy of UDM is left alone.

use std::cell::Cell;
use std::path::Path;

use udm_api::{Error, ErrorKind, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartState {
    Off,
    On,
    /// Windows starts another copy of UDM.
    Other,
}

/// Where the entry is kept.
pub trait Autostart {
    fn state(&self) -> Result<StartState>;
    fn set(&self, on: bool) -> Result<()>;
}

/// The command line that starts `program` quietly, as the setup writes it.
fn command(program: &Path) -> String {
    format!("\"{}\" --background", program.display())
}

/// What an entry says about `program`.
fn read_entry(entry: Option<&str>, program: &Path) -> StartState {
    let Some(entry) = entry.map(str::trim).filter(|entry| !entry.is_empty()) else { return StartState::Off };
    let started = match entry.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap_or_default(),
        None => entry.strip_suffix("--background").unwrap_or(entry).trim_end(),
    };
    let same = |text: &str| text.replace('/', "\\").to_lowercase();
    match same(started) == same(&program.to_string_lossy()) {
        true => StartState::On,
        false => StartState::Other,
    }
}

/// Kept in memory: for sample data, which changes nothing on this computer.
#[derive(Default)]
pub struct StandInAutostart(Cell<bool>);

impl Autostart for StandInAutostart {
    fn state(&self) -> Result<StartState> {
        Ok(if self.0.get() { StartState::On } else { StartState::Off })
    }

    fn set(&self, on: bool) -> Result<()> {
        self.0.set(on);
        Ok(())
    }
}

#[cfg(windows)]
pub use self::registry::RunEntry;

#[cfg(windows)]
mod registry {
    use std::ffi::c_void;
    use std::path::PathBuf;

    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };
    use windows::core::{HSTRING, PCWSTR, w};

    use super::{Autostart, Error, ErrorKind, Result, StartState, command, read_entry};

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: PCWSTR = w!("UDM");
    /// Longer than any command line that Windows runs from there.
    const LONGEST: usize = 4096;

    pub struct RunEntry {
        key: String,
        program: PathBuf,
    }

    impl RunEntry {
        /// The real entry, for the program that runs.
        pub fn of_this_program() -> Option<Self> {
            Some(Self { key: RUN.into(), program: std::env::current_exe().ok()? })
        }

        fn entry(&self) -> Result<Option<String>> {
            let mut text = vec![0u16; LONGEST];
            let mut bytes = (LONGEST * 2) as u32;
            // SAFETY: the buffer is as long as `bytes` says.
            let read = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(&self.key),
                    NAME,
                    RRF_RT_REG_SZ,
                    None,
                    Some(text.as_mut_ptr().cast::<c_void>()),
                    Some(&mut bytes),
                )
            };
            if read == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            done(read, "reading what Windows starts")?;
            text.truncate(bytes as usize / 2);
            let text = String::from_utf16_lossy(&text);
            Ok(Some(text.trim_end_matches('\0').to_owned()))
        }
    }

    fn done(result: WIN32_ERROR, what: &str) -> Result<()> {
        match result {
            ERROR_SUCCESS => Ok(()),
            error => Err(Error::new(ErrorKind::Io, format!("{what}: Windows error {}", error.0))),
        }
    }

    impl Autostart for RunEntry {
        fn state(&self) -> Result<StartState> {
            Ok(read_entry(self.entry()?.as_deref(), &self.program))
        }

        fn set(&self, on: bool) -> Result<()> {
            // Looked at again: the setup may have written it meanwhile.
            if self.state()? == StartState::Other {
                return Err(Error::new(ErrorKind::NotPossible, "Windows starts another copy of UDM"));
            }
            let key = HSTRING::from(&self.key);
            if !on {
                // SAFETY: removes one value of one key.
                let removed = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &key, NAME) };
                return match removed {
                    ERROR_FILE_NOT_FOUND => Ok(()),
                    removed => done(removed, "taking UDM from what Windows starts"),
                };
            }
            let text: Vec<u16> = command(&self.program).encode_utf16().chain([0]).collect();
            // SAFETY: the text ends with a zero and its length is given in bytes.
            let written = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    &key,
                    NAME,
                    REG_SZ.0,
                    Some(text.as_ptr().cast::<c_void>()),
                    (text.len() * 2) as u32,
                )
            };
            done(written, "adding UDM to what Windows starts")
        }
    }

    #[cfg(test)]
    mod tests {
        use windows::Win32::System::Registry::{RegDeleteKeyW, RegDeleteTreeW};

        use super::*;

        /// A key of its own, never the real one, removed however the test ends.
        struct Key(String);

        impl Drop for Key {
            fn drop(&mut self) {
                let key = HSTRING::from(&self.0);
                // SAFETY: only ever the key of this test, then its parent if empty.
                unsafe {
                    let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &key);
                    let _ = RegDeleteKeyW(HKEY_CURRENT_USER, w!(r"Software\UDM-autostart-tests"));
                }
            }
        }

        #[test]
        fn the_entry_is_written_read_and_removed_and_another_copy_is_left_alone() {
            let nanos = std::time::UNIX_EPOCH.elapsed().expect("a clock").as_nanos();
            let key = Key(format!(r"Software\UDM-autostart-tests\{}-{nanos}", std::process::id()));
            let entry = |program: &str| RunEntry { key: key.0.clone(), program: PathBuf::from(program) };
            let (this, other) = (entry(r"C:\One\udm.exe"), entry(r"C:\Two\udm.exe"));
            assert_eq!(this.state().expect("read"), StartState::Off);
            this.set(false).expect("nothing to remove");
            this.set(true).expect("written");
            assert_eq!(this.state().expect("read"), StartState::On);
            assert_eq!(this.entry().expect("read").as_deref(), Some(r#""C:\One\udm.exe" --background"#));
            assert_eq!(other.state().expect("read"), StartState::Other);
            other.set(false).expect_err("not ours");
            other.set(true).expect_err("not ours");
            assert_eq!(this.state().expect("read"), StartState::On);
            this.set(false).expect("removed");
            assert_eq!(this.state().expect("read"), StartState::Off);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_entry_that_starts_this_program_is_ours() {
        let program = Path::new(r"C:\Apps\UDM\udm.exe");
        for ours in [command(program), r#""c:/apps/udm/UDM.EXE""#.into(), r"C:\Apps\UDM\udm.exe --background".into()] {
            assert_eq!(read_entry(Some(&ours), program), StartState::On, "{ours}");
        }
        for other in [r#""D:\UDM\udm.exe" --background"#, r#""C:\Apps\UDM\udm.exe.bak""#, "notepad"] {
            assert_eq!(read_entry(Some(other), program), StartState::Other, "{other}");
        }
        for none in [None, Some(""), Some("  ")] {
            assert_eq!(read_entry(none, program), StartState::Off);
        }
    }
}
