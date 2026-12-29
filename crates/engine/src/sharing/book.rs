//! What has to be remembered about sharing and has no place in the database:
//! invitations, consent, what was heard from whom, and the display name.
//!
//! One small file, written as a whole and atomically after every change, before
//! whatever relies on the change goes on. Its lock is held while it is written,
//! which keeps two changes from overwriting each other; nothing but leaves is
//! taken while it is held.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use udm_core::codec::{decode_framed, encode_framed};
use udm_core::{
    BuildId, ChunkingParams, CollectionId, ContentHash, DeviceId, Error, ErrorKind, GroupId, Result, TrackedScope,
};
use udm_sharing::IssuedInvite;

use crate::files;

const VERSION: u16 = 1;
const MAX_BYTES: u64 = 32 * 1024 * 1024;
/// Rules larger than this are not remembered for an item without a folder here,
/// and all of them together may take this much.
const MAX_TERMS: usize = 128 * 1024;
const MAX_ALL_TERMS: usize = 8 * 1024 * 1024;

/// What a small file of this module holds.
pub(super) trait Stored: Clone + Default + Serialize + DeserializeOwned {
    const MAGIC: [u8; 8];
    /// For messages about a damaged file.
    const WHAT: &'static str;
    /// A file that cannot be read is put aside, and it goes on without what it
    /// held. Otherwise it is left as it is and reported every time.
    const DISPENSABLE: bool = false;
}

impl Stored for Records {
    const MAGIC: [u8; 8] = *b"UDMSHARE";
    const WHAT: &'static str = "the sharing records";
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Records {
    /// What others see this device called.
    pub name: Option<String>,
    /// Where this device listened last. It tries to do so again, because others
    /// may know nothing but that address.
    pub port: u16,
    /// Where each device said it can be reached, as last heard.
    pub hints: BTreeMap<DeviceId, Vec<u8>>,
    /// Friend invitations made here, used ones too until they expire.
    pub invites: Vec<IssuedInvite>,
    /// The founding entry of every group with a stored history.
    pub groups: BTreeMap<GroupId, ContentHash>,
    /// Collections that were first shared from here.
    pub own: BTreeSet<CollectionId>,
    /// Collections that this folder was linked to from what others share.
    pub received: BTreeSet<CollectionId>,
    /// Groups whose releases the user accepts for a collection, by linking it.
    pub trusted_groups: BTreeSet<(GroupId, CollectionId)>,
    /// Friends whose releases the user accepts for a collection, the same way.
    pub trusted_friends: BTreeSet<(DeviceId, CollectionId)>,
    /// Which collections each device has offered, so that what it no longer
    /// offers can be forgotten.
    pub offered: BTreeMap<DeviceId, BTreeSet<CollectionId>>,
    /// The newest version information taken from each device.
    pub heard: BTreeMap<(DeviceId, CollectionId), i64>,
    /// When this device's version information was last put together anew, and
    /// what it said.
    pub issued: BTreeMap<CollectionId, (i64, ContentHash)>,
    /// How the others track and cut a collection that has no folder here.
    pub terms: BTreeMap<CollectionId, Terms>,
    pub last_shared: BTreeMap<CollectionId, BuildId>,
    /// Who still has to be told that they, or this device, left a group.
    pub partings: BTreeMap<(DeviceId, GroupId), Parting>,
    /// Items that were linked to a shared one and whose folder has not been
    /// scanned with its rules yet.
    pub adopting: BTreeSet<CollectionId>,
}

/// Someone who cannot ask for a group's history any more is sent the end of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Parting {
    /// The number of entries there were then. What came later is not theirs to
    /// know.
    pub entries: u64,
    pub since: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Terms {
    pub scope: TrackedScope,
    pub chunking: ChunkingParams,
}

impl Records {
    /// Forgets what concerns one collection.
    pub(super) fn forget_collection(&mut self, id: CollectionId) {
        self.own.remove(&id);
        self.received.remove(&id);
        self.trusted_groups.retain(|(_, collection)| *collection != id);
        self.trusted_friends.retain(|(_, collection)| *collection != id);
        self.offered.values_mut().for_each(|offered| _ = offered.remove(&id));
        self.heard.retain(|(_, collection), _| *collection != id);
        self.issued.remove(&id);
        self.terms.remove(&id);
        self.last_shared.remove(&id);
        self.adopting.remove(&id);
    }

    /// Whether these rules are news and there is room for them.
    pub(super) fn wants_terms(&self, id: CollectionId, terms: &Terms) -> bool {
        let known = self.terms.get(&id);
        let others = self.terms.values().map(Terms::size).sum::<usize>() - known.map_or(0, Terms::size);
        known != Some(terms) && terms.size() <= MAX_TERMS && others + terms.size() <= MAX_ALL_TERMS
    }
}

impl Terms {
    fn size(&self) -> usize {
        let exclude = self.scope.exclude.iter().map(String::len);
        let only = self.scope.only.iter().flatten().map(|path| path.as_str().len());
        64 + exclude.chain(only).map(|len| len + 8).sum::<usize>()
    }
}

pub(super) struct Book<T = Records> {
    file: PathBuf,
    records: Mutex<Option<T>>,
}

impl<T: Stored> Book<T> {
    pub(super) fn new(file: PathBuf) -> Self {
        Self { file, records: Mutex::new(None) }
    }

    fn load(&self) -> Result<T> {
        let mut bytes = Vec::new();
        match File::open(&self.file) {
            Ok(file) => {
                let read = file.take(MAX_BYTES + 1).read_to_end(&mut bytes);
                read.map_err(Error::io("could not read", &self.file))?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
            Err(error) => return Err(Error::io("could not open", &self.file)(error)),
        }
        let records = match bytes.len() as u64 > MAX_BYTES {
            true => Err(Error::malformed("they are too large")),
            false => decode_framed(T::MAGIC, VERSION, &bytes, T::WHAT),
        };
        match records {
            Err(error) if T::DISPENSABLE => {
                let aside = self.file.with_extension("damaged");
                tracing::warn!(%error, "{} could not be read and start anew", T::WHAT);
                std::fs::rename(&self.file, &aside).map_err(Error::io("could not put aside", &self.file))?;
                Ok(T::default())
            }
            records => records.map_err(|e| Error::new(ErrorKind::Database, format!("{} are damaged: {e}", T::WHAT))),
        }
    }

    fn save(&self, records: &T) -> Result<()> {
        let bytes = encode_framed(T::MAGIC, VERSION, records)?;
        // It could not be read again.
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Error::new(ErrorKind::LimitExceeded, "there is too much to remember about sharing"));
        }
        files::replace(&self.file, &bytes)
    }

    pub(super) fn read<R>(&self, work: impl FnOnce(&T) -> R) -> Result<R> {
        let mut records = self.records.lock();
        if records.is_none() {
            *records = Some(self.load()?);
        }
        Ok(work(records.get_or_insert_default()))
    }

    /// Changes and saves. `work` must not call back into the engine.
    pub(super) fn change<R>(&self, work: impl FnOnce(&mut T) -> R) -> Result<R> {
        let mut records = self.records.lock();
        if records.is_none() {
            *records = Some(self.load()?);
        }
        let mut changed = records.clone().unwrap_or_default();
        let value = work(&mut changed);
        // Nothing relies on a change that is not on disk.
        self.save(&changed)?;
        *records = Some(changed);
        Ok(value)
    }

    /// The same, but nothing is written if nothing is different afterwards.
    pub(super) fn change_if_different<R>(&self, work: impl FnOnce(&mut T) -> R) -> Result<R>
    where
        T: PartialEq,
    {
        let mut records = self.records.lock();
        if records.is_none() {
            *records = Some(self.load()?);
        }
        let mut changed = records.clone().unwrap_or_default();
        let value = work(&mut changed);
        if records.as_ref() != Some(&changed) {
            self.save(&changed)?;
            *records = Some(changed);
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn records_survive_and_a_damaged_file_is_not_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("sharing.dat");
        let id = CollectionId::new();
        Book::<Records>::new(file.clone()).change(|records| _ = records.own.insert(id)).unwrap();
        assert!(Book::<Records>::new(file.clone()).read(|records| records.own.contains(&id)).unwrap());

        fs::write(&file, b"damaged").unwrap();
        let book = Book::<Records>::new(file.clone());
        assert_eq!(book.change(|_| ()).unwrap_err().kind(), ErrorKind::Database);
        assert_eq!(fs::read(&file).unwrap(), b"damaged");
    }

    #[test]
    fn what_can_be_done_without_starts_anew_beside_the_damaged_file() {
        use super::super::ledger::Ledger;

        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("offers.dat");
        fs::write(&file, b"damaged").unwrap();
        let book = Book::<Ledger>::new(file.clone());
        assert!(book.read(|ledger| *ledger == Ledger::default()).unwrap());
        book.change(|_| ()).unwrap();
        assert!(Book::<Ledger>::new(file).read(|_| ()).is_ok());
        assert_eq!(fs::read(temp.path().join("offers.damaged")).unwrap(), b"damaged");
    }

    #[test]
    fn others_cannot_fill_the_records_with_rules() {
        let mut records = Records::default();
        let terms = |length: usize, count: usize| Terms {
            scope: TrackedScope { only: None, exclude: vec!["x".repeat(length); count] },
            chunking: ChunkingParams::DEFAULT,
        };
        assert!(!records.wants_terms(CollectionId::new(), &terms(1000, 1000)), "too large by itself");
        let mut taken = 0;
        while records.wants_terms(CollectionId::new(), &terms(1000, 100)) {
            records.terms.insert(CollectionId::new(), terms(1000, 100));
            taken += 1;
        }
        assert!((70..100).contains(&taken), "{taken}");
        let known = *records.terms.keys().next().unwrap();
        assert!(records.wants_terms(known, &terms(1000, 50)), "less than before always fits");
        assert!(!records.wants_terms(known, &terms(1000, 100)), "nothing new");
    }
}
