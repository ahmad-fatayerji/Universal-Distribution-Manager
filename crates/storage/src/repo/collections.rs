//! Collections and the folders registered for them on this device.

use std::path::{Path, PathBuf};

use rusqlite::{Row, params};
use serde::{Deserialize, Serialize};
use udm_core::scope::TrackedScope;
use udm_core::{BuildId, ChunkingParams, CollectionId, DeviceId, Error, ErrorKind, InstallationId, ProfileId, Result};

use super::builds::prune;
use super::{bytes32, execute, id, json, optional, optional_json, rows, to_json};
use crate::Database;
use crate::retention::RetentionPolicy;

/// Following a publisher's future versions; not following is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Following {
    pub publisher: DeviceId,
    /// Install without asking instead of only notifying.
    pub install: bool,
}

/// A logical collection. It may have no folder on this device yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    pub id: CollectionId,
    pub name: String,
    pub retention: RetentionPolicy,
    pub following: Option<Following>,
    pub created: i64,
}

/// See [`Database::safety_copy`]. Off for a new collection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SafetyCopy {
    pub keep: bool,
    pub copied: Option<BuildId>,
}

/// A folder registered for a collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installation {
    pub id: InstallationId,
    pub collection: CollectionId,
    pub root: PathBuf,
    pub scope: TrackedScope,
    pub chunking: ChunkingParams,
    /// "Steam" and so on. A hint only.
    pub origin: Option<String>,
    /// The installed version without any add-ons. Recorded apart from the
    /// active profile.
    pub base_build: Option<BuildId>,
    pub active_profile: Option<ProfileId>,
    /// What was last put into the folder: the base with the add-ons that were
    /// enabled at that moment. Settings of the active profile that would give
    /// something else have not been applied yet.
    pub applied_build: Option<BuildId>,
    pub last_scan: Option<i64>,
    pub last_check: Option<i64>,
}

const COLLECTION: &str = "SELECT id, name, retention, following, created FROM collections";
const INSTALLATION: &str = "SELECT id, collection, root, scope, chunking, origin, base_build, active_profile, \
                            applied_build, last_scan, last_check FROM installations";

fn collection(row: &Row) -> rusqlite::Result<Collection> {
    Ok(Collection {
        id: id(row, 0, CollectionId)?,
        name: row.get(1)?,
        retention: json(row, 2)?,
        following: optional_json(row, 3)?,
        created: row.get(4)?,
    })
}

fn installation(row: &Row) -> rusqlite::Result<Installation> {
    let base: Option<[u8; 32]> = row.get(6)?;
    let profile: Option<[u8; 16]> = row.get(7)?;
    let applied: Option<[u8; 32]> = row.get(8)?;
    Ok(Installation {
        id: id(row, 0, InstallationId)?,
        collection: id(row, 1, CollectionId)?,
        root: row.get::<_, String>(2)?.into(),
        scope: json(row, 3)?,
        chunking: json(row, 4)?,
        origin: row.get(5)?,
        base_build: base.map(BuildId),
        active_profile: profile.map(|p| ProfileId(uuid::Uuid::from_bytes(p))),
        applied_build: applied.map(BuildId),
        last_scan: row.get(9)?,
        last_check: row.get(10)?,
    })
}

fn root_text(root: &Path) -> Result<&str> {
    root.to_str().ok_or_else(|| Error::new(ErrorKind::UnsafePath, "the folder name is not valid Unicode"))
}

/// The same for every way of writing a path that Windows treats alike: case,
/// kinds of slashes, one at the end, `..` and the `\\?\` prefix. Links and
/// short names are not followed, because the folder may not be there now.
fn root_key(root: &Path) -> Result<String> {
    let full = std::path::absolute(root).map_err(Error::io("could not resolve", root))?;
    let text = root_text(&full)?;
    if !cfg!(windows) {
        return Ok(text.trim_end_matches('/').to_owned());
    }
    let text = text.replace('/', "\\").to_lowercase();
    let plain = match text.strip_prefix(r"\\?\unc\") {
        Some(share) => format!(r"\\{share}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned(),
    };
    Ok(plain.trim_end_matches('\\').to_owned())
}

impl Database {
    /// Creates the collection or updates its name, retention and following.
    pub fn save_collection(&self, value: &Collection) -> Result<()> {
        let retention = to_json(&value.retention)?;
        let following = value.following.as_ref().map(to_json).transpose()?;
        self.write(|tx| {
            execute(
                tx,
                "INSERT INTO collections (id, name, retention, following, created) VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(id) DO UPDATE SET name = excluded.name, retention = excluded.retention, \
                 following = excluded.following",
                params![value.id.0.as_bytes(), value.name, retention, following, value.created],
            )
            .map(drop)
        })
    }

    /// Whether the installed version of this item is to be kept in full, and
    /// the version for which that was last done.
    pub fn safety_copy(&self, wanted: CollectionId) -> Result<SafetyCopy> {
        self.read(|c| {
            let query = "SELECT keep_copy, copied FROM collections WHERE id = ?1";
            let found = optional(c, query, [wanted.0.as_bytes()], |r| {
                let copied: Option<[u8; 32]> = r.get(1)?;
                Ok(SafetyCopy { keep: r.get(0)?, copied: copied.map(BuildId) })
            })?;
            Ok(found.unwrap_or_default())
        })
    }

    pub fn set_safety_copy(&self, wanted: CollectionId, value: SafetyCopy) -> Result<()> {
        self.write(|tx| {
            let query = "UPDATE collections SET keep_copy = ?2, copied = ?3 WHERE id = ?1";
            execute(tx, query, params![wanted.0.as_bytes(), value.keep, value.copied.map(|b| b.0)]).map(drop)
        })
    }

    pub fn collection(&self, wanted: CollectionId) -> Result<Option<Collection>> {
        self.read(|c| optional(c, &format!("{COLLECTION} WHERE id = ?1"), [wanted.0.as_bytes()], collection))
    }

    /// One page of collections, by name.
    pub fn collections(&self, offset: u32, limit: u32) -> Result<Vec<Collection>> {
        self.read(|c| {
            rows(c, &format!("{COLLECTION} ORDER BY name, id LIMIT ?1 OFFSET ?2"), [limit, offset], collection)
        })
    }

    /// Forgets the collection with its folders, history, add-ons and profiles,
    /// the file lists only it used, and releases every chunk they own, all at
    /// once. User files are not touched.
    pub fn remove_collection(&self, wanted: CollectionId) -> Result<()> {
        let key = wanted.0.as_bytes();
        self.write(|tx| {
            let query = "SELECT build FROM versions WHERE collection = ?1 \
                         UNION SELECT build FROM kept WHERE collection = ?1 \
                         UNION SELECT target FROM checkpoints WHERE collection = ?1 \
                         UNION SELECT base_build FROM installations WHERE collection = ?1 AND base_build NOT NULL \
                         UNION SELECT applied_build FROM installations \
                               WHERE collection = ?1 AND applied_build NOT NULL";
            let builds = rows(tx, query, [key], |r| bytes32(r, 0).map(BuildId))?;
            execute(tx, "DELETE FROM owners WHERE collection = ?1", [key])?;
            execute(tx, "DELETE FROM releases WHERE collection = ?1", [key])?;
            execute(tx, "DELETE FROM offers WHERE collection = ?1", [key])?;
            // Before the cascade, so that no folder refers to a profile that goes.
            execute(tx, "DELETE FROM installations WHERE collection = ?1", [key])?;
            execute(tx, "DELETE FROM collections WHERE id = ?1", [key])?;
            prune(tx, builds)
        })
    }

    /// Creates a registration, or changes the folder, scope, chunking and origin
    /// of an existing one. What is installed there and when it was scanned and
    /// checked have their own methods and are only taken from a new one.
    ///
    /// [`ErrorKind::Conflict`] if another registration has the folder, however
    /// it is spelled.
    pub fn save_installation(&self, value: &Installation) -> Result<()> {
        let root = root_text(&value.root)?;
        let key = root_key(&value.root)?;
        let scope = to_json(&value.scope)?;
        let chunking = to_json(&value.chunking)?;
        self.write(|tx| {
            let other: Option<[u8; 16]> =
                optional(tx, "SELECT id FROM installations WHERE root_key = ?1", [&key], |r| r.get(0))?;
            if other.is_some_and(|o| o != *value.id.0.as_bytes()) {
                return Err(Error::new(ErrorKind::Conflict, "this folder has already been added"));
            }
            execute(
                tx,
                "INSERT INTO installations VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) \
                 ON CONFLICT(id) DO UPDATE SET root = excluded.root, root_key = excluded.root_key, \
                 scope = excluded.scope, chunking = excluded.chunking, origin = excluded.origin",
                params![
                    value.id.0.as_bytes(),
                    value.collection.0.as_bytes(),
                    root,
                    key,
                    scope,
                    chunking,
                    value.origin,
                    value.base_build.map(|b| b.0),
                    value.active_profile.map(|p| p.0.into_bytes()),
                    value.applied_build.map(|b| b.0),
                    value.last_scan,
                    value.last_check,
                ],
            )
            .map(drop)
        })
    }

    pub fn installation(&self, wanted: InstallationId) -> Result<Option<Installation>> {
        self.read(|c| optional(c, &format!("{INSTALLATION} WHERE id = ?1"), [wanted.0.as_bytes()], installation))
    }

    /// The registration of a folder, however it is spelled.
    pub fn installation_at(&self, root: &Path) -> Result<Option<Installation>> {
        let key = root_key(root)?;
        self.read(|c| optional(c, &format!("{INSTALLATION} WHERE root_key = ?1"), [key], installation))
    }

    /// The folders of a collection. They were all added by the user one by one,
    /// so there are few.
    pub fn installations_of(&self, collection: CollectionId) -> Result<Vec<Installation>> {
        self.read(|c| {
            let query = format!("{INSTALLATION} WHERE collection = ?1 ORDER BY root");
            rows(c, &query, [collection.0.as_bytes()], installation)
        })
    }

    pub fn remove_installation(&self, wanted: InstallationId) -> Result<()> {
        self.write(|tx| execute(tx, "DELETE FROM installations WHERE id = ?1", [wanted.0.as_bytes()]).map(drop))
    }

    /// Records the base version, the active profile and the content they gave
    /// together. The profile must belong to the folder's collection. The file
    /// list of what was applied before goes, unless a version still needs it.
    pub fn set_installed_state(
        &self,
        wanted: InstallationId,
        base: Option<BuildId>,
        profile: Option<ProfileId>,
        applied: Option<BuildId>,
    ) -> Result<()> {
        let unknown = || Error::new(ErrorKind::NotFound, "this folder or profile is not known");
        let profile = profile.map(|p| p.0.into_bytes());
        self.write(|tx| {
            let query = format!("{INSTALLATION} WHERE id = ?1");
            let before = optional(tx, &query, [wanted.0.as_bytes()], installation)?.ok_or_else(unknown)?;
            let changed = execute(
                tx,
                "UPDATE installations SET base_build = ?2, active_profile = ?3, applied_build = ?4 \
                 WHERE id = ?1 AND (?3 IS NULL \
                 OR EXISTS (SELECT 1 FROM profiles p WHERE p.id = ?3 AND p.collection = installations.collection))",
                params![wanted.0.as_bytes(), base.map(|b| b.0), profile, applied.map(|b| b.0)],
            )?;
            if changed == 0 {
                return Err(unknown());
            }
            prune(tx, before.applied_build)
        })
    }

    pub fn set_last_scan(&self, wanted: InstallationId, at: i64) -> Result<()> {
        self.write(|tx| {
            let query = "UPDATE installations SET last_scan = ?2 WHERE id = ?1";
            execute(tx, query, params![wanted.0.as_bytes(), at]).map(drop)
        })
    }

    pub fn set_last_check(&self, wanted: InstallationId, at: i64) -> Result<()> {
        self.write(|tx| {
            let query = "UPDATE installations SET last_check = ?2 WHERE id = ?1";
            execute(tx, query, params![wanted.0.as_bytes(), at]).map(drop)
        })
    }

    /// Base builds of every folder of a collection: the "current" versions.
    pub fn current_builds(&self, collection: CollectionId) -> Result<Vec<BuildId>> {
        self.read(|c| {
            let query = "SELECT DISTINCT base_build FROM installations WHERE collection = ?1 AND base_build NOT NULL";
            rows(c, query, [collection.0.as_bytes()], |r| bytes32(r, 0).map(BuildId))
        })
    }
}
