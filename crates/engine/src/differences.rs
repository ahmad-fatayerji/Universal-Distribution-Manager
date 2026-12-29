//! Where two file lists are not alike. An update or a session of a game changes
//! few of what can be hundreds of thousands of files, so only those cost
//! anything beyond a look.

use std::cmp::Ordering;
use std::collections::HashMap;

use udm_core::{ChunkingParams, FileEntry, Manifest, RelPath};

/// A file in the first and in the second list.
pub(crate) type Sides<'a> = (Option<&'a FileEntry>, Option<&'a FileEntry>);

/// The files with other content in one list than in the other, or only in one.
/// They are found by [`RelPath::collision_key`]: a file that a program wrote
/// under a name in other case is still that file.
pub(crate) struct Differences<'a>(HashMap<String, Sides<'a>>);

impl<'a> Differences<'a> {
    pub(crate) fn between(first: &'a Manifest, second: &'a Manifest) -> Self {
        let mut different: HashMap<String, Sides<'a>> = HashMap::new();
        // Both lists are sorted by path.
        let (mut ones, mut others) = (first.files.iter().peekable(), second.files.iter().peekable());
        loop {
            let order = match (ones.peek(), others.peek()) {
                (Some(one), Some(other)) => one.path.cmp(&other.path),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => break,
            };
            let one = if order.is_le() { ones.next() } else { None };
            let other = if order.is_ge() { others.next() } else { None };
            if one.map(|file| file.hash) == other.map(|file| file.hash) {
                continue;
            }
            for (file, is_first) in one.map(|file| (file, true)).into_iter().chain(other.map(|file| (file, false))) {
                let sides = different.entry(file.path.collision_key()).or_default();
                *(if is_first { &mut sides.0 } else { &mut sides.1 }) = Some(file);
            }
        }
        // The same file under a name in other case.
        different.retain(|_, (one, other)| one.map(|file| file.hash) != other.map(|file| file.hash));
        Self(different)
    }

    pub(crate) fn get(&self, path: &RelPath) -> Option<Sides<'a>> {
        // Most lists have no differences at all.
        if self.0.is_empty() { None } else { self.0.get(&path.collision_key()).copied() }
    }

    pub(crate) fn contains(&self, path: &RelPath) -> bool {
        self.get(path).is_some()
    }

    /// In no particular order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, Sides<'a>)> {
        self.0.iter().map(|(key, sides)| (key.as_str(), *sides))
    }

    /// In no particular order.
    pub(crate) fn sides(&self) -> impl Iterator<Item = Sides<'a>> {
        self.0.values().copied()
    }
}

/// What a list may say about its blocks that has files of all of `lists`. A
/// version can be cut like its publisher does it, and the folder like the item.
pub(crate) fn widest(lists: &[&Manifest]) -> ChunkingParams {
    let all = lists.iter().map(|list| list.chunking);
    all.max_by_key(|chunking| chunking.max).unwrap_or(ChunkingParams::DEFAULT)
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::{TEST_CHUNKING, Tree};

    use super::*;

    #[test]
    fn only_other_content_is_a_difference() {
        let one = Tree::new().file("a", "1").file("b", "1").file("Mods/X.ini", "1").file("Mods/Y.ini", "1");
        let other = Tree::new().file("b", "2").file("c", "1").file("mods/x.ini", "1").file("mods/y.ini", "2");
        let (one, other) = (one.manifest(TEST_CHUNKING), other.manifest(TEST_CHUNKING));
        let different = Differences::between(&one, &other);
        let mut found: Vec<_> = different
            .iter()
            .map(|(key, (one, other))| (key, one.map(|f| f.path.as_str()), other.map(|f| f.path.as_str())))
            .collect();
        found.sort_unstable();
        let expected = [
            ("a", Some("a"), None),
            ("b", Some("b"), Some("b")),
            ("c", None, Some("c")),
            ("mods/y.ini", Some("Mods/Y.ini"), Some("mods/y.ini")),
        ];
        assert_eq!(found, expected);
        assert!(different.contains(&RelPath::parse("MODS/y.ini").unwrap()));
        assert!(!different.contains(&RelPath::parse("Mods/X.ini").unwrap()));
        assert_eq!(Differences::between(&one, &one).sides().count(), 0);
    }
}
