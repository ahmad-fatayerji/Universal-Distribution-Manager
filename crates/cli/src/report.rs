//! What a command prints and how it ends.

use std::io::{self, Write};

use serde_json::{Value, json};
use udm_api::{Failure, explain};
use udm_core::ErrorKind;

/// Exit codes. Stable: scripts rely on them. 2 is clap's for wrong usage.
pub mod exit {
    pub const DONE: u8 = 0;
    pub const FAILED: u8 = 1;
    pub const NOT_FOUND: u8 = 3;
    pub const BUSY: u8 = 4;
    pub const UNCONFIRMED: u8 = 5;
    pub const REFUSED: u8 = 6;
    pub const CANCELLED: u8 = 7;
    pub const RECOVERY: u8 = 8;
    pub const DIFFERENT: u8 = 9;
}

fn code(kind: ErrorKind) -> u8 {
    match kind {
        ErrorKind::NotFound => exit::NOT_FOUND,
        ErrorKind::Busy => exit::BUSY,
        ErrorKind::Cancelled => exit::CANCELLED,
        ErrorKind::RecoveryRequired => exit::RECOVERY,
        ErrorKind::NotPossible
        | ErrorKind::Conflict
        | ErrorKind::IncompatibleBase
        | ErrorKind::ProtectedComponent
        | ErrorKind::InsufficientSpace => exit::REFUSED,
        _ => exit::FAILED,
    }
}

/// Writes a line. Whoever reads it may have seen enough and gone, as with
/// `| head`: that is no failure, and no reason to stop halfway.
pub fn write_line(mut to: impl Write, text: &str) -> io::Result<()> {
    match writeln!(to, "{text}").and_then(|()| to.flush()) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

/// For notices. A message that cannot be shown must not stop the work.
pub fn tell(text: &str) {
    let _ = write_line(io::stderr().lock(), text);
}

/// The result of a command: words for people and the same for scripts.
pub struct Report {
    pub text: String,
    pub json: Value,
    pub code: u8,
}

impl Report {
    pub fn new(text: impl Into<String>, json: Value) -> Self {
        Self { text: text.into(), json, code: exit::DONE }
    }

    /// For commands with nothing to tell but that they worked.
    pub fn done(text: impl Into<String>) -> Self {
        Self::new(text, json!({ "done": true }))
    }

    pub fn with_code(mut self, code: u8) -> Self {
        self.code = code;
        self
    }

    pub fn print(&self, json: bool) -> u8 {
        let text = if json { format!("{:#}", self.json) } else { self.text.trim_end().to_owned() };
        match write_line(io::stdout().lock(), &text) {
            Ok(()) => self.code,
            // As when the drive it is written to is full.
            Err(error) => {
                tell(&format!("error: the result could not be written: {error}"));
                exit::FAILED
            }
        }
    }
}

/// Why a command could not do its work.
pub enum Failed {
    Error(udm_core::Error),
    Job(Failure),
    AppOpen,
    Cancelled,
}

impl From<udm_core::Error> for Failed {
    fn from(error: udm_core::Error) -> Self {
        Self::Error(error)
    }
}

impl Failed {
    fn failure(self) -> Failure {
        match self {
            Self::Error(error) => explain::failure(&error),
            Self::Job(failure) => failure,
            Self::AppOpen => Failure {
                kind: ErrorKind::Busy,
                title: "UDM is open".into(),
                advice: "Close the app, or wait for another command to end, and try again. \
                         With --data you can use another data folder."
                    .into(),
                detail: "the app's data is in use".into(),
                can_retry: true,
            },
            Self::Cancelled => explain::failure(&udm_core::Error::Cancelled),
        }
    }

    /// To stderr, so that stdout holds results only.
    pub fn print(self, json: bool) -> u8 {
        let failure = self.failure();
        let code = code(failure.kind);
        if json {
            let error = json!({
                "kind": format!("{:?}", failure.kind),
                "title": failure.title,
                "advice": failure.advice,
                "detail": failure.detail,
            });
            tell(&json!({ "error": error }).to_string());
        } else {
            tell(&format!("error: {}. {}\n  {}", failure.title, failure.advice, failure.detail));
        }
        code
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Broken(io::ErrorKind);

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_reader_that_has_gone_is_no_failure_but_a_full_drive_is() {
        write_line(Broken(io::ErrorKind::BrokenPipe), "text").unwrap();
        assert!(write_line(Broken(io::ErrorKind::StorageFull), "text").is_err());
    }
}
