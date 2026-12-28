//! Which files of a folder are tracked (spec 4.3).

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};

use crate::{Error, RelPath, Result};

/// Persistable scope rules. Compile with [`TrackedScope::compile`] to match.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedScope {
    /// When set, only these exact files are tracked. This is how a single file
    /// is registered: the root is its parent and the file is listed here, and
    /// scanners must not walk the rest of the directory.
    pub only: Option<Vec<RelPath>>,
    /// Case-insensitive globs over `/`-separated relative paths. `*` does not
    /// cross `/`, `**` does. A match on a directory excludes everything below.
    pub exclude: Vec<String>,
}

impl TrackedScope {
    pub fn everything() -> Self {
        Self::default()
    }

    /// Suggested exclusions for local logs, caches and crash dumps. Shown to
    /// the user and editable; never applied silently.
    pub fn suggested_exclusions() -> Vec<String> {
        [
            "**/*.log",
            "**/*.dmp",
            "**/*.tmp",
            "**/Thumbs.db",
            "**/desktop.ini",
            "**/.DS_Store",
            "**/Saved/Logs",
            "**/Saved/Crashes",
        ]
        .map(String::from)
        .to_vec()
    }

    /// Must be called on rules that came from outside the process.
    pub fn validate(&self) -> Result<()> {
        const MAX_RULES: usize = 1024;
        const MAX_RULE_BYTES: usize = 1024;
        let only = self.only.as_ref().is_none_or(|only| (1..=MAX_RULES).contains(&only.len()));
        let exclude = self.exclude.len() <= MAX_RULES
            && self.exclude.iter().all(|rule| (1..=MAX_RULE_BYTES).contains(&rule.len()));
        if !only || !exclude {
            return Err(Error::malformed("the rules for tracked files are too many, too long or empty"));
        }
        self.compile().map(|_| ())
    }

    pub fn compile(&self) -> Result<ScopeMatcher> {
        let mut set = GlobSetBuilder::new();
        for pattern in &self.exclude {
            let glob = GlobBuilder::new(pattern)
                .case_insensitive(true)
                .literal_separator(true)
                .build()
                .map_err(|e| Error::malformed(format!("invalid exclusion {pattern:?}: {}", e.kind())))?;
            set.add(glob);
        }
        let exclude = set.build().map_err(|e| Error::malformed(e.to_string()))?;
        Ok(ScopeMatcher { only: self.only.clone(), exclude })
    }
}

pub struct ScopeMatcher {
    only: Option<Vec<RelPath>>,
    exclude: GlobSet,
}

impl ScopeMatcher {
    /// The explicit file list, if the scope is restricted to one.
    pub fn only(&self) -> Option<&[RelPath]> {
        self.only.as_deref()
    }

    /// True when the path or one of its ancestors is excluded.
    pub fn is_excluded(&self, path: &RelPath) -> bool {
        self.exclude.is_match(path.as_str()) || path.ancestors().any(|dir| self.exclude.is_match(dir.as_str()))
    }

    pub fn is_tracked(&self, path: &RelPath) -> bool {
        self.only.as_ref().is_none_or(|only| only.contains(path)) && !self.is_excluded(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusions_cover_subtrees_and_ignore_case() {
        let scope = TrackedScope { only: None, exclude: vec!["**/Saved/Logs".into(), "*.LOG".into()] };
        let matcher = scope.compile().unwrap();
        let tracked = |p: &str| matcher.is_tracked(&RelPath::parse(p).unwrap());
        assert!(!tracked("Game/saved/logs/deep/a.txt"));
        assert!(!tracked("root.log"));
        assert!(tracked("sub/not-root.log"));
        assert!(tracked("Game/Saved/Config.ini"));
        assert!(TrackedScope { only: None, exclude: vec!["a[".into()] }.compile().is_err());
    }

    #[test]
    fn rules_from_outside_are_bounded() {
        let scope = |only: Option<usize>, exclude: Vec<String>| TrackedScope {
            only: only.map(|n| (0..n).map(|i| RelPath::parse(&format!("f{i}")).unwrap()).collect()),
            exclude,
        };
        assert!(TrackedScope::everything().validate().is_ok());
        assert!(scope(Some(1), TrackedScope::suggested_exclusions()).validate().is_ok());
        assert!(scope(Some(0), Vec::new()).validate().is_err(), "nothing would be tracked");
        assert!(scope(Some(1025), Vec::new()).validate().is_err());
        assert!(scope(None, vec!["*.a".into(); 1025]).validate().is_err());
        assert!(scope(None, vec![String::new()]).validate().is_err());
        assert!(scope(None, vec!["a".repeat(1025)]).validate().is_err());
        assert!(scope(None, vec!["a[".into()]).validate().is_err());
    }
}
