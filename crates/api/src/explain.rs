//! One place that turns engine errors into plain language, used by the app and
//! the CLI alike.

use crate::{Error, ErrorKind, Failure};

pub fn failure(error: &Error) -> Failure {
    let kind = error.kind();
    let (title, advice, can_retry) = describe(kind);
    Failure { kind, title: title.into(), advice: advice.into(), detail: error.to_string(), can_retry }
}

/// Title, advice, and whether trying again can help.
pub fn describe(kind: ErrorKind) -> (&'static str, &'static str, bool) {
    match kind {
        ErrorKind::Cancelled => ("Cancelled", "Nothing was changed.", true),
        ErrorKind::Io => (
            "A file could not be read or written",
            "Check that the drive is connected and healthy, then try again.",
            true,
        ),
        ErrorKind::NotFound => (
            "Something is missing",
            "The file or folder is no longer there. If you moved it, choose its new location.",
            true,
        ),
        ErrorKind::PermissionDenied => (
            "Access was denied",
            "Windows did not allow access to a file. Check the folder's permissions, then try again.",
            true,
        ),
        ErrorKind::FileInUse => {
            ("A file is in use", "Close the game or program that uses this folder, then try again.", true)
        }
        ErrorKind::InsufficientSpace => (
            "Not enough free space",
            "Free up some space on this drive, then try again. Your files were not changed.",
            true,
        ),
        ErrorKind::SourceChanged => (
            "Files changed in the meantime",
            "Wait until other programs have finished with this folder, then try again.",
            true,
        ),
        ErrorKind::Corrupted => (
            "Some data is damaged",
            "The damaged data was not used. Get a fresh copy, or run Check files on the folder.",
            true,
        ),
        ErrorKind::Malformed => {
            ("This file cannot be read", "It may be incomplete or damaged. Ask for it again.", false)
        }
        ErrorKind::LimitExceeded => (
            "This file is outside the safe limits",
            "It was not opened, to protect your computer. Ask the sender about it.",
            false,
        ),
        ErrorKind::Unsupported => ("Made with a newer version", "Update this app, then try again.", false),
        ErrorKind::UnsafePath => (
            "A file name is not allowed",
            "The update contains a file name that is unsafe on this computer, so nothing was installed.",
            false,
        ),
        ErrorKind::IncompatibleBase => (
            "This patch is for a different version",
            "Your folder does not match the version this patch starts from. Ask for a patch made for your version.",
            false,
        ),
        ErrorKind::ProtectedComponent => (
            "This would change protected files",
            "It replaces files that belong to licensing, anti-cheat or Windows. This app does not install such changes.",
            false,
        ),
        ErrorKind::Conflict => {
            ("Some of your files were changed", "Choose whether to keep your copies or replace them.", false)
        }
        ErrorKind::MissingData => (
            "Some data is not available right now",
            "None of your connected friends has it. Try again when they are online, or use an offline patch.",
            true,
        ),
        ErrorKind::Busy => ("This folder is busy", "Wait for the current task to finish.", true),
        ErrorKind::NotPossible => ("This is not possible", "Choose something else. The details say why.", false),
        ErrorKind::RecoveryRequired => {
            ("An earlier update was interrupted", "Finish it or restore the previous files first.", false)
        }
        ErrorKind::Unauthorized => ("You do not have access", "Ask the owner to share this with you again.", false),
        ErrorKind::Network => {
            ("Could not connect", "Check your internet connection. You can also exchange an offline patch.", true)
        }
        ErrorKind::Database => {
            ("The app's own data could not be read", "Restart the app. Your folders are not affected.", true)
        }
        ErrorKind::Internal => {
            ("Something went wrong", "Try again. If it keeps happening, export diagnostics from Settings.", true)
        }
        _ => ("Something went wrong", "Try again. If it keeps happening, export diagnostics from Settings.", true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_request_is_not_blamed_on_a_file() {
        let failure = failure(&Error::new(ErrorKind::NotPossible, "this folder is already in the library"));
        assert_eq!(failure.title, "This is not possible");
        assert_eq!(failure.detail, "this folder is already in the library");
        assert!(!failure.can_retry);
    }
}
