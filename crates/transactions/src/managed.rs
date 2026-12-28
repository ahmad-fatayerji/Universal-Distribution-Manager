use std::collections::HashSet;

use udm_core::{Manifest, Result};

/// The part of a folder scan that an update is responsible for: paths that
/// belong to the installed version or to the target. Everything else (a user's
/// own mods, saves, notes) is unknown to both, so it is neither removed nor
/// changed. Every plan that will be applied MUST be made from this, never from
/// the raw scan.
///
/// Paths are compared without regard to case, and the entries keep the spelling
/// found on disk.
pub fn managed_base(scan: &Manifest, installed: Option<&Manifest>, target: &Manifest) -> Result<Manifest> {
    let known = installed.into_iter().chain([target]);
    let files: HashSet<String> = known.clone().flat_map(|m| m.files.iter()).map(|f| f.path.collision_key()).collect();
    let dirs: HashSet<String> = known.flat_map(|m| &m.empty_dirs).map(|d| d.collision_key()).collect();
    Manifest::new(
        scan.chunking,
        scan.files.iter().filter(|f| files.contains(&f.path.collision_key())).cloned().collect(),
        scan.empty_dirs.iter().filter(|d| dirs.contains(&d.collision_key())).cloned().collect(),
    )
}
