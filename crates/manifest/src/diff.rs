//! Comparing two manifests.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use udm_core::{ContentHash, FileEntry, Manifest, RelPath};

/// What differs between two manifests. Every list is sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeDiff {
    pub added: Vec<RelPath>,
    pub modified: Vec<RelPath>,
    pub removed: Vec<RelPath>,
    /// Old and new path of files with unchanged content, sorted by old path.
    pub moved: Vec<(RelPath, RelPath)>,
    pub unchanged: u64,
}

impl TreeDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.modified.is_empty() && self.removed.is_empty() && self.moved.is_empty()
    }
}

/// Calls `visit` for every path of either tree in order, with the file each tree
/// has there. One pass, because a manifest's files are sorted.
fn side_by_side<'a>(
    a: &'a Manifest,
    b: &'a Manifest,
    mut visit: impl FnMut(Option<&'a FileEntry>, Option<&'a FileEntry>),
) {
    let (mut left, mut right) = (a.files.iter().peekable(), b.files.iter().peekable());
    loop {
        let order = match (left.peek(), right.peek()) {
            (None, None) => return,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(l), Some(r)) => l.path.cmp(&r.path),
        };
        visit(left.next_if(|_| order.is_le()), right.next_if(|_| order.is_ge()));
    }
}

/// Files at the same path are unchanged or modified. A removed and an added file
/// with equal content are one move; among several candidates, a change of case
/// only is preferred, then an equal file name, then path order.
pub fn diff(old: &Manifest, new: &Manifest) -> TreeDiff {
    let mut result = TreeDiff::default();
    let mut removed: Vec<&FileEntry> = Vec::new();
    let mut added: Vec<&FileEntry> = Vec::new();
    side_by_side(old, new, |before, after| match (before, after) {
        (Some(before), Some(after)) if before.hash == after.hash => result.unchanged += 1,
        (Some(before), Some(_)) => result.modified.push(before.path.clone()),
        (before, after) => {
            removed.extend(before);
            added.extend(after);
        }
    });

    let gone: HashSet<ContentHash> = removed.iter().map(|f| f.hash).collect();
    let (movable, fresh): (Vec<_>, Vec<_>) = added.into_iter().partition(|f| gone.contains(&f.hash));
    let mut taken = vec![false; movable.len()];
    removed = pair(removed, &movable, &mut taken, &mut result.moved, |f| (f.hash, f.path.collision_key()));
    removed = pair(removed, &movable, &mut taken, &mut result.moved, |f| (f.hash, f.path.file_name().to_owned()));
    removed = pair(removed, &movable, &mut taken, &mut result.moved, |f| (f.hash, String::new()));

    let untaken = movable.iter().zip(taken).filter(|(_, taken)| !taken).map(|(file, _)| file);
    result.added = fresh.iter().chain(untaken).map(|f| f.path.clone()).collect();
    result.added.sort_unstable();
    result.removed = removed.into_iter().map(|f| f.path.clone()).collect();
    result.moved.sort_unstable();
    result
}

/// Pairs removed with added files that share `key`, in path order, and returns
/// the removed files left over.
fn pair<'a>(
    removed: Vec<&'a FileEntry>,
    added: &[&FileEntry],
    taken: &mut [bool],
    moved: &mut Vec<(RelPath, RelPath)>,
    key: impl Fn(&FileEntry) -> (ContentHash, String),
) -> Vec<&'a FileEntry> {
    if removed.is_empty() || taken.iter().all(|taken| *taken) {
        return removed;
    }
    let mut free: HashMap<(ContentHash, String), Vec<usize>> = HashMap::new();
    // Reversed, so that popping yields path order.
    for (index, file) in added.iter().enumerate().rev().filter(|(i, _)| !taken[*i]) {
        free.entry(key(file)).or_default().push(index);
    }
    let mut left = Vec::new();
    for file in removed {
        match free.get_mut(&key(file)).and_then(Vec::pop) {
            Some(index) => {
                taken[index] = true;
                moved.push((file.path.clone(), added[index].path.clone()));
            }
            None => left.push(file),
        }
    }
    left
}

/// How alike two trees look by names and sizes: the share of names they have in
/// common, each counting less the more its sizes differ. Symmetric, 0.0..=1.0,
/// and 0.0 for two empty trees. A suggestion only, never a permission.
pub fn similarity(a: &Manifest, b: &Manifest) -> f32 {
    /// What a pair with equal sizes counts. Whole numbers add up to the same sum
    /// in any order.
    const FULL: u64 = 1 << 32;
    let mut score = 0u64;
    let mut common = 0usize;
    let mut count = |a: u64, b: u64| {
        let (smaller, larger) = (a.min(b), a.max(b));
        let ratio = if larger == 0 { 1.0 } else { smaller as f64 / larger as f64 };
        common += 1;
        score += FULL / 2 + (ratio * (FULL / 2) as f64) as u64;
    };
    let mut only_a: Vec<&FileEntry> = Vec::new();
    let mut only_b: Vec<&FileEntry> = Vec::new();
    side_by_side(a, b, |a, b| match (a, b) {
        (Some(a), Some(b)) => count(a.size, b.size),
        (a, b) => {
            only_a.extend(a);
            only_b.extend(b);
        }
    });
    // The rest may still be spelled differently.
    if !only_a.is_empty() && !only_b.is_empty() {
        let mut sizes: HashMap<String, u64> = only_a.iter().map(|f| (f.path.collision_key(), f.size)).collect();
        for file in only_b {
            if let Some(size) = sizes.remove(&file.path.collision_key()) {
                count(size, file.size);
            }
        }
    }
    let union = a.files.len() + b.files.len() - common;
    if union == 0 { 0.0 } else { (score as f64 / FULL as f64 / union as f64) as f32 }
}
