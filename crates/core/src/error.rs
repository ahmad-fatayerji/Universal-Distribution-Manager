//! One error type across the engine, classified so that the UI can explain what
//! happened and what to do next without parsing text.

use std::io;
use std::path::{Path, PathBuf};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Machine-readable classification of an [`Error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The user cancelled. Never shown as a failure.
    Cancelled,
    Io,
    NotFound,
    PermissionDenied,
    /// Another program holds a file open.
    FileInUse,
    InsufficientSpace,
    /// Files changed while they were being read.
    SourceChanged,
    /// Bytes did not match their expected hash.
    Corrupted,
    /// Input could not be parsed or broke a structural rule.
    Malformed,
    /// Input exceeded a safety bound.
    LimitExceeded,
    /// A newer format or an unknown algorithm.
    Unsupported,
    /// A path that would be ambiguous or escape the selected folder.
    UnsafePath,
    /// The patch or release does not apply to this folder.
    IncompatibleBase,
    /// The change would touch licensing, anti-cheat or platform protection.
    ProtectedComponent,
    /// Local changes would be overwritten.
    Conflict,
    /// Data needed to finish is not available from any source.
    MissingData,
    /// Another operation is already running on this folder.
    Busy,
    /// The request itself cannot be carried out, for example a folder that must
    /// not be added or a name that is empty. The message says why.
    NotPossible,
    /// An interrupted update must be resolved first.
    RecoveryRequired,
    Unauthorized,
    Network,
    Database,
    Internal,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("the operation was cancelled")]
    Cancelled,
    #[error("{action} {}: {source}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// Everything that carries no structured data beyond its kind.
    #[error("{message}")]
    Other { kind: ErrorKind, message: String },
    #[error("not enough free space: {needed} bytes needed, {available} available")]
    InsufficientSpace { needed: u64, available: u64 },
    #[error("{what} is corrupted (expected {expected}, found {actual})")]
    HashMismatch { what: String, expected: crate::ContentHash, actual: crate::ContentHash },
    #[error("unsafe path {path:?}: {reason}")]
    UnsafePath { path: String, reason: crate::path::PathProblem },
}

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self::Other { kind, message: message.into() }
    }

    pub fn malformed(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Malformed, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Internal, message)
    }

    /// `map_err(Error::io("could not open", path))`
    pub fn io(action: &'static str, path: impl AsRef<Path>) -> impl FnOnce(io::Error) -> Self {
        let path = path.as_ref().to_owned();
        move |source| Self::Io { action, path, source }
    }

    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Cancelled => ErrorKind::Cancelled,
            Self::Io { source, .. } => classify_io(source),
            Self::Other { kind, .. } => *kind,
            Self::InsufficientSpace { .. } => ErrorKind::InsufficientSpace,
            Self::HashMismatch { .. } => ErrorKind::Corrupted,
            Self::UnsafePath { .. } => ErrorKind::UnsafePath,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

fn classify_io(error: &io::Error) -> ErrorKind {
    // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_USER_MAPPED_FILE
    #[cfg(windows)]
    if matches!(error.raw_os_error(), Some(32 | 33 | 1224)) {
        return ErrorKind::FileInUse;
    }
    match error.kind() {
        io::ErrorKind::NotFound => ErrorKind::NotFound,
        io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => ErrorKind::InsufficientSpace,
        io::ErrorKind::ResourceBusy | io::ErrorKind::ExecutableFileBusy => ErrorKind::FileInUse,
        _ => ErrorKind::Io,
    }
}

impl From<crate::path::PathError> for Error {
    fn from(e: crate::path::PathError) -> Self {
        Self::UnsafePath { path: e.path, reason: e.problem }
    }
}
