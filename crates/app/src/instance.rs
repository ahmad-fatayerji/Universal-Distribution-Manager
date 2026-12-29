//! One running app per data folder. A second start hands its file to the first,
//! which comes to the front, and ends. Starts with `--demo` do not take part.
//!
//! What arrives from the other side is untrusted: it is bounded, decoded here,
//! and only ever leads to the same dialogs as a file dropped on the window.

mod windows;

use std::path::{Component, Path, PathBuf, Prefix};
use std::time::{Duration, Instant};

use udm_api::{Error, ErrorKind, Result};

pub use self::windows::PipeInstances;

/// Longer messages are thrown away unread. Far more than a path needs.
pub const MAX_MESSAGE: usize = 32 * 1024;

/// How long a second start tries to reach the first one, which may still be
/// starting or already be closing.
pub const PATIENCE: Duration = Duration::from_secs(4);
const STEP: Duration = Duration::from_millis(50);

const HEADER: &[u8] = b"udm1\0";

/// How instances find each other. The real one is [`PipeInstances`].
pub trait Instances {
    /// Makes this the running instance of `folder`. `None` if there is one.
    fn claim(&self, folder: &Path) -> Result<Option<Box<dyn Listener>>>;
    /// Gives a message to the running instance. Succeeds only if that one says
    /// that it has it. Does not wait for an instance that cannot be reached.
    fn send(&self, folder: &Path, message: &[u8]) -> Result<()>;
}

/// The running instance's end.
pub trait Listener: Send {
    /// Waits for the next message. Its sender is told that it has arrived only if
    /// `is_open` still says so then. `None` when no more can come.
    fn receive(&mut self, is_open: &dyn Fn() -> bool) -> Option<Vec<u8>>;
}

pub enum Startup {
    /// Go on starting. Others that are started now report to this listener. The
    /// claim ends with it.
    First(Box<dyn Listener>),
    /// The running instance has the file; this one can end.
    HandedOver,
    /// Another instance has the folder and does not answer.
    Refused(Error),
}

/// What another start asks for. Whatever it is, the window comes forward.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// It was started without a file.
    Show,
    Open(PathBuf),
    /// It was given something that this app does not open, or that is not there.
    Unknown,
}

/// `quiet` is for a start in the background: it leaves a running instance alone
/// instead of bringing it to the front.
pub fn start(
    instances: &dyn Instances,
    folder: &Path,
    file: Option<&Path>,
    quiet: bool,
    patience: Duration,
) -> Startup {
    let message = encode(file);
    let until = Instant::now() + patience;
    loop {
        match instances.claim(folder) {
            Ok(Some(listener)) => return Startup::First(listener),
            Ok(None) if quiet && file.is_none() => return Startup::HandedOver,
            Ok(None) => {}
            Err(error) => return Startup::Refused(error),
        }
        // Asked for the claim again after a failure: the other one may just have
        // closed, and then this is the only one.
        match instances.send(folder, &message) {
            Ok(()) => return Startup::HandedOver,
            Err(error) if Instant::now() >= until => {
                // That it did not answer can mean that it has closed.
                if let Ok(Some(listener)) = instances.claim(folder) {
                    return Startup::First(listener);
                }
                let detail = format!("another copy of the app is running and did not answer: {error}");
                return Startup::Refused(Error::new(ErrorKind::Busy, detail));
            }
            Err(_) => std::thread::sleep(STEP),
        }
    }
}

/// The next request. Messages that are not ours are skipped.
pub fn next_request(listener: &mut dyn Listener, is_open: &dyn Fn() -> bool) -> Option<Request> {
    loop {
        if let Some(request) = decode(&listener.receive(is_open)?) {
            return Some(request);
        }
    }
}

fn encode(file: Option<&Path>) -> Vec<u8> {
    // A name that is not Unicode arrives changed, is not found and is reported.
    let path = file.map(Path::to_string_lossy).unwrap_or_default();
    [HEADER, path.as_bytes()].concat()
}

fn decode(message: &[u8]) -> Option<Request> {
    if message.len() > MAX_MESSAGE {
        return None;
    }
    let path = std::str::from_utf8(message.strip_prefix(HEADER)?).ok()?;
    Some(match PathBuf::from(path) {
        _ if path.is_empty() => Request::Show,
        path if may_open(&path) => Request::Open(path),
        _ => Request::Unknown,
    })
}

/// Only something that is really there, on a drive or a share, and that is a
/// folder or one of our own kinds of file.
fn may_open(path: &Path) -> bool {
    let on_a_volume = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(..))
    );
    let ours = || {
        let extension = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
        matches!(extension.as_deref(), Some("udmpatch" | "udmaddon" | "udmlist")) && path.is_file()
    };
    path.is_absolute() && on_a_volume && !path.as_os_str().as_encoded_bytes().contains(&0) && (ours() || path.is_dir())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// Instances without pipes: what is sent waits in a queue.
    #[derive(Default)]
    struct Memory {
        claimed: RefCell<Vec<PathBuf>>,
        queue: Arc<Mutex<VecDeque<Vec<u8>>>>,
        /// How many attempts to send fail; after that many the first one is gone.
        closing: Cell<usize>,
        deaf: bool,
    }

    struct Queue(Arc<Mutex<VecDeque<Vec<u8>>>>);

    impl Listener for Queue {
        fn receive(&mut self, _: &dyn Fn() -> bool) -> Option<Vec<u8>> {
            self.0.lock().expect("not poisoned").pop_front()
        }
    }

    impl Instances for Memory {
        fn claim(&self, folder: &Path) -> Result<Option<Box<dyn Listener>>> {
            let mut claimed = self.claimed.borrow_mut();
            if claimed.iter().any(|taken| taken == folder) {
                return Ok(None);
            }
            claimed.push(folder.into());
            Ok(Some(Box::new(Queue(self.queue.clone()))))
        }

        fn send(&self, folder: &Path, message: &[u8]) -> Result<()> {
            if self.deaf {
                return Err(Error::new(ErrorKind::Io, "no answer"));
            }
            if self.closing.get() > 0 {
                self.closing.set(self.closing.get() - 1);
                if self.closing.get() == 0 {
                    self.claimed.borrow_mut().retain(|taken| taken != folder);
                }
                return Err(Error::new(ErrorKind::Io, "closing"));
            }
            self.queue.lock().expect("not poisoned").push_back(message.to_vec());
            Ok(())
        }
    }

    fn start_at(memory: &Memory, folder: &str, file: Option<&Path>) -> Startup {
        start(memory, Path::new(folder), file, false, Duration::from_millis(400))
    }

    fn patch() -> (tempfile::TempDir, PathBuf) {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let file = folder.path().join("Update.UDMPATCH");
        std::fs::write(&file, b"x").expect("written");
        (folder, file)
    }

    #[test]
    fn a_second_start_hands_its_file_to_the_first() {
        let (_folder, file) = patch();
        let memory = Memory::default();
        let Startup::First(mut first) = start_at(&memory, "D:/data", None) else { panic!("the first one goes on") };
        assert!(matches!(start_at(&memory, "D:/data", Some(&file)), Startup::HandedOver));
        assert!(matches!(start_at(&memory, "D:/data", None), Startup::HandedOver));
        assert_eq!(next_request(first.as_mut(), &|| true), Some(Request::Open(file)));
        assert_eq!(next_request(first.as_mut(), &|| true), Some(Request::Show));
        assert_eq!(next_request(first.as_mut(), &|| true), None);
        // Another data folder is another app.
        assert!(matches!(start_at(&memory, "D:/other", None), Startup::First(_)));
    }

    #[test]
    fn a_start_in_the_background_leaves_the_running_one_alone() {
        let memory = Memory::default();
        let Startup::First(mut first) = start_at(&memory, "D:/data", None) else { panic!("the first one goes on") };
        let second = start(&memory, Path::new("D:/data"), None, true, Duration::ZERO);
        assert!(matches!(second, Startup::HandedOver));
        assert_eq!(next_request(first.as_mut(), &|| true), None, "nothing was asked of it");
    }

    #[test]
    fn a_first_one_that_does_not_answer_is_reported() {
        let memory = Memory { deaf: true, ..Memory::default() };
        let _first = start_at(&memory, "D:/data", None);
        let Startup::Refused(error) = start_at(&memory, "D:/data", None) else { panic!("refused") };
        assert_eq!(error.kind(), ErrorKind::Busy);
    }

    #[test]
    fn a_start_while_the_first_one_closes_takes_its_place() {
        let memory = Memory::default();
        let _closing = start_at(&memory, "D:/data", None);
        // After several attempts, and also if it was gone by the last one.
        for (attempts, patience) in [(3, Duration::from_secs(60)), (1, Duration::ZERO)] {
            memory.closing.set(attempts);
            let next = start(&memory, Path::new("D:/data"), None, false, patience);
            assert!(matches!(next, Startup::First(_)), "{attempts}");
        }
    }

    #[test]
    fn only_our_own_existing_files_and_folders_are_opened() {
        let (folder, file) = patch();
        let asked = |path: &Path| decode(&encode(Some(path))).expect("our message");
        assert_eq!(asked(&file), Request::Open(file.clone()));
        assert_eq!(asked(folder.path()), Request::Open(folder.path().to_path_buf()));
        let other = folder.path().join("run.exe");
        std::fs::write(&other, b"x").expect("written");
        for path in [other.as_path(), &folder.path().join("gone.udmpatch"), Path::new("Update.udmpatch")] {
            assert_eq!(asked(path), Request::Unknown, "{path:?}");
        }
        let device = format!(r"\\?\{}", file.display());
        assert_eq!(asked(Path::new(&device)), Request::Unknown);
    }

    #[test]
    fn what_is_not_a_message_is_thrown_away() {
        assert_eq!(decode(b"hello"), None);
        assert_eq!(decode(&[HEADER, &[0xff, 0xfe]].concat()), None);
        assert_eq!(decode(&[HEADER, &vec![b'a'; MAX_MESSAGE]].concat()), None);
    }
}
