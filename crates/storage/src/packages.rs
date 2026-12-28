//! Stored add-ons and the profiles that combine them.
//!
//! This module only stores and protects them. Whether an add-on fits and what
//! applying a profile does is decided by [`udm_core::package`]. An add-on's
//! file content belongs to it in the chunk store from the moment it is added
//! until it is deleted, independently of the installation and its version.

use std::collections::HashSet;

use rusqlite::{Connection, params};
use udm_core::codec::{decode_framed, encode_framed};
use udm_core::package::{Package, PackageChange};
use udm_core::version::MAX_NAME_CHARS;
use udm_core::{BlobRef, CollectionId, Error, ErrorKind, PackageId, ProfileId, Result};

use crate::repo::{execute, id, optional, rows};
use crate::store::delete_owner;
use crate::{ChunkStore, Database, Owner};

const MAX_PER_COLLECTION: i64 = 1000;
/// Encoded size of one add-on's file list.
const MAX_PACKAGE_BYTES: usize = 256 << 20;
const LEVEL: i32 = 1;
const MAGIC: [u8; 8] = *b"UDMADDON";
const VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProfileEntry {
    pub package: PackageId,
    pub enabled: bool,
    /// Was enabled, but stopped fitting after an update of the base.
    pub switched_off_by_update: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: ProfileId,
    pub collection: CollectionId,
    pub name: String,
    /// In order; where two change the same file, the later one wins.
    pub packages: Vec<ProfileEntry>,
}

fn damaged() -> Error {
    Error::new(ErrorKind::Corrupted, "a stored add-on is damaged")
}

fn decode(raw_len: i64, data: &[u8]) -> Result<Package> {
    let raw_len = usize::try_from(raw_len).ok().filter(|n| *n <= MAX_PACKAGE_BYTES).ok_or_else(damaged)?;
    let raw = zstd::bulk::decompress(data, raw_len).map_err(|_| damaged())?;
    let package: Package = decode_framed(MAGIC, VERSION, &raw, "a stored add-on")?;
    package.validate()?;
    Ok(package)
}

fn check_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(Error::malformed("enter a name of at most 120 characters"));
    }
    Ok(())
}

fn count(connection: &Connection, table_query: &str, collection: CollectionId) -> Result<()> {
    let found: Option<i64> = optional(connection, table_query, [collection.0.as_bytes()], |r| r.get(0))?;
    if found.unwrap_or(0) >= MAX_PER_COLLECTION {
        return Err(Error::new(ErrorKind::LimitExceeded, "there are too many add-ons or profiles for this item"));
    }
    Ok(())
}

impl ChunkStore {
    /// Stores an add-on whose file content has been put into this store, and
    /// gives that content to it, in one step. It is not enabled anywhere.
    /// [`ErrorKind::MissingData`] if content is missing.
    pub fn add_package(&self, collection: CollectionId, package: &Package, created: i64) -> Result<()> {
        package.validate()?;
        let raw = encode_framed(MAGIC, VERSION, package)?;
        if raw.len() > MAX_PACKAGE_BYTES {
            return Err(Error::new(ErrorKind::LimitExceeded, "the add-on lists too many files"));
        }
        let data = zstd::bulk::compress(&raw, LEVEL)
            .map_err(|e| Error::internal(format!("could not compress an add-on: {e}")))?;
        let blobs: Vec<BlobRef> = package
            .changes
            .iter()
            .filter_map(PackageChange::entry)
            .flat_map(|f| f.chunks.iter().map(|c| BlobRef { hash: c.hash, len: c.len }))
            .collect();
        let protected = !package.protected_paths().is_empty();
        self.commit_owned(Owner::Package(package.id), &blobs, |tx| {
            count(tx, "SELECT count(*) FROM packages WHERE collection = ?1", collection)?;
            let key = package.id.0.as_bytes();
            if optional(tx, "SELECT 1 FROM packages WHERE id = ?1", [key], |_| Ok(()))?.is_some() {
                return Err(Error::new(ErrorKind::Conflict, "this add-on is already stored"));
            }
            execute(
                tx,
                "INSERT INTO packages VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![key, collection.0.as_bytes(), package.name, created, protected, raw.len() as i64, data],
            )
            .map(drop)
        })
    }
}

fn entries(connection: &Connection, profile: ProfileId) -> Result<Vec<ProfileEntry>> {
    let query = "SELECT package, enabled, switched_off FROM profile_packages WHERE profile = ?1 ORDER BY position";
    rows(connection, query, [profile.0.as_bytes()], |r| {
        Ok(ProfileEntry { package: id(r, 0, PackageId)?, enabled: r.get(1)?, switched_off_by_update: r.get(2)? })
    })
}

fn load_profile(connection: &Connection, wanted: ProfileId) -> Result<Option<Profile>> {
    let query = "SELECT collection, name FROM profiles WHERE id = ?1";
    let found =
        optional(connection, query, [wanted.0.as_bytes()], |r| Ok((id(r, 0, CollectionId)?, r.get::<_, String>(1)?)))?;
    let Some((collection, name)) = found else { return Ok(None) };
    Ok(Some(Profile { id: wanted, collection, name, packages: entries(connection, wanted)? }))
}

fn existing(connection: &Connection, wanted: ProfileId) -> Result<Profile> {
    load_profile(connection, wanted)?.ok_or_else(|| Error::new(ErrorKind::NotFound, "this profile no longer exists"))
}

fn insert_profile(connection: &Connection, collection: CollectionId, name: &str) -> Result<ProfileId> {
    check_name(name)?;
    count(connection, "SELECT count(*) FROM profiles WHERE collection = ?1", collection)?;
    let profile = ProfileId::new();
    execute(
        connection,
        "INSERT INTO profiles VALUES (?1, ?2, ?3)",
        params![profile.0.as_bytes(), collection.0.as_bytes(), name],
    )?;
    Ok(profile)
}

fn write_entries(connection: &Connection, profile: &Profile, packages: &[ProfileEntry]) -> Result<()> {
    let mut seen = HashSet::new();
    if packages.len() as i64 > MAX_PER_COLLECTION || !packages.iter().all(|p| seen.insert(p.package)) {
        return Err(Error::malformed("a profile lists each add-on once"));
    }
    execute(connection, "DELETE FROM profile_packages WHERE profile = ?1", [profile.id.0.as_bytes()])?;
    for (position, entry) in packages.iter().enumerate() {
        let query = "SELECT protected FROM packages WHERE id = ?1 AND collection = ?2";
        let keys = params![entry.package.0.as_bytes(), profile.collection.0.as_bytes()];
        match optional(connection, query, keys, |r| r.get::<_, bool>(0))? {
            None => return Err(Error::new(ErrorKind::NotFound, "this add-on is not stored for this item")),
            Some(true) if entry.enabled => {
                return Err(Error::new(
                    ErrorKind::ProtectedComponent,
                    "this add-on changes licensing, anti-cheat or system files and cannot be enabled",
                ));
            }
            Some(_) => {}
        }
        execute(
            connection,
            "INSERT INTO profile_packages VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                profile.id.0.as_bytes(),
                position as i64,
                entry.package.0.as_bytes(),
                entry.enabled,
                entry.switched_off_by_update
            ],
        )?;
    }
    Ok(())
}

impl Database {
    pub fn package(&self, wanted: PackageId) -> Result<Option<Package>> {
        let found = self.read(|c| {
            let query = "SELECT raw_len, data FROM packages WHERE id = ?1";
            optional(c, query, [wanted.0.as_bytes()], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))
        })?;
        found.map(|(raw_len, data)| decode(raw_len, &data)).transpose()
    }

    /// The add-ons of a collection, oldest first, for looking at one by one.
    pub fn package_ids(&self, collection: CollectionId) -> Result<Vec<PackageId>> {
        self.read(|c| {
            let query = "SELECT id FROM packages WHERE collection = ?1 ORDER BY created, name, id";
            rows(c, query, [collection.0.as_bytes()], |r| id(r, 0, PackageId))
        })
    }

    /// The add-ons of a collection with their file lists, oldest first.
    pub fn packages(&self, collection: CollectionId) -> Result<Vec<Package>> {
        let found = self.read(|c| {
            let query = "SELECT raw_len, data FROM packages WHERE collection = ?1 ORDER BY created, name, id";
            rows(c, query, [collection.0.as_bytes()], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))
        })?;
        found.iter().map(|(raw_len, data)| decode(*raw_len, data)).collect()
    }

    /// Removes an add-on from storage and from every profile, and releases its
    /// content. [`ErrorKind::Busy`] while an active profile has it enabled.
    pub fn delete_package(&self, wanted: PackageId) -> Result<()> {
        let key = wanted.0.as_bytes();
        self.write(|tx| {
            let query = "SELECT 1 FROM profile_packages p JOIN installations i ON i.active_profile = p.profile \
                         WHERE p.package = ?1 AND p.enabled";
            if optional(tx, query, [key], |_| Ok(()))?.is_some() {
                return Err(Error::new(ErrorKind::Busy, "the active profile uses this add-on"));
            }
            execute(tx, "DELETE FROM packages WHERE id = ?1", [key])?;
            delete_owner(tx, Owner::Package(wanted))
        })
    }

    /// A new profile with these add-ons enabled, in this order.
    /// [`ErrorKind::ProtectedComponent`] for one that may never be enabled.
    pub fn create_profile(&self, collection: CollectionId, name: &str, packages: &[PackageId]) -> Result<ProfileId> {
        let packages: Vec<ProfileEntry> = packages
            .iter()
            .map(|&package| ProfileEntry { package, enabled: true, switched_off_by_update: false })
            .collect();
        self.write(|tx| {
            let profile = insert_profile(tx, collection, name)?;
            write_entries(tx, &existing(tx, profile)?, &packages)?;
            Ok(profile)
        })
    }

    pub fn profile(&self, wanted: ProfileId) -> Result<Option<Profile>> {
        self.read(|c| load_profile(c, wanted))
    }

    /// Profiles of a collection, by name.
    pub fn profiles(&self, collection: CollectionId) -> Result<Vec<Profile>> {
        self.read(|c| {
            let query = "SELECT id FROM profiles WHERE collection = ?1 ORDER BY name, id";
            let ids = rows(c, query, [collection.0.as_bytes()], |r| id(r, 0, ProfileId))?;
            ids.into_iter().map(|p| existing(c, p)).collect()
        })
    }

    /// Sets which add-ons the profile uses, in order, each on or off. An add-on
    /// that stays off keeps its "switched off by an update" mark.
    /// [`ErrorKind::ProtectedComponent`] for one that may never be enabled.
    pub fn set_profile_packages(&self, wanted: ProfileId, packages: &[(PackageId, bool)]) -> Result<()> {
        self.write(|tx| {
            let profile = existing(tx, wanted)?;
            let marked: HashSet<PackageId> =
                profile.packages.iter().filter(|p| p.switched_off_by_update).map(|p| p.package).collect();
            let entries: Vec<ProfileEntry> = packages
                .iter()
                .map(|&(package, enabled)| ProfileEntry {
                    package,
                    enabled,
                    switched_off_by_update: !enabled && marked.contains(&package),
                })
                .collect();
            write_entries(tx, &profile, &entries)
        })
    }

    /// Switches off add-ons that no longer fit, keeping them in the profile.
    pub fn switch_off_packages(&self, wanted: ProfileId, packages: &[PackageId]) -> Result<()> {
        self.write(|tx| {
            for package in packages {
                execute(
                    tx,
                    "UPDATE profile_packages SET enabled = 0, switched_off = 1 \
                     WHERE profile = ?1 AND package = ?2 AND enabled",
                    params![wanted.0.as_bytes(), package.0.as_bytes()],
                )?;
            }
            Ok(())
        })
    }

    pub fn duplicate_profile(&self, source: ProfileId, name: &str) -> Result<ProfileId> {
        self.write(|tx| {
            let source = existing(tx, source)?;
            let copy = insert_profile(tx, source.collection, name)?;
            write_entries(tx, &existing(tx, copy)?, &source.packages)?;
            Ok(copy)
        })
    }

    pub fn rename_profile(&self, wanted: ProfileId, name: &str) -> Result<()> {
        check_name(name)?;
        self.write(|tx| {
            existing(tx, wanted)?;
            execute(tx, "UPDATE profiles SET name = ?2 WHERE id = ?1", params![wanted.0.as_bytes(), name]).map(drop)
        })
    }

    /// Deletes a profile; its add-ons stay. [`ErrorKind::Busy`] for an active
    /// one.
    pub fn delete_profile(&self, wanted: ProfileId) -> Result<()> {
        let key = wanted.0.as_bytes();
        self.write(|tx| {
            let query = "SELECT 1 FROM installations WHERE active_profile = ?1";
            if optional(tx, query, [key], |_| Ok(()))?.is_some() {
                return Err(Error::new(ErrorKind::Busy, "switch to another profile before deleting this one"));
            }
            execute(tx, "DELETE FROM profiles WHERE id = ?1", [key]).map(drop)
        })
    }
}
