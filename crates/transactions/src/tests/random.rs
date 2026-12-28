//! Random pairs of folders: whatever differs, the result is the target.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use proptest::prelude::*;
use udm_core::testkit::{Tree, random_bytes};
use udm_core::{MemoryBlobs, OpContext};

use super::{Case, Version, faulty, plan, unlock};
use crate::engine::{apply_in, restore_in, resume_in};
use crate::env::Env;
use crate::{Apply, ConflictPolicy, interrupted, managed_base};

/// Names that collide in interesting ways: the same name as file and folder,
/// and two spellings of one name.
const NAMES: &[&str] = &["a", "b", "c", "a/x", "a/y", "b/x/z", "d/e", "f", "C2", "c2"];

/// Contents built from shared parts, so that versions have data in common.
fn content(parts: &[u64]) -> Vec<u8> {
    parts.iter().flat_map(|&seed| random_bytes(seed, 5_000)).collect()
}

fn version() -> impl Strategy<Value = Version> {
    let file = (0..NAMES.len(), prop::collection::vec(0u64..6, 0..4), any::<bool>());
    prop::collection::vec(file, 0..8).prop_map(|files| {
        let mut tree = Tree::new();
        let mut read_only = BTreeSet::new();
        for (name, parts, lock) in files {
            let name = NAMES[name];
            // Skip what cannot coexist with a name already taken.
            let clash = tree.0.keys().any(|other| {
                let (a, b) = (other.to_lowercase(), name.to_lowercase());
                a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
            });
            if !clash {
                tree = tree.file(name, content(&parts));
                if lock {
                    read_only.insert(name.to_owned());
                }
            }
        }
        Version { tree, read_only }
    })
}

/// Read-only flags only change for files whose content changes.
fn aligned(old: &Version, mut new: Version) -> Version {
    for (name, bytes) in &old.tree.0 {
        if new.tree.0.get(name) == Some(bytes) {
            if old.read_only.contains(name) {
                new.read_only.insert(name.clone());
            } else {
                new.read_only.remove(name);
            }
        }
    }
    new
}

fn case(old: Version, new: Version) -> Case {
    let new = aligned(&old, new);
    Case::new(old, new, Tree::new().file("zz-mine/keep.me", "mine"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    #[test]
    fn any_pair_of_folders_updates_and_returns(old in version(), new in version()) {
        let case = case(old, new);
        let ctx = OpContext::detached();
        let dir = case.folder();
        let history = MemoryBlobs::new();
        apply_in(case.request(dir.path(), Some(&history)), &Env::real(), &ctx).unwrap();
        case.assert_new(dir.path(), "applied");
        // And back again from what history kept.
        let back = Case::new(case.new.clone(), case.old.clone(), case.untracked.clone());
        prop_assert_eq!(&back.plan, &plan(&case.target, &case.base));
        let request = Apply { blobs: &history, ..back.request(dir.path(), None) };
        crate::apply(request, &ctx).unwrap();
        back.assert_new(dir.path(), "returned");
        unlock(dir.path());
    }

    #[test]
    fn any_pair_of_folders_recovers(old in version(), new in version(), step in 0u64..60, undo: bool) {
        let case = case(old, new);
        let ctx = OpContext::detached();
        let dir = case.folder();
        let (env, _) = faulty(None, Some(step));
        let result = apply_in(case.request(dir.path(), None), &env, &ctx);
        if env.dead() {
            let pending = interrupted(dir.path()).unwrap().is_some();
            if undo {
                restore_in(dir.path(), &Env::real(), &ctx).unwrap();
                if pending {
                    case.assert_old(dir.path(), "restored");
                }
            } else {
                resume_in(dir.path(), &case.blobs, None, &Env::real(), &ctx).unwrap();
                if pending {
                    case.assert_new(dir.path(), "resumed");
                }
            }
        } else {
            result.unwrap();
            case.assert_new(dir.path(), "applied");
        }
        unlock(dir.path());
    }

    /// The user edits, adds and deletes files at random before the update and
    /// asks for copies. Whatever happens, nothing they wrote is lost.
    #[test]
    fn nothing_the_user_wrote_is_ever_lost(
        old in version(),
        new in version(),
        edits in prop::collection::vec((0..NAMES.len(), 0u8..4), 0..5),
        crash in prop::option::of(0u64..60),
        undo: bool,
    ) {
        let case = case(old, new);
        let ctx = OpContext::detached();
        let dir = case.folder();
        let mut written = BTreeSet::new();
        for (serial, (name, kind)) in edits.into_iter().enumerate() {
            let path = dir.path().join(NAMES[name]);
            if path.is_file() {
                udm_platform::set_read_only(&path, false).unwrap();
            }
            let content = format!("the user's text number {serial}");
            // Not every name is free: there may be a folder, or a file above.
            let done = match kind {
                0 => {
                    _ = fs::remove_file(&path);
                    false
                }
                _ => fs::create_dir_all(path.parent().unwrap()).is_ok() && fs::write(&path, &content).is_ok(),
            };
            let seen: Vec<String> = texts(dir.path());
            written.retain(|text| seen.contains(text));
            if done {
                written.insert(content);
            }
        }

        let scan = Version::read(dir.path()).manifest();
        let base = managed_base(&scan, Some(&case.base), &case.target).unwrap();
        let update = plan(&base, &case.target);
        let request = Apply {
            base: &base,
            plan: &update,
            conflicts: ConflictPolicy::KeepCopies,
            ..case.request(dir.path(), None)
        };
        let (env, _) = faulty(None, crash);
        let result = apply_in(request, &env, &ctx);
        let mut updated = !env.dead();
        if updated {
            result.unwrap();
        } else if interrupted(dir.path()).unwrap().is_some() {
            if undo {
                restore_in(dir.path(), &Env::real(), &ctx).unwrap();
                prop_assert_eq!(Version::read(dir.path()).manifest().build_id(), scan.build_id());
            } else {
                resume_in(dir.path(), &case.blobs, None, &Env::real(), &ctx).unwrap();
                updated = true;
            }
        }
        let seen = texts(dir.path());
        for text in &written {
            prop_assert!(seen.contains(text), "{} is gone", text);
        }
        if updated {
            let scan = Version::read(dir.path()).manifest();
            let base = managed_base(&scan, Some(&case.target), &case.target).unwrap();
            prop_assert_eq!(base.build_id(), case.target.build_id());
        }
        unlock(dir.path());
    }
}

/// Everything the user wrote that is somewhere in the folder.
fn texts(root: &Path) -> Vec<String> {
    let files = Tree::read_from(root).0;
    files
        .into_values()
        .filter_map(|bytes| String::from_utf8(bytes).ok())
        .filter(|t| t.starts_with("the user's"))
        .collect()
}
