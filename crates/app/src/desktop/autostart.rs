//! *Start with Windows*: the entry `UDM` under the `Run` key of this user, which
//! the setup writes too. It is shown and changed only if it starts this very
//! program; one of another copy of UDM is left alone.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use udm_api::{Error, ErrorKind, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartState {
    /// Windows does not start UDM: there is no entry, its program is gone, or it
    /// was turned off in the Task Manager.
    Off,
    On,
    /// Windows starts another copy of UDM.
    Other,
}

/// Where the entry is kept. Call it off the UI thread: the program it names may
/// be on a drive that takes its time.
pub trait Autostart: Send + Sync {
    fn state(&self) -> Result<StartState>;
    fn set(&self, on: bool) -> Result<()>;
}

/// The command line that starts `program` quietly, as the setup writes it.
fn command(program: &str) -> String {
    format!("\"{program}\" --background")
}

/// The program that an entry starts.
fn program_of(entry: &str) -> &str {
    let entry = entry.trim();
    match entry.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap_or_default(),
        None => entry.strip_suffix("--background").unwrap_or(entry).trim_end(),
    }
}

/// Whether both name one file, which may have a short name or a link on its way.
fn is_same(one: &str, other: &str) -> bool {
    let plain = |text: &str| text.replace('/', "\\").to_lowercase();
    let real = |text: &str| Path::new(text).canonicalize().ok();
    plain(one) == plain(other) || real(one).is_some_and(|one| Some(one) == real(other))
}

/// What an entry says about `program`.
fn read_entry(entry: Option<&str>, program: &str) -> StartState {
    match entry.map(program_of) {
        Some(started) if is_same(started, program) => StartState::On,
        // A copy that was deleted starts nothing, and must not lock the switch.
        Some(started) if Path::new(started).is_file() => StartState::Other,
        _ => StartState::Off,
    }
}

/// Kept in memory: for sample data, which changes nothing on this computer.
#[derive(Default)]
pub struct StandInAutostart(AtomicBool);

impl Autostart for StandInAutostart {
    fn state(&self) -> Result<StartState> {
        Ok(if self.0.load(Ordering::Relaxed) { StartState::On } else { StartState::Off })
    }

    fn set(&self, on: bool) -> Result<()> {
        self.0.store(on, Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(windows)]
pub use self::registry::RunEntry;

#[cfg(windows)]
mod registry {
    use std::ffi::c_void;

    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_ROUTINE_FLAGS, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW,
        RegGetValueW, RegSetKeyValueW,
    };
    use windows::core::{HSTRING, PCWSTR, w};

    use super::{Autostart, Error, ErrorKind, Result, StartState, command, read_entry};

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// What the user turned off in the Task Manager or in Windows' settings, which
    /// leave the entry itself.
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const NAME: PCWSTR = w!("UDM");
    /// The longest command line that Windows runs from there.
    const LONGEST: usize = 260;

    pub struct RunEntry {
        run: String,
        approved: String,
        program: String,
    }

    impl RunEntry {
        /// The real entry, for the program that runs. `None` where Windows could not
        /// start it from there.
        pub fn of_this_program() -> Option<Self> {
            let program = std::env::current_exe().ok()?.to_str()?.to_owned();
            let fits = command(&program).encode_utf16().count() < LONGEST;
            fits.then(|| Self { run: RUN.into(), approved: APPROVED.into(), program })
        }

        fn entry(&self) -> Result<Option<String>> {
            // Longer than any of ours: that of another program with this name.
            let mut text = [0u8; 8192];
            let Some(length) = read(&self.run, RRF_RT_REG_SZ, &mut text)? else { return Ok(None) };
            let (units, _) = text[..length].as_chunks::<2>();
            let units: Vec<u16> = units.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
            Ok(Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned()))
        }

        /// Windows notes an odd number for an entry that it leaves out.
        fn is_turned_off(&self) -> bool {
            let mut note = [0u8; 64];
            matches!(read(&self.approved, RRF_RT_REG_BINARY, &mut note), Ok(Some(1..)) if note[0] % 2 == 1)
        }
    }

    /// Reads our value of `key`, and how many bytes it has. `None` if there is none.
    fn read(key: &str, kind: REG_ROUTINE_FLAGS, into: &mut [u8]) -> Result<Option<usize>> {
        let mut length = into.len() as u32;
        // SAFETY: the buffer is as long as `length` says.
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                NAME,
                kind,
                None,
                Some(into.as_mut_ptr().cast::<c_void>()),
                Some(&mut length),
            )
        };
        if read == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        done(read, "reading what Windows starts")?;
        Ok(Some((length as usize).min(into.len())))
    }

    fn remove(key: &str, what: &str) -> Result<()> {
        // SAFETY: removes one value of one key.
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), NAME) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            removed => done(removed, what),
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
            Ok(match read_entry(self.entry()?.as_deref(), &self.program) {
                StartState::On if self.is_turned_off() => StartState::Off,
                state => state,
            })
        }

        fn set(&self, on: bool) -> Result<()> {
            // Looked at again: the setup may have written it meanwhile.
            if self.state()? == StartState::Other {
                return Err(Error::new(ErrorKind::NotPossible, "Windows starts another copy of UDM"));
            }
            if !on {
                return remove(&self.run, "taking UDM from what Windows starts");
            }
            let text: Vec<u16> = command(&self.program).encode_utf16().chain([0]).collect();
            // SAFETY: the text ends with a zero and its length is given in bytes.
            let written = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(&self.run),
                    NAME,
                    REG_SZ.0,
                    Some(text.as_ptr().cast::<c_void>()),
                    (text.len() * 2) as u32,
                )
            };
            done(written, "adding UDM to what Windows starts")?;
            // Otherwise the switch would say on and Windows still not start it.
            match self.is_turned_off() {
                true => remove(&self.approved, "letting Windows start UDM again"),
                false => Ok(()),
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use windows::Win32::System::Registry::{REG_BINARY, RegDeleteTreeW};

        use super::*;

        /// A key of its own, never the real one, removed however the test ends. It has no
        /// parent in common with other tests: one that is empty for a moment would be
        /// removed by one test while another writes below it.
        struct Key(String);

        impl Key {
            fn new(test: &str) -> Self {
                let nanos = std::time::UNIX_EPOCH.elapsed().expect("a clock").as_nanos();
                Self(format!(r"Software\UDM-autostart-test-{test}-{}-{nanos}", std::process::id()))
            }

            fn entry(&self, program: &std::path::Path) -> RunEntry {
                let (run, approved) = (format!(r"{}\Run", self.0), format!(r"{}\Approved", self.0));
                RunEntry { run, approved, program: program.to_str().expect("a plain path").into() }
            }

            /// What the Task Manager notes.
            fn note(&self, first: u8) {
                let mut note = [0u8; 12];
                note[0] = first;
                let key = HSTRING::from(format!(r"{}\Approved", self.0));
                let data = Some(note.as_ptr().cast::<c_void>());
                // SAFETY: twelve bytes under the key of this test.
                let written = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &key, NAME, REG_BINARY.0, data, 12) };
                assert_eq!(written, ERROR_SUCCESS);
            }
        }

        impl Drop for Key {
            fn drop(&mut self) {
                let key = HSTRING::from(&self.0);
                // SAFETY: only ever the key of this test.
                let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &key) };
            }
        }

        fn copies() -> (tempfile::TempDir, [std::path::PathBuf; 2]) {
            let folder = tempfile::tempdir().expect("a temporary folder");
            let programs = ["one", "two"].map(|name| {
                let program = folder.path().join(name).join("udm.exe");
                std::fs::create_dir(program.parent().expect("a folder")).expect("made");
                std::fs::write(&program, b"x").expect("written");
                program
            });
            (folder, programs)
        }

        #[test]
        fn the_entry_is_written_read_and_removed_and_another_copy_is_left_alone() {
            let (_folder, [one, two]) = copies();
            let key = Key::new("entry");
            let (this, other) = (key.entry(&one), key.entry(&two));
            assert_eq!(this.state().expect("read"), StartState::Off);
            this.set(false).expect("nothing to remove");
            this.set(true).expect("written");
            assert_eq!(this.state().expect("read"), StartState::On);
            let written = format!("\"{}\" --background", one.display());
            assert_eq!(this.entry().expect("read"), Some(written));
            assert_eq!(other.state().expect("read"), StartState::Other);
            other.set(false).expect_err("not ours");
            other.set(true).expect_err("not ours");
            assert_eq!(this.state().expect("read"), StartState::On);
            // Deleted without its setup, the first copy keeps the second from nothing.
            std::fs::remove_file(&one).expect("removed");
            assert_eq!(other.state().expect("read"), StartState::Off);
            other.set(true).expect("free to take");
            assert_eq!(other.state().expect("read"), StartState::On);
            other.set(false).expect("removed");
            assert_eq!(other.entry().expect("read"), None);
        }

        #[test]
        fn what_the_task_manager_turned_off_is_off_until_it_is_turned_on_here() {
            let (_folder, [program, _]) = copies();
            let key = Key::new("note");
            let entry = key.entry(&program);
            entry.set(true).expect("written");
            for (note, state) in [(2, StartState::On), (3, StartState::Off), (6, StartState::On), (7, StartState::Off)]
            {
                key.note(note);
                assert_eq!(entry.state().expect("read"), state, "{note}");
            }
            entry.set(true).expect("written");
            assert_eq!(entry.state().expect("read"), StartState::On);
            assert!(!entry.is_turned_off());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_entry_that_starts_this_program_is_ours() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let path = |name: &str| folder.path().join(name).to_str().expect("a plain path").to_owned();
        let (program, other) = (path("udm.exe"), path("other.exe"));
        for file in [&program, &other] {
            std::fs::write(file, b"x").expect("written");
        }
        let round = path("in").replace("in", r"in\..\udm.exe");
        std::fs::create_dir(folder.path().join("in")).expect("made");
        for ours in [
            command(&program),
            format!("\"{}\"", program.replace('\\', "/").to_uppercase()),
            format!("{program} --background"),
            command(&round),
        ] {
            assert_eq!(read_entry(Some(&ours), &program), StartState::On, "{ours}");
        }
        assert_eq!(read_entry(Some(&command(&other)), &program), StartState::Other);
        for none in [None, Some(""), Some("  "), Some("\"\""), Some(r#""C:\gone\udm.exe" --background"#)] {
            assert_eq!(read_entry(none, &program), StartState::Off, "{none:?}");
        }
    }
}
