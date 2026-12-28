//! Turning what was typed into the thing that is meant.

use std::path::Path;

use udm_api::{
    Backend, BuildId, CollectionId, LibraryItem, PackageId, PackageInfo, ProfileId, ProfileInfo, VersionInfo,
};
use udm_core::{Error, ErrorKind, Result};

/// The single match, or an error that says why there is none.
fn only<T>(mut found: Vec<T>, what: &str, typed: &str, describe: impl Fn(&T) -> String) -> Result<T> {
    match found.len() {
        0 => Err(Error::new(ErrorKind::NotFound, format!("there is no {what} \"{typed}\""))),
        1 => Ok(found.remove(0)),
        _ => {
            let choices: Vec<String> = found.iter().map(describe).collect();
            let message = format!("\"{typed}\" could mean several {what}s: {}", choices.join(", "));
            Err(Error::new(ErrorKind::NotPossible, message))
        }
    }
}

fn same_text(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn same_path(a: &Path, b: &str) -> bool {
    let full = std::path::absolute(b).ok();
    let plain = |path: &Path| path.to_string_lossy().trim_end_matches('\\').to_lowercase();
    full.is_some_and(|full| plain(a) == plain(&full))
}

/// By id, name or folder.
pub fn item(backend: &dyn Backend, typed: &str) -> Result<LibraryItem> {
    let mut items = backend.library()?;
    if let Ok(id) = typed.parse::<CollectionId>() {
        items.retain(|item| item.id == id);
    } else {
        items.retain(|item| same_text(&item.name, typed) || same_path(&item.path, typed));
    }
    only(items, "item", typed, |item| format!("{} ({})", item.name, item.id))
}

/// By `current`, number, name or the start of the id.
pub fn version(backend: &dyn Backend, item: CollectionId, typed: &str) -> Result<VersionInfo> {
    let mut versions = backend.versions(item)?;
    if same_text(typed, "current") {
        versions.retain(|version| version.is_current);
    } else {
        let called = |version: &VersionInfo| {
            let names = [
                version.title.as_deref(),
                version.number.as_ref().map(|number| number.value.as_str()),
                version.custom_name.as_ref().map(|name| name.value.as_str()),
            ];
            names.into_iter().flatten().any(|name| same_text(name, typed))
        };
        if versions.iter().any(called) {
            versions.retain(called);
        } else {
            let start = typed.to_ascii_lowercase();
            let is_id = start.len() >= 4 && start.chars().all(|c| c.is_ascii_hexdigit());
            versions.retain(|version| is_id && version.build.to_string().starts_with(&start));
        }
    }
    only(versions, "version", typed, |version| format!("{} ({})", version.title(), short(version.build)))
}

/// The start of a build id, as lists show it.
pub fn short(build: BuildId) -> String {
    let mut text = build.to_string();
    text.truncate(10);
    text
}

pub fn package(backend: &dyn Backend, item: CollectionId, typed: &str) -> Result<PackageInfo> {
    let mut packages = backend.packages(item)?;
    match typed.parse::<PackageId>() {
        Ok(id) => packages.retain(|package| package.id == id),
        Err(_) => packages.retain(|package| same_text(&package.name, typed)),
    }
    only(packages, "add-on", typed, |package| format!("{} ({})", package.name, package.id))
}

pub fn profile(backend: &dyn Backend, item: CollectionId, typed: &str) -> Result<ProfileInfo> {
    let mut profiles = backend.profiles(item)?;
    match typed.parse::<ProfileId>() {
        Ok(id) => profiles.retain(|profile| profile.id == id),
        Err(_) => profiles.retain(|profile| same_text(&profile.name, typed)),
    }
    only(profiles, "profile", typed, |profile| format!("{} ({})", profile.name, profile.id))
}
