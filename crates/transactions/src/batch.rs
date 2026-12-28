//! Working on many files of the user's folder, one folder at a time.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs::{self, Metadata};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use udm_core::{RelPath, Result};
use udm_platform::SafeRoot;

use crate::fsutil::{entry, is_absence};
use crate::pool;

/// From this many files in one folder on, listing it beats asking about each.
const WORTH_LISTING: usize = 4;
/// Reading one entry of a listing takes this small a part of the time it takes
/// to ask about one file. A longer listing is given up.
const LISTED_PER_QUESTION: usize = 64;

/// Indices of `paths` that share a parent folder, largest group first.
struct Groups {
    order: Vec<usize>,
    /// Where each group begins and ends in `order`.
    ranges: Vec<(usize, usize)>,
}

fn parent(path: &RelPath) -> &str {
    path.as_str().rsplit_once('/').map_or("", |(parent, _)| parent)
}

impl Groups {
    fn of(paths: &[&RelPath]) -> Self {
        let mut order: Vec<usize> = (0..paths.len()).collect();
        order.sort_by_key(|&index| parent(paths[index]));
        let mut ranges = Vec::new();
        let mut start = 0;
        for group in order.chunk_by(|&a, &b| parent(paths[a]) == parent(paths[b])) {
            ranges.push((start, start + group.len()));
            start += group.len();
        }
        ranges.sort_by_key(|(start, end)| Reverse(end - start));
        Self { order, ranges }
    }

    fn for_each(&self, threads: usize, work: impl Fn(&[usize]) -> Result<()> + Sync) -> Result<()> {
        pool::for_each(threads, self.ranges.len(), |at, _: &mut ()| {
            let (start, end) = self.ranges[at];
            work(&self.order[start..end])
        })
    }
}

/// Calls `work` for every index of `paths`. Each thread works through one
/// folder at a time: renames in the same folder wait for each other and are
/// many times slower side by side than one after the other.
pub(crate) fn for_each_by_folder(
    threads: usize,
    paths: &[&RelPath],
    work: impl Fn(usize) -> Result<()> + Sync,
) -> Result<()> {
    let failed = AtomicBool::new(false);
    Groups::of(paths).for_each(threads, |group| {
        for &index in group {
            if failed.load(Ordering::Relaxed) {
                break;
            }
            work(index).inspect_err(|_| failed.store(true, Ordering::Relaxed))?;
        }
        Ok(())
    })
}

/// What is at each of `paths`: the entry itself, never the target of a link.
///
/// Size and time come from folder listings where possible. Those can lag behind
/// a file that is being written or has a second name, so only what they confirm
/// may be relied on.
pub(crate) fn look_at(root: &SafeRoot, threads: usize, paths: &[&RelPath]) -> Result<Vec<Option<Metadata>>> {
    let found: Vec<OnceLock<Option<Metadata>>> = paths.iter().map(|_| OnceLock::new()).collect();
    Groups::of(paths).for_each(threads, |group| {
        if group.len() >= WORTH_LISTING {
            list(root, paths, group, &found);
        }
        for &index in group {
            if found[index].get().is_none() {
                _ = found[index].set(entry(&root.native(paths[index]))?);
            }
        }
        Ok(())
    })?;
    Ok(found.into_iter().map(|found| found.into_inner().flatten()).collect())
}

/// Answers for as many files of one folder as a listing can tell for certain.
fn list(root: &SafeRoot, paths: &[&RelPath], group: &[usize], found: &[OnceLock<Option<Metadata>>]) {
    let folder = match paths[group[0]].parent() {
        Some(parent) => root.native(&parent),
        None => root.path().to_owned(),
    };
    let items = match fs::read_dir(folder) {
        Ok(items) => items,
        Err(e) if is_absence(&e) => {
            for &index in group {
                _ = found[index].set(None);
            }
            return;
        }
        // Leaves the questions to be asked, and reported, one by one.
        Err(_) => return,
    };
    let mut wanted = HashMap::with_capacity(group.len());
    let mut unclear = HashSet::new();
    for &index in group {
        if let Some(other) = wanted.insert(paths[index].file_name().to_ascii_lowercase(), index) {
            unclear.extend([other, index]);
        }
    }
    for (count, item) in items.enumerate() {
        let Ok(item) = item else { return };
        if count >= group.len() * LISTED_PER_QUESTION {
            return;
        }
        let name = item.file_name();
        let Some(&index) = name.to_str().and_then(|name| wanted.get(&name.to_ascii_lowercase())) else { continue };
        match item.metadata() {
            Ok(metadata) if name == paths[index].file_name() => _ = found[index].set(Some(metadata)),
            // The same file under another spelling, or its neighbour in a
            // folder that tells the two apart.
            _ => _ = unclear.insert(index),
        }
    }
    for &index in group {
        // Other scripts have rules of their own for which names are equal.
        if paths[index].file_name().is_ascii() && !unclear.contains(&index) {
            _ = found[index].set(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::Tree;

    use super::*;

    #[test]
    fn listings_say_the_same_as_asking_about_each_file() {
        let mut tree = Tree::new().file("top.txt", "top").file("b/Straße.txt", "s").file("b/\u{c9}t\u{e9}", "summer");
        for number in 0..40 {
            tree = tree.file(&format!("a/{number}.bin"), vec![1; number]);
        }
        for number in 0..2_000 {
            tree = tree.file(&format!("crowd/{number}"), "x");
        }
        let dir = tree.dir("a/folder").materialize();
        let root = SafeRoot::open(dir.path()).unwrap();
        let names = [
            "top.txt",
            "TOP.TXT",
            "missing",
            "also missing",
            "b/Straße.txt",
            "b/STRASSE.TXT",
            "b/\u{e9}t\u{e9}",
            "b/E\u{301}te\u{301}",
            "b/none",
            "a/FOLDER",
            "a/folder",
            "a/7.bin",
            "a/7.BIN",
            "a/41.bin",
            "a/39.bin",
            "none/1",
            "none/2",
            "none/3",
            "none/4",
            "crowd/7",
            "crowd/1999",
            "crowd/2000",
            "crowd/No",
            "A/3.bin",
        ];
        let paths: Vec<RelPath> = names.iter().map(|name| RelPath::parse(name).unwrap()).collect();
        for threads in [1, 4] {
            let found = look_at(&root, threads, &paths.iter().collect::<Vec<_>>()).unwrap();
            for (path, found) in paths.iter().zip(found) {
                let look = |m: Metadata| (m.is_dir(), m.len(), m.modified().unwrap());
                let expected = entry(&root.native(path)).unwrap();
                assert_eq!(found.map(look), expected.map(look), "{path}");
            }
        }
    }
}
