//! What differs in a folder from what is recorded about it, what of that a rule
//! could leave out, and whether a launcher has updated the program since.
//!
//! Many programs write settings, saves and logs into their own folder. That
//! something changed is then true and says little.

use std::collections::{BTreeMap, HashMap, HashSet};

use udm_core::scope::TrackedScope;
use udm_core::version::{MetadataSource, VersionFact};
use udm_core::{FileEntry, Manifest, RelPath};
use udm_integrations::steam::{self, InstallState};

use super::{ItemRecord, notes, paths};
use crate::Inner;
use crate::differences::Differences;

/// Changed files listed by name.
const EXAMPLES: usize = 20;
const SUGGESTIONS: usize = 3;
/// Never suggested to be left out: a version without them does not run.
const PROGRAMS: [&str; 12] = ["exe", "dll", "so", "dylib", "sys", "com", "scr", "ocx", "drv", "asi", "jar", "msi"];
/// A single file is suggested by name only if it looks like one that a program
/// writes for itself.
const OWN_WRITING: [&str; 6] = ["ini", "cfg", "sav", "save", "log", "dmp"];

/// The files of `found` that are not as `installed` has them, apart from the
/// user's `own`, which are no change. The examples begin with those that no
/// suggestion covers.
pub(super) fn between(installed: &Manifest, found: &Manifest, own: &HashSet<RelPath>) -> notes::Changes {
    let different = Differences::between(installed, found);
    let mut changed: Vec<&FileEntry> =
        different.sides().filter_map(|(old, new)| new.or(old)).filter(|file| !own.contains(&file.path)).collect();
    changed.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let removed = different.sides().filter_map(|(old, new)| old.filter(|_| new.is_none()));
    let all = found.files.iter().chain(removed).map(|file| &file.path).filter(|path| !own.contains(*path));
    let paths: Vec<&RelPath> = changed.iter().map(|file| &file.path).collect();
    let leave_out = suggestions(all, &paths);
    let rules = TrackedScope { only: None, exclude: leave_out.clone() }.compile();
    let is_covered = |path: &RelPath| rules.as_ref().is_ok_and(|rules| !rules.is_tracked(path));
    let (covered, others): (Vec<&RelPath>, Vec<_>) = paths.into_iter().partition(|path| is_covered(path));
    notes::Changes {
        files: changed.len() as u64,
        bytes: changed.iter().map(|file| file.size).sum(),
        examples: others.into_iter().chain(covered).take(EXAMPLES).cloned().collect(),
        leave_out,
    }
}

fn ending(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or_else(String::new, |(_, ending)| ending.to_ascii_lowercase())
}

fn is_program(path: &RelPath) -> bool {
    PROGRAMS.contains(&ending(path.as_str()).as_str())
}

#[derive(Default)]
struct Under {
    files: u64,
    changed: u64,
    programs: bool,
}

impl Under {
    fn count(&mut self, path: &RelPath, changed: bool) {
        self.files += 1;
        self.changed += u64::from(changed);
        self.programs |= is_program(path);
    }

    /// Mostly what changed, so that leaving all of it out loses little else.
    fn is_worth_it(&self) -> bool {
        !self.programs && self.changed >= 2 && self.changed * 2 >= self.files
    }
}

/// The folders above a path, the highest first.
fn folders(path: &RelPath) -> impl Iterator<Item = &str> {
    let path = path.as_str();
    path.match_indices('/').map(move |(end, _)| &path[..end])
}

/// The path up to the first separator in the name, as "data/dynamic_" for
/// "data/dynamic_01.pack".
fn family(path: &RelPath) -> Option<&str> {
    let path = path.as_str();
    let name = path.rfind('/').map_or(0, |end| end + 1);
    path[name..].find(['_', '-']).map(|end| &path[..=name + end])
}

/// "users/**" for a folder, "data/packs/dynamic_*" for files named alike, or one
/// file's own name. Those that cover the most changed files come first.
fn suggestions<'a>(all: impl Iterator<Item = &'a RelPath>, changed: &[&RelPath]) -> Vec<String> {
    // Only what holds a changed file is counted, or every folder would have to be.
    let mut above: HashMap<&str, Under> = HashMap::new();
    let mut alike: HashMap<&str, Under> = HashMap::new();
    for path in changed {
        above.extend(folders(path).map(|folder| (folder, Under::default())));
        alike.extend(family(path).map(|start| (start, Under::default())));
    }
    for path in all {
        let is_changed = changed.binary_search(&path).is_ok();
        for folder in folders(path) {
            // What is below it holds no changed file either.
            let Some(under) = above.get_mut(folder) else { break };
            under.count(path, is_changed);
        }
        if let Some(under) = family(path).and_then(|start| alike.get_mut(start)) {
            under.count(path, is_changed);
        }
    }

    let mut found: BTreeMap<String, u64> = BTreeMap::new();
    for path in changed.iter().filter(|path| !is_program(path)) {
        let worth = |under: Option<&Under>| under.filter(|under| under.is_worth_it()).map(|under| under.changed);
        // The highest folder that is worth it covers the most.
        let folder = folders(path).find_map(|folder| Some((format!("{folder}/**"), worth(above.get(folder))?)));
        let named = || family(path).and_then(|start| Some((format!("{start}*"), worth(alike.get(start))?)));
        let single = || OWN_WRITING.contains(&ending(path.as_str()).as_str()).then(|| (path.as_str().to_owned(), 1));
        if let Some((pattern, covers)) = folder.or_else(named).or_else(single)
            && is_plain(&pattern)
        {
            found.insert(pattern, covers);
        }
    }
    let mut found: Vec<(String, u64)> = found.into_iter().collect();
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    found.into_iter().take(SUGGESTIONS).map(|(pattern, _)| pattern).collect()
}

/// Whether the names in a pattern mean only themselves.
fn is_plain(pattern: &str) -> bool {
    let names = pattern.strip_suffix("/**").or_else(|| pattern.strip_suffix('*')).unwrap_or(pattern);
    !names.contains(['*', '?', '[', ']', '{', '}', '\\'])
        && TrackedScope { only: None, exclude: vec![pattern.to_owned()] }.validate().is_ok()
}

/// The build that Steam says is installed in the item's folder.
pub(super) fn launcher_build(engine: &Inner, item: &ItemRecord) -> Option<u64> {
    if item.single_file().is_some() {
        return None;
    }
    // Only for a Steam folder given by the configuration; otherwise the library
    // around the folder itself tells.
    let apps = engine.config.steam_dir.as_deref().map(steam::discover_in).unwrap_or_default();
    let root = paths::key(item.root());
    let app = apps.into_iter().find(|app| paths::key(&app.folder) == root);
    let app = app.or_else(|| steam::app_for_folder(item.root()))?;
    (app.state() == InstallState::Installed).then_some(app.build_id).flatten()
}

/// The launcher, if the build it has now is another one than when the installed
/// version was recorded.
pub(super) fn updated_by(engine: &Inner, item: &ItemRecord) -> Option<String> {
    let base = item.installation.base_build?;
    let now = launcher_build(engine, item)?;
    let updated = match notes::launcher(engine, item.installation.id, base) {
        Some(then) => then != now,
        // Recorded before this was noted: the version may still be called by
        // the launcher's number.
        None => {
            let claims = engine.db.claims(item.id(), base).ok()?;
            let numbers: Vec<&str> = claims
                .iter()
                .filter(|claim| claim.contributor.is_none() && claim.source == steam_source())
                .filter_map(|claim| match &claim.fact {
                    VersionFact::Name(name) => name.strip_prefix("Build "),
                    _ => None,
                })
                .collect();
            !numbers.is_empty() && !numbers.contains(&now.to_string().as_str())
        }
    };
    updated.then(|| "Steam".to_owned())
}

fn steam_source() -> MetadataSource {
    MetadataSource::Launcher("Steam".into())
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::{TEST_CHUNKING, Tree};

    use super::*;

    fn changes(before: &[(&str, &str)], after: &[(&str, &str)]) -> notes::Changes {
        let list = |files: &[(&str, &str)]| {
            files.iter().fold(Tree::new(), |tree, (path, content)| tree.file(path, *content)).manifest(TEST_CHUNKING)
        };
        between(&list(before), &list(after), &HashSet::new())
    }

    #[test]
    fn what_a_game_writes_is_suggested_by_folder_and_by_family() {
        let data = ["data/packs/base.pack", "data/packs/levels.pack", "data/packs/sound.pack", "data/core.bin"];
        let mut before: Vec<(&str, &str)> = data.iter().map(|path| (*path, "1")).collect();
        before.extend([("game.exe", "1"), ("users/settings.lua", "1"), ("users/a/slot.sav", "1")]);
        before.extend([("data/packs/dynamic_en.pack", "1"), ("data/packs/dynamic_fr.pack", "1")]);
        let mut after = before.clone();
        for (path, content) in &mut after {
            if path.starts_with("users") || path.contains("dynamic") {
                *content = "2";
            }
        }
        after.push(("users/log.txt", "new"));
        let found = changes(&before, &after);
        assert_eq!((found.files, found.bytes, found.examples.len()), (5, 7, 5));
        assert_eq!(found.leave_out, ["users/**", "data/packs/dynamic_*"]);
    }

    #[test]
    fn what_no_suggestion_covers_is_named_first() {
        let before: Vec<(String, &str)> = (0..30).map(|slot| (format!("saves/{slot:02}"), "1")).collect();
        let mut after = before.clone();
        after.iter_mut().for_each(|(_, content)| *content = "2");
        after.push(("zone.exe".into(), "an update"));
        fn plain<'a>(files: &'a [(String, &'a str)]) -> Vec<(&'a str, &'a str)> {
            files.iter().map(|(path, content)| (path.as_str(), *content)).collect()
        }
        let found = changes(&plain(&before), &plain(&after));
        assert_eq!((found.files, found.leave_out.as_slice()), (31, &["saves/**".to_owned()][..]));
        let named: Vec<&str> = found.examples.iter().map(|path| path.as_str()).collect();
        assert_eq!((named.len(), &named[..2]), (EXAMPLES, &["zone.exe", "saves/00"][..]));
    }

    #[test]
    fn programs_and_folders_that_mostly_stayed_are_never_suggested() {
        let before = [("bin/a.dll", "1"), ("bin/b.cfg", "1"), ("bin/c.txt", "1"), ("data/1", "1"), ("data/2", "1")];
        let mut all = before.to_vec();
        all.extend([("data/3", "1"), ("data/4", "1"), ("data/5", "1"), ("game.exe", "1"), ("options.ini", "1")]);
        let mut after = all.clone();
        for (path, content) in &mut after {
            if ["bin/a.dll", "bin/b.cfg", "bin/c.txt", "data/1", "data/2", "game.exe", "options.ini"].contains(path) {
                *content = "2";
            }
        }
        assert_eq!(changes(&all, &after).leave_out, ["bin/b.cfg", "options.ini"]);
        assert_eq!(changes(&all, &all).files, 0);
    }

    #[test]
    fn names_with_wildcards_are_not_offered_as_patterns() {
        assert!(!is_plain("mods [old]/**"));
        assert!(is_plain("users/**") && is_plain("data/dynamic_*") && is_plain("options.ini"));
    }
}
