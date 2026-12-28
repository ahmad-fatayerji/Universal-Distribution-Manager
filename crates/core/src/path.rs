//! Portable, validated relative paths.
//!
//! A [`RelPath`] can only be built through validation, including when it is
//! deserialised, so holding one proves that joining it to a root cannot leave
//! that root lexically. Links and junctions on disk are a separate concern: the
//! code that opens files must refuse to traverse them.

use std::borrow::Borrow;
use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize, Serializer};
use unicode_normalization::UnicodeNormalization;

use crate::limits::{MAX_COMPONENT_UTF16, MAX_PATH_BYTES, MAX_PATH_DEPTH};

/// Directory, inside every managed root, that holds staging data and journals.
/// It is never scanned, shared or accepted from a manifest.
pub const WORK_DIR: &str = ".udm";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error, Serialize, Deserialize)]
pub enum PathProblem {
    #[error("the path is empty")]
    Empty,
    #[error("the path is absolute")]
    Absolute,
    #[error("the path contains '.', '..' or an empty component")]
    Traversal,
    #[error("the path contains a character that is not allowed in file names")]
    ForbiddenCharacter,
    #[error("the name is reserved by Windows")]
    ReservedName,
    #[error("a name ends with a dot or a space")]
    TrailingDotOrSpace,
    #[error("the path is too long or too deeply nested")]
    TooLong,
    #[error("the name is not valid Unicode")]
    NotUnicode,
    #[error("the name is reserved for the application's own working files")]
    WorkDirectory,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{path:?}: {problem}")]
pub struct PathError {
    pub path: String,
    pub problem: PathProblem,
}

/// `/`-separated, relative, and safe to create on Windows. Ordering is by
/// UTF-8 bytes, which is the canonical manifest order.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct RelPath(Box<str>);

impl RelPath {
    pub fn parse(path: &str) -> Result<Self, PathError> {
        match check(path) {
            Ok(()) => Ok(Self(path.into())),
            Err(problem) => Err(PathError { path: path.chars().take(200).collect(), problem }),
        }
    }

    /// Converts a relative OS path, e.g. the result of `strip_prefix(root)`.
    pub fn from_native(path: &Path) -> Result<Self, PathError> {
        let fail = |problem| PathError { path: path.display().to_string(), problem };
        let mut joined = String::new();
        for component in path.components() {
            let part = match component {
                Component::Normal(part) => part.to_str().ok_or_else(|| fail(PathProblem::NotUnicode))?,
                Component::Prefix(_) | Component::RootDir => return Err(fail(PathProblem::Absolute)),
                Component::CurDir | Component::ParentDir => return Err(fail(PathProblem::Traversal)),
            };
            if !joined.is_empty() {
                joined.push('/');
            }
            joined.push_str(part);
        }
        Self::parse(&joined)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn components(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.0.split('/')
    }

    pub fn file_name(&self) -> &str {
        self.components().next_back().unwrap_or_default()
    }

    pub fn parent(&self) -> Option<RelPath> {
        self.0.rsplit_once('/').map(|(parent, _)| Self(parent.into()))
    }

    /// All proper ancestors, outermost first.
    pub fn ancestors(&self) -> impl Iterator<Item = RelPath> + '_ {
        self.0.match_indices('/').map(|(at, _)| Self(self.0[..at].into()))
    }

    pub fn join(&self, child: &str) -> Result<Self, PathError> {
        Self::parse(&format!("{}/{child}", self.0))
    }

    /// Lexical join. The caller must still refuse links below `root`.
    pub fn to_native(&self, root: &Path) -> PathBuf {
        let mut out = root.to_path_buf();
        out.extend(self.components());
        out
    }

    /// Two paths with equal keys cannot safely coexist on a case-insensitive or
    /// Unicode-normalising filesystem.
    pub fn collision_key(&self) -> String {
        collision_key(&self.0)
    }
}

/// [`RelPath::collision_key`] for a path or a leading part of one.
pub(crate) fn collision_key(path: &str) -> String {
    if path.is_ascii() { path.to_ascii_lowercase() } else { path.nfc().flat_map(char::to_lowercase).collect() }
}

fn check(path: &str) -> Result<(), PathProblem> {
    if path.is_empty() {
        return Err(PathProblem::Empty);
    }
    if path.len() > MAX_PATH_BYTES {
        return Err(PathProblem::TooLong);
    }
    let bytes = path.as_bytes();
    if matches!(bytes[0], b'/' | b'\\') || (bytes.len() > 1 && bytes[1] == b':') {
        return Err(PathProblem::Absolute);
    }
    let mut depth = 0;
    for part in path.split('/') {
        depth += 1;
        check_component(part)?;
        if depth == 1 && part.eq_ignore_ascii_case(WORK_DIR) {
            return Err(PathProblem::WorkDirectory);
        }
    }
    if depth > MAX_PATH_DEPTH { Err(PathProblem::TooLong) } else { Ok(()) }
}

fn check_component(part: &str) -> Result<(), PathProblem> {
    if matches!(part, "" | "." | "..") {
        return Err(PathProblem::Traversal);
    }
    // ':' also blocks NTFS alternate data streams.
    let forbidden = |b: u8| b.is_ascii_control() || matches!(b, b'<' | b'>' | b':' | b'"' | b'\\' | b'|' | b'?' | b'*');
    if part.bytes().any(forbidden) || (!part.is_ascii() && part.chars().any(char::is_control)) {
        return Err(PathProblem::ForbiddenCharacter);
    }
    if part.ends_with(['.', ' ']) {
        return Err(PathProblem::TrailingDotOrSpace);
    }
    // A name never has more UTF-16 units than bytes.
    if part.len() > MAX_COMPONENT_UTF16 && part.encode_utf16().count() > MAX_COMPONENT_UTF16 {
        return Err(PathProblem::TooLong);
    }
    if is_reserved(part) { Err(PathProblem::ReservedName) } else { Ok(()) }
}

/// CON, NUL, COM1, "aux.txt", "nul .tar" and similar resolve to devices.
fn is_reserved(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).trim_end_matches(' ');
    // Counted in bytes: the superscript digits take two.
    if !(3..=7).contains(&stem.len()) {
        return false;
    }
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return true;
    }
    upper.strip_prefix("COM").or_else(|| upper.strip_prefix("LPT")).is_some_and(|rest| {
        let mut chars = rest.chars();
        matches!((chars.next(), chars.next()), (Some('0'..='9' | '¹' | '²' | '³'), None))
    })
}

impl Serialize for RelPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}
impl TryFrom<String> for RelPath {
    type Error = PathError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        match check(&value) {
            Ok(()) => Ok(Self(value.into())),
            Err(_) => Self::parse(&value),
        }
    }
}
impl From<RelPath> for String {
    fn from(value: RelPath) -> Self {
        value.0.into()
    }
}
impl std::str::FromStr for RelPath {
    type Err = PathError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}
impl AsRef<str> for RelPath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}
impl Borrow<str> for RelPath {
    fn borrow(&self) -> &str {
        &self.0
    }
}
impl fmt::Display for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl fmt::Debug for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", &*self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn rejects_dangerous_paths() {
        use PathProblem::*;
        for (path, problem) in [
            ("", Empty),
            ("/etc/passwd", Absolute),
            ("\\\\server\\share", Absolute),
            ("C:/Windows", Absolute),
            ("C:evil", Absolute),
            ("../up", Traversal),
            ("a/../b", Traversal),
            ("a//b", Traversal),
            ("a/", Traversal),
            ("a/./b", Traversal),
            ("a\\..\\b", ForbiddenCharacter),
            ("file.txt:stream", ForbiddenCharacter),
            ("bell\u{7}", ForbiddenCharacter),
            ("nul", ReservedName),
            ("data/AUX.txt", ReservedName),
            ("com1", ReservedName),
            ("COM¹.log", ReservedName),
            ("nul .txt", ReservedName),
            ("trailing.", TrailingDotOrSpace),
            ("trailing /x", TrailingDotOrSpace),
            (".udm/journal", WorkDirectory),
            (".UDM", WorkDirectory),
        ] {
            assert_eq!(RelPath::parse(path).unwrap_err().problem, problem, "{path:?}");
        }
        assert_eq!(RelPath::parse(&"a/".repeat(80)).unwrap_err().problem, Traversal);
        assert_eq!(RelPath::parse(&vec!["a"; 65].join("/")).unwrap_err().problem, TooLong);
        assert_eq!(RelPath::parse(&"x".repeat(256)).unwrap_err().problem, TooLong);
    }

    #[test]
    fn accepts_ordinary_paths() {
        for path in ["a", "Game/Content/Paks/x.pak", ".config", "über/ファイル", "com10", "console", "sub/.udm"] {
            assert_eq!(RelPath::parse(path).unwrap().as_str(), path);
        }
    }

    #[test]
    fn deserialisation_validates() {
        assert!(serde_json::from_str::<RelPath>("\"../x\"").is_err());
        let bytes = postcard::to_stdvec("../x").unwrap();
        assert!(postcard::from_bytes::<RelPath>(&bytes).is_err());
    }

    #[test]
    fn navigation() {
        let path = RelPath::parse("a/b/c.txt").unwrap();
        assert_eq!(path.file_name(), "c.txt");
        assert_eq!(path.parent().unwrap().as_str(), "a/b");
        assert_eq!(path.ancestors().map(String::from).collect::<Vec<_>>(), ["a", "a/b"]);
        assert_eq!(
            RelPath::parse("A/É").unwrap().collision_key(),
            RelPath::parse("a/e\u{301}").unwrap().collision_key()
        );
    }

    proptest! {
        #[test]
        fn accepted_paths_stay_inside_the_root(path in "\\PC{0,40}") {
            if let Ok(path) = RelPath::parse(&path) {
                let root = Path::new("root");
                let native = path.to_native(root);
                prop_assert!(native.starts_with(root));
                prop_assert!(native.components().all(|c| matches!(c, Component::Normal(_))));
                prop_assert_eq!(RelPath::from_native(native.strip_prefix(root).unwrap()).unwrap(), path);
            }
        }
    }
}
