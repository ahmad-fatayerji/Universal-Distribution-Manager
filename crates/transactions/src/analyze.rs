//! Compares a plan with what is really on disk and decides every filesystem
//! change an update will make. [`preflight`] reports the result, `apply`
//! journals and executes it, so the two cannot disagree.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, Metadata};
use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};

use udm_core::{ContentHash, Error, ErrorKind, FileEntry, FilePlan, Manifest, RelPath, Result, UpdatePlan};
use udm_platform::{SafeRoot, is_link};

use crate::batch::look_at;
use crate::env::Env;
use crate::fsutil::{copy_name, entry, source_changed};
use crate::journal::{Job, Original, Park};

/// Files of which Windows is asked who holds them open. The question gets slow
/// with many files.
const MAX_BUSY_CHECKS: usize = 256;

/// Free space wanted beyond the files themselves, for the journal and folder
/// entries.
const MARGIN: u64 = 32 << 20;

/// A change of the user's that the update would destroy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub path: RelPath,
    pub reason: ConflictReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictReason {
    /// The file differs from the installed version.
    ModifiedLocally,
    /// Something that no version knows about is where the update adds a file.
    UntrackedInTheWay,
}

/// What to do with conflicting files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictPolicy {
    /// Change nothing and report a conflict.
    Stop,
    /// Keep the user's file beside the new one as `name (your copy).ext`.
    KeepCopies,
    /// Replace the user's files. A folder with untracked content in the way is
    /// still kept as a copy: files that no version knows are never deleted.
    Overwrite,
}

/// What an update would do, without doing it.
#[derive(Debug, Clone)]
pub struct Preflight {
    pub conflicts: Vec<Conflict>,
    /// Programs holding affected files open.
    pub blocked_by: Vec<String>,
    /// Temporary space the rebuilt files need.
    pub staging_bytes: u64,
    /// Change of the folder's size once the update is complete.
    pub final_change: i64,
    /// Free space on the folder's drive.
    pub available: u64,
}

/// Reports conflicts, running programs and space for `plan`. Changes nothing.
///
/// `base` is what is on disk now (see [`crate::managed_base`]), `installed` the
/// version recorded at the last update, if any.
pub fn preflight(
    root: &Path,
    installed: Option<&Manifest>,
    base: &Manifest,
    target: &Manifest,
    plan: &UpdatePlan,
) -> Result<Preflight> {
    plan.validate(base, target)?;
    let threads = Env::real().drive(root).threads;
    let safe = SafeRoot::open(root)?;
    let analysis = analyze(&safe, installed, base, target, plan, ConflictPolicy::KeepCopies, false, threads)?;
    let busy: Vec<_> =
        analysis.originals.iter().take(MAX_BUSY_CHECKS).map(|original| original.path.to_native(root)).collect();
    let blocked_by = udm_platform::processes_using(&busy).unwrap_or_else(|error| {
        tracing::warn!("could not check for running programs: {error}");
        Vec::new()
    });
    Ok(Preflight {
        blocked_by,
        staging_bytes: analysis.staging_bytes(),
        final_change: i64::try_from(i128::from(target.total_size()) - i128::from(base.total_size()))
            .unwrap_or(i64::MAX),
        available: udm_platform::free_space(root)?,
        conflicts: analysis.conflicts,
    })
}

/// Every change to make, in the shape the journal records.
pub(crate) struct Analysis<'a> {
    pub conflicts: Vec<Conflict>,
    pub originals: Vec<Original<'a>>,
    pub jobs: Vec<Job<'a>>,
    pub displaced_dirs: Vec<(RelPath, RelPath)>,
    pub remove_dirs: Vec<RelPath>,
    pub create_dirs: Vec<RelPath>,
    pub sources: BTreeMap<RelPath, ContentHash>,
}

/// Bytes that must be free before `jobs` files of `bytes` in total are staged.
/// `apply` insists on it, so whoever previews an update should count with it.
pub fn space_needed(bytes: u64, jobs: usize) -> u64 {
    bytes.saturating_add(bytes / 100).saturating_add(jobs as u64 * 4096 + MARGIN)
}

impl Analysis<'_> {
    pub fn staging_bytes(&self) -> u64 {
        self.jobs.iter().filter(|job| job.moved.is_none()).map(|job| job.size).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.originals.is_empty()
            && self.jobs.is_empty()
            && self.displaced_dirs.is_empty()
            && self.remove_dirs.is_empty()
            && self.create_dirs.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    Nothing,
    File { len: u64, read_only: bool },
    Dir,
}

impl Found {
    /// `None` for a link.
    fn of(metadata: Option<Metadata>) -> Option<Self> {
        Some(match metadata {
            None => Self::Nothing,
            Some(metadata) if is_link(&metadata) => return None,
            Some(metadata) if metadata.is_dir() => Self::Dir,
            Some(metadata) => Self::File { len: metadata.len(), read_only: metadata.permissions().readonly() },
        })
    }
}

/// Looks at the disk without ever following a link below the root.
struct Disk<'a> {
    root: &'a SafeRoot,
    /// The root with its real spelling and links resolved.
    real: PathBuf,
    folders: HashMap<String, Found>,
    files: HashMap<&'a str, Found>,
}

impl<'a> Disk<'a> {
    fn new(root: &'a SafeRoot) -> Result<Self> {
        let real = fs::canonicalize(root.path()).map_err(Error::io("could not open folder", root.path()))?;
        Ok(Self { root, real, folders: HashMap::new(), files: HashMap::new() })
    }

    /// Asks about many files at once, which is most of the work of an analysis.
    fn prefetch(&mut self, paths: &[&'a RelPath], threads: usize) -> Result<()> {
        let found = look_at(self.root, threads, paths)?;
        // Links are left to [`Self::look`], which reports them.
        let known = paths.iter().zip(found).filter_map(|(path, found)| Some((path.as_str(), Found::of(found)?)));
        self.files = known.collect();
        Ok(())
    }

    /// What is at `path`. The size may lag behind for a file that is being
    /// written; [`Self::direct`] knows.
    fn look(&mut self, path: &RelPath) -> Result<Found> {
        if let Some(parent) = path.parent()
            && !self.has_folder(&parent)?
        {
            return Ok(Found::Nothing);
        }
        match self.files.get(path.as_str()) {
            Some(found) => Ok(*found),
            None => self.direct(path),
        }
    }

    /// Cached: the same folders are asked about for every file in them. The
    /// parent must be a known folder, so that no link is passed on the way.
    fn folder(&mut self, dir: &RelPath) -> Result<Found> {
        if let Some(found) = self.folders.get(dir.as_str()) {
            return Ok(*found);
        }
        let found = self.direct(dir)?;
        self.folders.insert(dir.as_str().to_owned(), found);
        Ok(found)
    }

    /// Whether `dir` and everything above it are folders.
    fn has_folder(&mut self, dir: &RelPath) -> Result<bool> {
        if self.folders.get(dir.as_str()) == Some(&Found::Dir) {
            return Ok(true);
        }
        for step in dir.ancestors().chain([dir.clone()]) {
            if self.folder(&step)? != Found::Dir {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn direct(&self, path: &RelPath) -> Result<Found> {
        Found::of(entry(&self.root.native(path))?)
            .ok_or_else(|| Error::new(ErrorKind::UnsafePath, format!("{path} is a link and cannot be updated")))
    }

    /// The name under which an existing folder is stored, which can differ from
    /// `dir` in case. `None` if it cannot be expressed.
    fn spelling(&self, dir: &RelPath) -> Result<Option<RelPath>> {
        let native = self.root.native(dir);
        let real = fs::canonicalize(&native).map_err(Error::io("could not inspect", &native))?;
        Ok(real.strip_prefix(&self.real).ok().and_then(|inner| RelPath::from_native(inner).ok()))
    }
}

struct Builder<'a> {
    disk: Disk<'a>,
    policy: ConflictPolicy,
    base: Index<'a>,
    installed: Index<'a>,
    target: Index<'a>,
    conflicts: Vec<Conflict>,
    originals: Vec<Original<'a>>,
    /// Collision key of an original to its index.
    parked: HashMap<String, usize>,
    /// Names a copy must not take: folders of the target and earlier copies.
    taken: HashSet<String>,
    displaced_dirs: Vec<(RelPath, RelPath)>,
    remove_dirs: BTreeSet<RelPath>,
    /// Folders that exist only for tracked files.
    tracked_dirs: HashSet<String>,
}

impl<'a> Builder<'a> {
    fn copy_of(&mut self, path: &RelPath, is_dir: bool) -> Result<RelPath> {
        for number in 1.. {
            let name = copy_name(path, is_dir, number)?;
            let key = name.collision_key();
            if !self.target.contains(&key)
                && !self.taken.contains(&key)
                && self.disk.direct(&name).is_ok_and(|found| found == Found::Nothing)
            {
                self.taken.insert(key);
                return Ok(name);
            }
        }
        Err(Error::new(ErrorKind::Conflict, format!("no free name for a copy of {path}")))
    }

    /// Schedules the file at `path` to leave its place.
    fn park(
        &mut self,
        path: &RelPath,
        read_only: bool,
        expected: Option<&FileEntry>,
        conflict: Option<ConflictReason>,
    ) -> Result<()> {
        let key = path.collision_key();
        if self.parked.contains_key(&key) {
            return Ok(());
        }
        let park = match conflict {
            Some(reason) => {
                self.conflicts.push(Conflict { path: path.clone(), reason });
                if self.policy == ConflictPolicy::KeepCopies {
                    Park::Copy(self.copy_of(path, false)?)
                } else {
                    Park::Stash
                }
            }
            None => Park::Stash,
        };
        self.parked.insert(key, self.originals.len());
        self.originals.push(Original {
            path: path.clone(),
            expected: expected.map(|e| (e.hash, e.size)),
            park,
            read_only,
            chunks: Cow::Borrowed(&[]),
            keep: Vec::new(),
        });
        Ok(())
    }

    /// Whether replacing or removing the base file at this key loses a change.
    fn lost_change(&self, key: &str) -> Option<ConflictReason> {
        let base = self.base.get(key)?;
        if self.target.get(key).is_some_and(|t| t.hash == base.hash) {
            return None;
        }
        match self.installed.get(key) {
            None => Some(ConflictReason::UntrackedInTheWay),
            Some(installed) if installed.hash != base.hash => Some(ConflictReason::ModifiedLocally),
            Some(_) => None,
        }
    }

    /// Parks a file of the base, which must still be there.
    fn park_tracked(&mut self, old: &'a FileEntry) -> Result<()> {
        let Found::File { read_only, .. } = self.disk.look(&old.path)? else {
            return Err(source_changed(&old.path));
        };
        let conflict = self.lost_change(&old.path.collision_key());
        self.park(&old.path, read_only, Some(old), conflict)
    }

    /// An untracked file where the target needs a folder.
    fn clear_ancestors(&mut self, path: &RelPath) -> Result<()> {
        for dir in path.ancestors() {
            match self.disk.folder(&dir)? {
                Found::Dir => {}
                Found::Nothing => break,
                Found::File { read_only, .. } => {
                    // A tracked file here is a removal and is parked anyway.
                    if !self.base.contains(&dir.collision_key()) {
                        self.park(&dir, read_only, None, Some(ConflictReason::UntrackedInTheWay))?;
                    }
                    break;
                }
            }
        }
        Ok(())
    }

    /// Whether a file at this key leaves its folder when the update runs.
    fn leaves(&self, key: &str) -> bool {
        self.parked.get(key).is_some_and(|&index| !matches!(self.originals[index].park, Park::Copy(_)))
    }

    /// A folder where the target needs a file. Removing the tracked files in it
    /// must leave it empty; otherwise it is kept under another name.
    fn clear_folder(&mut self, path: &RelPath) -> Result<()> {
        let mut folders = vec![path.clone()];
        // Something in it no version knows, and anything at all that stays.
        let (mut untracked, mut stays) = (false, false);
        let mut at = 0;
        while at < folders.len() {
            let dir = folders[at].clone();
            at += 1;
            untracked |= !self.tracked_dirs.contains(&dir.collision_key());
            let native = self.disk.root.native(&dir);
            for item in fs::read_dir(&native).map_err(Error::io("could not list", &native))? {
                let item = item.map_err(Error::io("could not list", &native))?;
                let name = item.file_name();
                let Some(child) = name.to_str().and_then(|name| dir.join(name).ok()) else {
                    untracked = true;
                    continue;
                };
                let metadata = item.metadata().map_err(Error::io("could not inspect", &native))?;
                if metadata.is_dir() && !is_link(&metadata) {
                    folders.push(child);
                } else {
                    let key = child.collision_key();
                    untracked |= is_link(&metadata) || !self.base.contains(&key);
                    stays |= !self.leaves(&key);
                }
            }
        }
        if untracked {
            self.conflicts.push(Conflict { path: path.clone(), reason: ConflictReason::UntrackedInTheWay });
        }
        if untracked || stays {
            let copy = self.copy_of(path, true)?;
            self.displaced_dirs.push((path.clone(), copy));
            folders.remove(0);
        }
        // Empty folders the user made stay in the copy.
        folders.retain(|dir| self.tracked_dirs.contains(&dir.collision_key()));
        self.remove_dirs.extend(folders);
        Ok(())
    }

    /// Decides which folders go, and returns those to make, parents first.
    fn settle_folders(
        &mut self,
        base: &Manifest,
        wanted: BTreeSet<RelPath>,
        emptied: BTreeSet<RelPath>,
    ) -> Result<Vec<RelPath>> {
        // Folders that lose their purpose. They are only removed if empty by then.
        for dir in emptied {
            if !wanted.contains(&dir) && self.disk.has_folder(&dir)? {
                self.remove_dirs.insert(dir);
            }
        }
        let known = folders(base.files.iter().map(|f| &f.path), &base.empty_dirs);
        let mut create = BTreeSet::new();
        for dir in wanted.difference(&known) {
            if self.disk.has_folder(dir)? {
                // Under another spelling, every path below it would differ from
                // the target.
                match self.disk.spelling(dir)? {
                    Some(actual) if actual.file_name() != dir.file_name() => _ = self.remove_dirs.insert(actual),
                    _ => continue,
                }
            }
            create.insert(dir.clone());
        }
        let going: HashSet<String> = self.remove_dirs.iter().map(RelPath::collision_key).collect();
        create.extend(wanted.into_iter().filter(|dir| going.contains(&dir.collision_key())));
        Ok(create.into_iter().collect())
    }
}

/// Every folder on the way to the files, and the empty folders with theirs.
/// Sorted, so parents come before their children.
fn folders<'m>(files: impl Iterator<Item = &'m RelPath>, empty_dirs: &[RelPath]) -> BTreeSet<RelPath> {
    let mut dirs = BTreeSet::new();
    let mut last = None;
    for path in files {
        // Neighbours mostly share a folder.
        let parent = path.as_str().rsplit_once('/').map(|(parent, _)| parent);
        if parent != last {
            dirs.extend(path.ancestors());
            last = parent;
        }
    }
    for dir in empty_dirs {
        dirs.extend(dir.ancestors());
        dirs.insert(dir.clone());
    }
    dirs
}

/// Finds the files of a manifest by collision key. An update touches few of
/// what can be a million files, so this keeps a hash per file instead of a key.
struct Index<'a> {
    files: &'a [FileEntry],
    /// Hash of each key and position of its file, sorted.
    hashes: Vec<(u64, u32)>,
    state: RandomState,
}

impl<'a> Index<'a> {
    fn new(files: &'a [FileEntry]) -> Self {
        let state = RandomState::new();
        let mut folded = String::new();
        let mut hashes: Vec<(u64, u32)> = (0u32..)
            .zip(files)
            .map(|(position, file)| {
                let path = file.path.as_str();
                if path.is_ascii() {
                    // What the key is for such a path, without an allocation.
                    folded.clear();
                    folded.push_str(path);
                    folded.make_ascii_lowercase();
                    (state.hash_one(folded.as_str()), position)
                } else {
                    (state.hash_one(file.path.collision_key().as_str()), position)
                }
            })
            .collect();
        hashes.sort_unstable();
        Self { files, hashes, state }
    }

    fn get(&self, key: &str) -> Option<&'a FileEntry> {
        let hash = self.state.hash_one(key);
        let first = self.hashes.partition_point(|(other, _)| *other < hash);
        self.hashes[first..]
            .iter()
            .take_while(|(other, _)| *other == hash)
            .map(|(_, position)| &self.files[*position as usize])
            .find(|file| file.path.collision_key() == key)
    }

    fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze<'a>(
    root: &'a SafeRoot,
    installed: Option<&'a Manifest>,
    base: &'a Manifest,
    target: &'a Manifest,
    plan: &'a UpdatePlan,
    policy: ConflictPolicy,
    keep_history: bool,
    threads: usize,
) -> Result<Analysis<'a>> {
    let wanted = folders(target.files.iter().map(|f| &f.path), &target.empty_dirs);
    let emptied = folders(plan.removals.iter().map(|r| &r.path), &base.empty_dirs);
    let mut disk = Disk::new(root)?;
    let paths = plan.removals.iter().map(|r| &r.path).chain(plan.files.iter().map(FilePlan::path));
    disk.prefetch(&paths.collect::<Vec<_>>(), threads)?;
    let (base_files, installed_files, target_files) = std::thread::scope(|scope| {
        let others = scope.spawn(|| Index::new(&base.files));
        let installed = scope.spawn(|| Index::new(installed.map_or(&[], |m| &m.files)));
        let target = Index::new(&target.files);
        let join = |thread: std::thread::ScopedJoinHandle<'_, Index<'a>>| {
            thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        };
        (join(others), join(installed), target)
    });
    let mut builder = Builder {
        disk,
        policy,
        base: base_files,
        installed: installed_files,
        target: target_files,
        conflicts: Vec::new(),
        originals: Vec::new(),
        parked: HashMap::new(),
        taken: wanted.iter().map(RelPath::collision_key).collect(),
        displaced_dirs: Vec::new(),
        remove_dirs: BTreeSet::new(),
        tracked_dirs: emptied.iter().map(RelPath::collision_key).collect(),
    };

    for removal in &plan.removals {
        let old = base.file(&removal.path).ok_or_else(|| source_changed(&removal.path))?;
        builder.park_tracked(old)?;
    }
    for file in &plan.files {
        let path = file.path();
        let key = path.collision_key();
        builder.clear_ancestors(path)?;
        if let Some(old) = builder.base.get(&key) {
            builder.park_tracked(old)?;
            continue;
        }
        match builder.disk.look(path)? {
            Found::Nothing => {}
            Found::Dir => builder.clear_folder(path)?,
            // Not part of the scan, for example excluded from it.
            Found::File { read_only, .. } => {
                let wanted = planned(target, path)?;
                let same = matches!(builder.disk.direct(path)?, Found::File { len, .. } if len == wanted.size) && {
                    let file = root.open_file(path)?;
                    ContentHash::of_reader(file).map_err(Error::io("could not read", root.native(path)))?.0
                        == wanted.hash
                };
                let conflict = (!same).then_some(ConflictReason::UntrackedInTheWay);
                builder.park(path, read_only, same.then_some(wanted), conflict)?;
            }
        }
    }
    for dir in &target.empty_dirs {
        builder.clear_ancestors(dir)?;
        if let Found::File { read_only, .. } = builder.disk.look(dir)?
            && !builder.base.contains(&dir.collision_key())
        {
            builder.park(dir, read_only, None, Some(ConflictReason::UntrackedInTheWay))?;
        }
    }
    let create_dirs = builder.settle_folders(base, wanted, emptied)?;

    let mut jobs = Vec::with_capacity(plan.files.len());
    let mut sources = BTreeMap::new();
    for file in &plan.files {
        let wanted = planned(target, file.path())?;
        each_source(file, |source| {
            if !sources.contains_key(source)
                && !builder.parked.contains_key(&source.collision_key())
                && let Some(entry) = base.file(source)
            {
                sources.insert(source.clone(), entry.hash);
            }
        });
        jobs.push(Job {
            plan: Cow::Borrowed(file),
            size: wanted.size,
            hash: wanted.hash,
            attributes: wanted.attributes,
            moved: None,
        });
    }

    let mut originals = builder.originals;
    if keep_history {
        mark_history(&mut originals, base, target);
    }
    claim_moves(&mut originals, &mut jobs);
    let mut conflicts = builder.conflicts;
    conflicts.sort_by(|a, b| a.path.cmp(&b.path));
    conflicts.dedup();
    Ok(Analysis {
        conflicts,
        originals,
        jobs,
        displaced_dirs: builder.displaced_dirs,
        // Children before parents.
        remove_dirs: builder.remove_dirs.into_iter().rev().collect(),
        create_dirs,
        sources,
    })
}

/// The file a plan makes, which the plan was checked to be in the target.
fn planned<'a>(target: &'a Manifest, path: &RelPath) -> Result<&'a FileEntry> {
    target.file(path).ok_or_else(|| Error::internal(format!("{path} is not in the new version")))
}

/// Visits every base file a plan reads. Runs of the same one count once.
fn each_source<'p>(plan: &'p FilePlan, mut visit: impl FnMut(&'p RelPath)) {
    match plan {
        FilePlan::CopyOf { source, .. } | FilePlan::Delta { source, .. } => visit(source),
        FilePlan::Assemble { segments, .. } => {
            let mut last = None;
            for segment in segments {
                if let udm_core::Segment::Local { source, .. } = segment
                    && last != Some(source)
                {
                    visit(source);
                    last = Some(source);
                }
            }
        }
    }
}

/// Marks the chunks that would exist nowhere in the folder afterwards, each at
/// one original only. A file that stays as a whole, wherever it goes, needs
/// none, even if the two versions are chunked differently.
fn mark_history<'a>(originals: &mut [Original<'a>], base: &'a Manifest, target: &Manifest) {
    let leaving: HashSet<ContentHash> = originals.iter().filter_map(|o| Some(o.expected?.0)).collect();
    let whole: HashSet<ContentHash> =
        target.files.iter().map(|f| f.hash).filter(|hash| leaving.contains(hash)).collect();
    let lost = |original: &Original| base.file(&original.path).filter(|entry| !whole.contains(&entry.hash));
    let mut gone: HashSet<ContentHash> =
        originals.iter().filter_map(lost).flat_map(|entry| &entry.chunks).map(|chunk| chunk.hash).collect();
    if gone.is_empty() {
        return;
    }
    for chunk in target.files.iter().flat_map(|f| &f.chunks) {
        gone.remove(&chunk.hash);
    }
    for original in originals {
        let Some(entry) = lost(original) else { continue };
        let kept = (0u32..).zip(&entry.chunks).filter(|(_, chunk)| gone.remove(&chunk.hash));
        original.keep = kept.map(|(index, _)| index).collect();
        if !original.keep.is_empty() {
            original.chunks = Cow::Borrowed(&entry.chunks);
        }
    }
}

/// A file that only changes its path is renamed rather than copied: no extra
/// space, and no byte written.
fn claim_moves(originals: &mut [Original], jobs: &mut [Job]) {
    let movable: HashMap<RelPath, usize> = originals
        .iter()
        .enumerate()
        .filter(|(_, o)| o.park == Park::Stash && o.keep.is_empty())
        .map(|(index, o)| (o.path.clone(), index))
        .collect();
    for (job_index, job) in (0u32..).zip(jobs) {
        let FilePlan::CopyOf { source, .. } = job.plan.as_ref() else { continue };
        let Some(&index) = movable.get(source) else { continue };
        // Staging reads every original before any is renamed, so a source that
        // is also rebuilt at its old path (a swap) can still move.
        let original = &mut originals[index];
        if original.park == Park::Stash && original.expected == Some((job.hash, job.size)) {
            original.park = Park::Staged(job_index);
            job.moved = Some(index as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::{TEST_CHUNKING, Tree};

    use super::*;

    #[test]
    fn the_index_finds_what_collides_and_nothing_else() {
        let mut tree = Tree::new().file("Data/Caf\u{e9}.TXT", "1").file("Data/Read Me.txt", "2");
        for number in 0..500 {
            tree = tree.file(&format!("Many/File {number}"), "x");
        }
        let manifest = tree.manifest(TEST_CHUNKING);
        let index = Index::new(&manifest.files);
        let find = |path: &str| {
            index.get(&RelPath::parse(path).unwrap().collision_key()).map(|file| file.path.as_str().to_owned())
        };
        assert_eq!(find("data/cafe\u{301}.txt").as_deref(), Some("Data/Caf\u{e9}.TXT"));
        assert_eq!(find("DATA/READ ME.TXT").as_deref(), Some("Data/Read Me.txt"));
        assert_eq!(find("Data/cafe.txt"), None);
        assert_eq!(find("Data"), None);
        for number in 0..500 {
            assert_eq!(find(&format!("many/FILE {number}")), Some(format!("Many/File {number}")));
        }
        assert_eq!(find("many/file 500"), None);
    }
}
