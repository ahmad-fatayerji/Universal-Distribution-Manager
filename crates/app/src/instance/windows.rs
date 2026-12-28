//! A named mutex says that an instance runs; a named pipe takes its messages.
//! Both are for the current user only: their security descriptor lets nobody
//! else in, and a sender checks that the pipe belongs to the same user before it
//! says anything.

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::Path;
use std::time::{Duration, Instant};

use udm_api::{Error, ErrorKind, Result};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ,
    GENERIC_WRITE, GetLastError, HANDLE, HLOCAL, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_SHARE_MODE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId, PIPE_READMODE_MESSAGE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT, PeekNamedPipe,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
use windows::core::{PCWSTR, PWSTR};

use super::{Instances, Listener, MAX_MESSAGE};

/// How long a connected side waits for what the other one has to say.
const ANSWER: Duration = Duration::from_secs(3);
const STEP: Duration = Duration::from_millis(10);

pub struct PipeInstances;

fn failed(what: &str, error: windows::core::Error) -> Error {
    Error::new(ErrorKind::Io, format!("{what}: {error}"))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: a handle that was just opened and that nothing else closes.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// The same text for the same folder, in every version of the app.
fn key(folder: &Path) -> String {
    let text = folder.to_string_lossy().replace('/', "\\").to_lowercase();
    // FNV-1a.
    let hash = text
        .trim_end_matches('\\')
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    format!("udm-{hash:016x}")
}

fn pipe_name(folder: &Path) -> Vec<u16> {
    wide(&format!(r"\\.\pipe\{}", key(folder)))
}

fn sid_text(sid: PSID) -> Result<String> {
    let mut text = PWSTR::null();
    // SAFETY: the SID is valid for the call; the text is freed below.
    unsafe {
        ConvertSidToStringSidW(sid, &mut text).map_err(|error| failed("reading a user id", error))?;
        let copy = text.to_string().map_err(|_| Error::new(ErrorKind::Internal, "a user id is not text"));
        LocalFree(Some(HLOCAL(text.0.cast())));
        copy
    }
}

fn current_user() -> Result<String> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo handle of this process; the token is owned at once.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(|error| failed("reading the current user", error))?;
    let token = owned(token);
    // Aligned for TOKEN_USER and larger than any SID with it.
    let mut buffer = [0_u64; 32];
    let mut length = 0;
    // SAFETY: the buffer is as long as said.
    unsafe {
        let size = size_of_val(&buffer) as u32;
        GetTokenInformation(raw(&token), TokenUser, Some(buffer.as_mut_ptr().cast::<c_void>()), size, &mut length)
    }
    .map_err(|error| failed("reading the current user", error))?;
    // SAFETY: filled by the call above; the SID points into the buffer.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_text(user.User.Sid)
}

/// Runs `make` with access rules that let in the current user and nobody else.
fn for_this_user<T>(make: impl FnOnce(&SECURITY_ATTRIBUTES) -> Result<T>) -> Result<T> {
    let user = current_user()?;
    let rules = wide(&format!("O:{user}D:P(A;;GA;;;{user})"));
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the text ends with a zero; the descriptor is freed below.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(rules.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .map_err(|error| failed("preparing access rules", error))?;
    let result = make(&SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    });
    // SAFETY: allocated by the conversion above and used by nobody else.
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    result
}

fn create_pipe(name: &[u16]) -> Result<OwnedHandle> {
    let buffer = MAX_MESSAGE as u32;
    for_this_user(|rules| {
        // SAFETY: name and rules outlive the call.
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                buffer,
                buffer,
                0,
                Some(rules),
            )
        };
        if !pipe.is_invalid() {
            return Ok(owned(pipe));
        }
        let error = windows::core::Error::from_thread();
        // The mutex is only known in this session, the pipe on the whole PC.
        let taken = [ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY].map(|code| code.to_hresult()).contains(&error.code());
        Err(match taken {
            true => Error::new(ErrorKind::Busy, "the app runs in another session of this PC"),
            false => failed("opening the channel for other starts", error),
        })
    })
}

/// Waits until something can be read. `false` when the other end closed or
/// took too long.
fn readable(pipe: &OwnedHandle) -> bool {
    let until = Instant::now() + ANSWER;
    loop {
        let mut waiting = 0;
        // SAFETY: only asks how much there is.
        if unsafe { PeekNamedPipe(raw(pipe), None, 0, None, Some(&mut waiting), None) }.is_err() {
            return false;
        }
        if waiting > 0 {
            return true;
        }
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(STEP);
    }
}

fn read(pipe: &OwnedHandle, buffer: &mut [u8]) -> Option<usize> {
    let mut length = 0;
    // SAFETY: reads at most the length of the buffer. A longer message is an error.
    unsafe { ReadFile(raw(pipe), Some(buffer), Some(&mut length), None) }.ok()?;
    Some(length as usize)
}

fn write(pipe: &OwnedHandle, bytes: &[u8]) -> Result<()> {
    // SAFETY: writes the slice and nothing else.
    unsafe { WriteFile(raw(pipe), Some(bytes), None, None) }.map_err(|error| failed("sending", error))
}

struct PipeListener {
    pipe: OwnedHandle,
    /// Held as long as this instance runs.
    _mutex: OwnedHandle,
}

impl Listener for PipeListener {
    fn receive(&mut self, is_open: &dyn Fn() -> bool) -> Option<Vec<u8>> {
        loop {
            // SAFETY: waits for a sender on our own pipe.
            let connected = unsafe { ConnectNamedPipe(raw(&self.pipe), None) };
            if let Err(error) = connected {
                let code = error.code();
                // A sender that was quicker than us, or one that left again.
                if code != ERROR_PIPE_CONNECTED.to_hresult() && code != ERROR_NO_DATA.to_hresult() {
                    return None;
                }
            }
            let mut buffer = vec![0; MAX_MESSAGE + 1];
            let message = readable(&self.pipe).then(|| read(&self.pipe, &mut buffer)).flatten();
            let open = is_open();
            if open && message.is_some() && write(&self.pipe, &[1]).is_ok() {
                // Returns when the sender has read the answer and closed.
                readable(&self.pipe);
            }
            // SAFETY: our own pipe, made free for the next sender.
            let _ = unsafe { DisconnectNamedPipe(raw(&self.pipe)) };
            if !open {
                return None;
            }
            if let Some(length) = message {
                buffer.truncate(length);
                return Some(buffer);
            }
        }
    }
}

/// The pipe of the running instance. Fails while it is not made yet, or busy with
/// another sender.
fn connect(name: &[u16]) -> Result<OwnedHandle> {
    // SAFETY: the name ends with a zero. The other side may not act as us.
    let pipe = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            None,
        )
    };
    pipe.map(owned).map_err(|error| failed("reaching the running app", error))
}

fn owner(pipe: &OwnedHandle) -> Result<String> {
    let mut sid = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the SID points into the descriptor, which is freed after use.
    unsafe {
        GetSecurityInfo(
            raw(pipe),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut sid),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
        .ok()
        .map_err(|error| failed("checking who runs the other app", error))?;
        let text = sid_text(sid);
        LocalFree(Some(HLOCAL(descriptor.0)));
        text
    }
}

impl Instances for PipeInstances {
    fn claim(&self, folder: &Path) -> Result<Option<Box<dyn Listener>>> {
        let name = wide(&format!(r"Local\{}", key(folder)));
        let (mutex, exists) = for_this_user(|rules| {
            // SAFETY: the name ends with a zero, and nothing is called between it
            // and asking whether the mutex was there before.
            unsafe {
                let mutex = CreateMutexW(Some(rules), false, PCWSTR(name.as_ptr()));
                let exists = GetLastError() == ERROR_ALREADY_EXISTS;
                mutex.map(|mutex| (owned(mutex), exists))
            }
            .map_err(|error| failed("checking for a running app", error))
        })?;
        if exists {
            return Ok(None);
        }
        let pipe = create_pipe(&pipe_name(folder))?;
        Ok(Some(Box::new(PipeListener { pipe, _mutex: mutex })))
    }

    fn send(&self, folder: &Path, message: &[u8]) -> Result<()> {
        let pipe = connect(&pipe_name(folder))?;
        if owner(&pipe)? != current_user()? {
            return Err(Error::new(ErrorKind::PermissionDenied, "the running app belongs to somebody else"));
        }
        let mut server = 0;
        // SAFETY: asks who is at the other end, and lets that process come to
        // the front, which Windows only allows while we have that right.
        unsafe {
            if GetNamedPipeServerProcessId(raw(&pipe), &mut server).is_ok() {
                let _ = AllowSetForegroundWindow(server);
            }
        }
        write(&pipe, message)?;
        let mut answer = [0];
        match readable(&pipe).then(|| read(&pipe, &mut answer)).flatten() {
            Some(1) => Ok(()),
            _ => Err(Error::new(ErrorKind::Io, "no answer from the running app")),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;
    use windows::Win32::Security::{DACL_SECURITY_INFORMATION, OBJECT_SECURITY_INFORMATION};

    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("udm-instance-{name}-{}", std::process::id()))
    }

    /// Sends as a start does: until the other end is ready for it.
    fn send(folder: &Path, message: &[u8]) -> Result<()> {
        let until = Instant::now() + ANSWER;
        loop {
            let sent = PipeInstances.send(folder, message);
            if sent.is_ok() || Instant::now() > until {
                return sent;
            }
            std::thread::sleep(STEP);
        }
    }

    #[test]
    fn a_second_claim_is_refused_and_its_message_arrives() {
        let folder = folder("messages");
        let mut first = PipeInstances.claim(&folder).expect("claimed").expect("nobody else");
        assert!(PipeInstances.claim(&folder).expect("asked").is_none());
        let receiving = std::thread::spawn(move || [first.receive(&|| true), first.receive(&|| true)]);
        send(&folder, b"one").expect("sent");
        send(&folder, b"two").expect("sent");
        let got = receiving.join().expect("received");
        assert_eq!(got, [Some(b"one".to_vec()), Some(b"two".to_vec())]);
        // The claim went with the listener.
        assert!(PipeInstances.claim(&folder).expect("asked").is_some());
    }

    #[test]
    fn an_app_that_closes_takes_nothing_any_more() {
        let folder = folder("closing");
        let mut first = PipeInstances.claim(&folder).expect("claimed").expect("nobody else");
        let open = Arc::new(AtomicBool::new(true));
        let still = open.clone();
        let receiving = std::thread::spawn(move || {
            let got = [(); 2].map(|()| first.receive(&|| still.load(Ordering::Relaxed)));
            (got, first)
        });
        send(&folder, b"one").expect("sent");
        open.store(false, Ordering::Relaxed);
        // The other end may still be putting the first message away.
        std::thread::sleep(STEP * 10);
        assert!(PipeInstances.send(&folder, b"two").is_err(), "the sender has to know that nobody will open it");
        let (got, _first) = receiving.join().expect("received");
        assert_eq!(got, [Some(b"one".to_vec()), None]);
    }

    #[test]
    fn too_long_a_message_is_not_taken() {
        let folder = folder("long");
        let mut first = PipeInstances.claim(&folder).expect("claimed").expect("nobody else");
        let receiving = std::thread::spawn(move || first.receive(&|| true));
        std::thread::sleep(STEP * 5);
        assert!(PipeInstances.send(&folder, &vec![b'a'; MAX_MESSAGE + 100]).is_err());
        send(&folder, b"short").expect("sent");
        assert_eq!(receiving.join().expect("received"), Some(b"short".to_vec()));
    }

    const PARTS: OBJECT_SECURITY_INFORMATION =
        OBJECT_SECURITY_INFORMATION(OWNER_SECURITY_INFORMATION.0 | DACL_SECURITY_INFORMATION.0);

    /// As Windows writes them, which has short names for some users, such as `LA`
    /// for the administrator that comes with it. So only compare two of these.
    fn rules_text(descriptor: PSECURITY_DESCRIPTOR) -> String {
        let mut text = PWSTR::null();
        // SAFETY: the descriptor is valid; the text is freed by the end of the process.
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(descriptor, SDDL_REVISION_1, PARTS, &mut text, None)
                .expect("written out");
            text.to_string().expect("text")
        }
    }

    #[test]
    fn only_this_user_is_let_in() {
        let user = current_user().expect("a user");
        let folder = folder("rules");
        let _mutex = PipeInstances.claim(&folder).expect("claimed").expect("nobody else");
        let pipe = connect(&pipe_name(&folder)).expect("it is there");
        let (mut found, mut wanted) = (PSECURITY_DESCRIPTOR::default(), PSECURITY_DESCRIPTOR::default());
        let only_user = wide(&format!("O:{user}D:P(A;;FA;;;{user})"));
        // SAFETY: the text ends with a zero; both are freed by the end of the process.
        unsafe {
            GetSecurityInfo(raw(&pipe), SE_KERNEL_OBJECT, PARTS, None, None, None, None, Some(&mut found))
                .ok()
                .expect("read");
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(only_user.as_ptr()),
                SDDL_REVISION_1,
                &mut wanted,
                None,
            )
            .expect("understood");
        }
        assert_eq!(rules_text(found), rules_text(wanted));
    }

    #[test]
    fn a_folder_has_one_name_however_it_is_written() {
        assert_eq!(key(Path::new("C:/Data/UDM")), key(Path::new(r"c:\data\udm\")));
        assert_ne!(key(Path::new("C:/Data/UDM")), key(Path::new("C:/Data/UDM2")));
    }
}
