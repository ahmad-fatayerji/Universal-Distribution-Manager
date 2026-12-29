//! Collections and the folders registered for them on this device.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use udm_core::scope::TrackedScope;
use udm_core::{
    BuildId, ChunkingParams, CollectionId, DeviceId, Error, ErrorKind, InstallationId, ProfileId, Result, TransactionId,
};

use super::builds::prune;
use super::{bytes32, execute, id, json, optional, optional_json, rows, to_json};
use crate::retention::RetentionPolicy;
use crate::{Database, Owner};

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

/// The safety copy of a collection: its installed version stored in full. Off
/// for a new collection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SafetyCopy {
    pub keep: bool,
    /// The version that was last stored in full because of it, see
    /// [`Database::finish_safety_copy`]. It owns every block that it needs.
    pub copied: Option<BuildId>,
    /// The one of which that was true before.
    pub before: Option<BuildId>,
    /// A version that is stored in part, and the owner of those parts.
    pub gathering: Option<(BuildId, TransactionId)>,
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
    /// The base with what those add-ons gave, if that is not `applied_build`: a
    /// program had changed files of theirs when the folder was recorded.
    pub given_build: Option<BuildId>,
    pub last_scan: Option<i64>,
    pub last_check: Option<i64>,
}

const COLLECTION: &str = "SELECT id, name, retention, following, created FROM collections";
const INSTALLATION: &str = "SELECT id, collection, root, scope, chunking, origin, base_build, active_profile, \
                            applied_build, last_scan, last_check, given_build FROM installations";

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
    let given: Option<[u8; 32]> = row.get(11)?;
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
        given_build: given.map(BuildId),
    })
}

fn safety_copy(connection: &Connection, wanted: CollectionId) -> Result<Option<SafetyCopy>> {
    let query = "SELECT keep_copy, copied, copied_before, gathered, gathered_by FROM collections WHERE id = ?1";
    optional(connection, query, [wanted.0.as_bytes()], |r| {
        let build = |column| Ok::<_, rusqlite::Error>(r.get::<_, Option<[u8; 32]>>(column)?.map(BuildId));
        let by: Option<[u8; 16]> = r.get(4)?;
        let by = by.map(|by| TransactionId(uuid::Uuid::from_bytes(by)));
        Ok(SafetyCopy { keep: r.get(0)?, copied: build(1)?, before: build(2)?, gathering: build(3)?.zip(by) })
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

    pub fn safety_copy(&self, wanted: CollectionId) -> Result<SafetyCopy> {
        self.read(|c| Ok(safety_copy(c, wanted)?.unwrap_or_default()))
    }

    /// Whether the installed version is to be stored in full from now on. What
    /// is stored already stays.
    pub fn set_keep_copy(&self, wanted: CollectionId, keep: bool) -> Result<()> {
        self.write(|tx| {
            execute(tx, "UPDATE collections SET keep_copy = ?2 WHERE id = ?1", params![wanted.0.as_bytes(), keep])
                .map(drop)
        })
    }

    /// From now on the parts of a copy of `build` belong to `by`. What an
    /// earlier attempt has gathered for something else is released.
    pub fn gather_safety_copy(&self, collection: CollectionId, build: BuildId, by: TransactionId) -> Result<()> {
        self.write(|tx| {
            let before = safety_copy(tx, collection)?.and_then(|copy| copy.gathering);
            if let Some((_, other)) = before.filter(|(_, other)| *other != by) {
                crate::store::delete_owner(tx, Owner::Transaction(other))?;
            }
            let query = "UPDATE collections SET gathered = ?2, gathered_by = ?3 WHERE id = ?1";
            execute(tx, query, params![collection.0.as_bytes(), build.0, by.0.as_bytes()]).map(drop)
        })
    }

    /// The owners of all copies that are not finished.
    pub fn gathering_copies(&self) -> Result<Vec<TransactionId>> {
        self.read(|c| {
            let query = "SELECT gathered_by FROM collections WHERE gathered_by NOT NULL";
            rows(c, query, [], |r| id(r, 0, TransactionId))
        })
    }

    /// The version that was copied last is about to give up what the next copy
    /// has. From here on it is only the one before, so that nobody ever takes it
    /// for a whole copy again.
    pub fn retire_safety_copy(&self, collection: CollectionId) -> Result<()> {
        self.write(|tx| {
            let query =
                "UPDATE collections SET copied_before = copied, copied = NULL WHERE id = ?1 AND copied NOT NULL";
            execute(tx, query, [collection.0.as_bytes()]).map(drop)
        })
    }

    /// Every block of the installed version `build` has been gathered: hands
    /// them to the version, lists it as kept and remembers that its copy is
    /// complete, all at once. A crash can therefore leave neither a promise that
    /// is not kept nor blocks that nobody asks for.
    ///
    /// Changes nothing and gives false if that is no longer wanted: the copy was
    /// turned off, another version is installed, or the collection is gone.
    pub fn finish_safety_copy(&self, collection: CollectionId, build: BuildId) -> Result<bool> {
        self.write(|tx| {
            let key = params![collection.0.as_bytes(), build.0];
            let query = "SELECT 1 FROM installations WHERE collection = ?1 AND base_build = ?2";
            let is_installed = optional(tx, query, key, |_| Ok(()))?.is_some();
            let gathering = safety_copy(tx, collection)?.filter(|copy| copy.keep).and_then(|copy| copy.gathering);
            let Some((_, by)) = gathering.filter(|(of, _)| is_installed && *of == build) else { return Ok(false) };
            crate::store::change_owner(tx, Owner::Transaction(by), Owner::Version { collection, build })?;
            // A pin stays as it is.
            execute(tx, "INSERT INTO kept VALUES (?1, ?2, FALSE) ON CONFLICT DO NOTHING", key)?;
            let query = "UPDATE collections SET gathered = NULL, gathered_by = NULL, copied = ?2, \
                         copied_before = CASE WHEN copied IS ?2 THEN copied_before \
                                         ELSE nullif(ifnull(copied, copied_before), ?2) END WHERE id = ?1";
            execute(tx, query, key).map(|_| true)
        })
    }

    /// Gives up what was gathered for a copy and, with `finished`, the last one
    /// that was finished, unless the copy has been turned on again. The installed
    /// version then has nothing stored; a pin stays, for when this app replaces
    /// it. Any other version keeps what it owns.
    pub fn forget_safety_copy(&self, collection: CollectionId, finished: bool) -> Result<()> {
        self.write(|tx| {
            let key = collection.0.as_bytes();
            let Some(copy) = safety_copy(tx, collection)?.filter(|copy| !copy.keep) else { return Ok(()) };
            if let Some((_, by)) = copy.gathering {
                crate::store::delete_owner(tx, Owner::Transaction(by))?;
                let query = "UPDATE collections SET gathered = NULL, gathered_by = NULL WHERE id = ?1";
                execute(tx, query, [key])?;
            }
            if !finished {
                return Ok(());
            }
            let is_installed = "SELECT 1 FROM installations WHERE collection = ?1 AND base_build = ?2";
            if let Some(build) = copy.copied
                && optional(tx, is_installed, params![key, build.0], |_| Ok(()))?.is_some()
            {
                crate::store::delete_owner(tx, Owner::Version { collection, build })?;
                let query = "DELETE FROM kept WHERE collection = ?1 AND build = ?2 AND NOT pinned";
                execute(tx, query, params![key, build.0])?;
            }
            execute(tx, "UPDATE collections SET copied = NULL, copied_before = NULL WHERE id = ?1", [key]).map(drop)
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
                               WHERE collection = ?1 AND applied_build NOT NULL \
                         UNION SELECT given_build FROM installations \
                               WHERE collection = ?1 AND given_build NOT NULL";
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
                "INSERT INTO installations VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) \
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
                    value.given_build.map(|b| b.0),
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
    /// together, see [`Installation`]. The profile must belong to the folder's
    /// collection. The file lists of what was applied and given before go,
    /// unless something still needs them.
    pub fn set_installed_state(
        &self,
        wanted: InstallationId,
        base: Option<BuildId>,
        profile: Option<ProfileId>,
        applied: Option<BuildId>,
        given: Option<BuildId>,
    ) -> Result<()> {
        let unknown = || Error::new(ErrorKind::NotFound, "this folder or profile is not known");
        let profile = profile.map(|p| p.0.into_bytes());
        self.write(|tx| {
            let query = format!("{INSTALLATION} WHERE id = ?1");
            let before = optional(tx, &query, [wanted.0.as_bytes()], installation)?.ok_or_else(unknown)?;
            let changed = execute(
                tx,
                "UPDATE installations SET base_build = ?2, active_profile = ?3, applied_build = ?4, \
                 given_build = ?5 \
                 WHERE id = ?1 AND (?3 IS NULL \
                 OR EXISTS (SELECT 1 FROM profiles p WHERE p.id = ?3 AND p.collection = installations.collection))",
                params![
                    wanted.0.as_bytes(),
                    base.map(|b| b.0),
                    profile,
                    applied.map(|b| b.0),
                    given.filter(|given| Some(*given) != applied).map(|b| b.0)
                ],
            )?;
            if changed == 0 {
                return Err(unknown());
            }
            prune(tx, before.applied_build.into_iter().chain(before.given_build))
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
