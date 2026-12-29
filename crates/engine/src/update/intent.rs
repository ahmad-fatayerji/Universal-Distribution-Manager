//! What is written down before an update touches anything, so that a crash can
//! be recovered from and no stored block is without a claim.
//!
//! For a library item that is a checkpoint with the transaction's id. A folder
//! outside the library cannot have one, so its record is a small file in the
//! data folder.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use udm_core::release::SignedBytes;
use udm_core::{
    BuildId, CollectionId, ContentHash, Error, ErrorKind, Manifest, PackageId, ProfileId, RelPath, Result,
    TransactionId, VersionClaim,
};
use udm_storage::{Checkpoint, Owner};

use super::intent_id;
use crate::differences::Differences;
use crate::jobs::Task;
use crate::{Inner, files, items, now_unix};

/// Downloads that nobody came back for are given up after this long.
const DOWNLOADS_KEPT_SECONDS: i64 = 30 * 24 * 60 * 60;
const MAX_OUTSIDE_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Stage {
    /// Data is being obtained; the folder has not been touched. Kept after a
    /// failure so that the next attempt goes on where this one stopped.
    Fetching,
    /// A transaction was started, or has finished and is being recorded.
    Applying,
}

/// A file that an update changes: what it was in the folder and what it will be.
/// `None` stands for a file that is not there.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Witness {
    pub path: RelPath,
    pub before: Option<ContentHash>,
    pub after: Option<ContentHash>,
}

/// More would not make it any clearer.
const MAX_WITNESSES: usize = 1000;

/// The witnesses of an update that finds and leaves the folder like this.
pub(super) fn witnesses(found: &Manifest, files: &Manifest) -> Vec<Witness> {
    let different = Differences::between(found, files);
    let named = different.sides().filter_map(|(before, after)| {
        let path = after.or(before)?.path.clone();
        Some(Witness { path, before: before.map(|file| file.hash), after: after.map(|file| file.hash) })
    });
    named.take(MAX_WITNESSES).collect()
}

/// The state an item is being brought to. The base version is the checkpoint's
/// target.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Intent {
    pub stage: Stage,
    /// The transaction holds downloaded data that a next attempt needs.
    pub has_downloads: bool,
    pub profile: Option<ProfileId>,
    pub applied: BuildId,
    /// What the add-ons give, see [`items::given`].
    pub given: BuildId,
    /// Some of the files that change, to tell later on which side of the update
    /// a folder is.
    pub witnesses: Vec<Witness>,
    /// The version that is replaced.
    pub previous: Option<BuildId>,
    pub keep_previous: bool,
    pub patch: Option<PathBuf>,
    /// Some files are rebuilt with differences, which only the patch has. All
    /// else are blocks of the version, which others may have too.
    pub needs_patch: bool,
    /// What the patch says about versions, stored once it is installed.
    pub claims: Vec<VersionClaim>,
    pub release: Option<SignedBytes>,
    /// Add-ons to switch off.
    pub dropped: Vec<PackageId>,
    /// The topmost folder that the update had to create, to be removed again if
    /// nothing is installed.
    pub made_folder: Option<PathBuf>,
}

/// Removes the folders that an update created and left empty.
pub(super) fn remove_made(root: &Path, top: Option<&Path>) {
    let Some(top) = top else { return };
    if let Err(error) = udm_transactions::tidy(root) {
        tracing::warn!(%error, "the work folder of a failed update stays");
    }
    for folder in root.ancestors() {
        match fs::remove_dir(folder) {
            Ok(()) => {}
            // It was not made yet, but those above it may have been.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            // Only an empty folder goes.
            Err(_) => break,
        }
        if folder == top {
            break;
        }
    }
}

pub(super) struct Pending {
    pub transaction: TransactionId,
    pub base: BuildId,
    pub updated: i64,
    pub intent: Intent,
}

fn pending(checkpoint: &Checkpoint) -> Result<Pending> {
    let intent = postcard::from_bytes(&checkpoint.state)
        .map_err(|_| Error::new(ErrorKind::Database, "the record of an update cannot be read"))?;
    Ok(Pending {
        transaction: TransactionId(checkpoint.id.0),
        base: checkpoint.target,
        updated: checkpoint.updated,
        intent,
    })
}

pub(super) fn save(
    engine: &Inner,
    collection: CollectionId,
    transaction: TransactionId,
    base: BuildId,
    intent: &Intent,
) -> Result<()> {
    let state = postcard::to_stdvec(intent).map_err(|error| Error::internal(error.to_string()))?;
    let id = intent_id(transaction);
    engine.db.save_checkpoint(&Checkpoint { id, collection, target: base, state, updated: now_unix() })
}

pub(super) fn load(engine: &Inner, transaction: TransactionId) -> Result<Option<Pending>> {
    engine.db.checkpoint(intent_id(transaction))?.as_ref().map(pending).transpose()
}

pub(super) fn remove(engine: &Inner, transaction: TransactionId) -> Result<()> {
    engine.db.remove_checkpoint(intent_id(transaction))
}

/// Removes the intent and gives up what the store holds for the transaction.
pub(super) fn discard(engine: &Inner, transaction: TransactionId) {
    let discarded =
        remove(engine, transaction).and_then(|()| engine.store()?.release_owner(Owner::Transaction(transaction)));
    match discarded {
        Ok(()) => engine.jobs.background.submit(Task::FreeSpace),
        // Clean-up releases it later.
        Err(error) => tracing::warn!(%error, "the data of an update could not be given up"),
    }
}

/// The folder is as it was before the update. What was downloaded stays for the
/// next attempt; without that there is nothing left to remember.
pub(super) fn step_back(
    engine: &Inner,
    collection: CollectionId,
    transaction: TransactionId,
    base: BuildId,
    intent: &Intent,
) {
    if !intent.has_downloads {
        return discard(engine, transaction);
    }
    let fetching = Intent { stage: Stage::Fetching, ..intent.clone() };
    if let Err(error) = save(engine, collection, transaction, base, &fetching) {
        tracing::warn!(%error, "a download will not be continued");
    }
}

/// The intents of one item. One that cannot be read is left alone.
pub(super) fn of_item(engine: &Inner, collection: CollectionId) -> Result<Vec<Pending>> {
    let checkpoints = engine.db.checkpoints(collection)?;
    let readable = checkpoints.iter().filter_map(|checkpoint| {
        pending(checkpoint).map_err(|error| tracing::warn!(%error, "an intent is ignored")).ok()
    });
    Ok(readable.collect())
}

/// The intents of one item that cannot be read, with when they were last
/// written. They are kept: what the store holds for them may be needed.
pub(super) fn unreadable(engine: &Inner, collection: CollectionId) -> Result<Vec<(TransactionId, i64)>> {
    let checkpoints = engine.db.checkpoints(collection)?;
    let unreadable = checkpoints.iter().filter(|checkpoint| pending(checkpoint).is_err());
    Ok(unreadable.map(|checkpoint| (TransactionId(checkpoint.id.0), checkpoint.updated)).collect())
}

/// Gives up what no next attempt is going to use: downloads that were started
/// long ago, and updates that stopped before they changed anything and had
/// nothing to download. Only while no update can be running.
pub(super) fn expire(engine: &Inner) -> Result<()> {
    for collection in items::collections(engine)? {
        for old in of_item(engine, collection.id)? {
            let is_of_use = old.intent.has_downloads && now_unix() - old.updated <= DOWNLOADS_KEPT_SECONDS;
            if old.intent.stage == Stage::Fetching && !is_of_use {
                discard(engine, old.transaction);
            }
        }
    }
    Ok(())
}

/// The record of an update of a folder that is not in the library.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Outside {
    pub id: TransactionId,
    pub root: PathBuf,
    pub name: String,
    pub patch: PathBuf,
    pub started: i64,
}

fn outside_dir(engine: &Inner) -> PathBuf {
    engine.config.data_dir.join("outside")
}

fn outside_file(engine: &Inner, id: TransactionId) -> PathBuf {
    outside_dir(engine).join(format!("{}.json", id.0.simple()))
}

pub(super) fn save_outside(engine: &Inner, record: &Outside) -> Result<()> {
    files::write_json(&outside_file(engine, record.id), record)
}

pub(super) fn remove_outside(engine: &Inner, id: TransactionId) {
    if let Err(error) = fs::remove_file(outside_file(engine, id)) {
        tracing::warn!(%error, "the record of a finished update could not be removed");
    }
}

/// Every readable record. A damaged one only loses the offer to continue.
pub(super) fn outside(engine: &Inner) -> Vec<Outside> {
    let Ok(entries) = fs::read_dir(outside_dir(engine)) else { return Vec::new() };
    let paths = entries.flatten().map(|entry| entry.path());
    let records = paths.filter(|path| path.extension().is_some_and(|extension| extension == "json"));
    records.filter_map(|path| files::read_json(&path, MAX_OUTSIDE_BYTES)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_empty_folders_that_were_made_are_removed() {
        let temp = tempfile::tempdir().unwrap();
        let (top, root) = (temp.path().join("deep"), temp.path().join("deep/er/App"));
        fs::create_dir_all(root.join(".udm").join("tx")).unwrap();
        fs::write(root.join(".udm").join("lock"), "").unwrap();
        fs::write(temp.path().join("deep/mine.txt"), "put there meanwhile").unwrap();
        remove_made(&root, Some(&top));
        assert!(!top.join("er").exists(), "the work folder and the empty folders are gone");
        assert!(top.join("mine.txt").is_file());

        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("installed.bin"), "content").unwrap();
        remove_made(&root, Some(&top));
        assert!(root.join("installed.bin").is_file());
        remove_made(&root, None);
        assert!(root.is_dir(), "a folder that was there before stays");

        // It failed between making one folder and the next.
        let half = temp.path().join("half");
        fs::create_dir(&half).unwrap();
        remove_made(&half.join("way/App"), Some(&half));
        assert!(!half.exists());
    }
}
