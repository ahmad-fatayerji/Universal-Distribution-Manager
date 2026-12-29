//! Updates that did not finish: a journal in the folder that waits for the
//! user, or an intent whose transaction has ended but was never written down.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use udm_api::{InterruptedUpdate, JobId, JobKind, JobOutcome, PeerRef, RecoveryAction};
use udm_core::{
    BlobRef, BlobSink, BlobSource, CollectionId, ContentHash, Error, ErrorKind, Manifest, OpContext, Phase, Result,
    TransactionId,
};
use udm_patch::PatchFile;
use udm_storage::{Owner, chunk_set};
use udm_transactions::{Interrupted, InterruptedStage, interrupted, managed_base};

use super::install::{self, Done};
use super::intent::{self, Outside, Pending, Stage, Witness};
use super::sources::{self, Sources};
use crate::items::{self, ItemRecord, notes};
use crate::jobs::{self, DiskPermit, JobContext, JobSpec, Step, Task};
use crate::{Inner, keeping, sharing, versions};

/// Settles what a crash left without a journal; what has one waits for the
/// user.
pub(super) fn on_open(engine: &Arc<Inner>) -> Result<()> {
    intent::expire(engine)?;
    for item in items::records(engine)? {
        // A job would only find out the same, and meanwhile the item would look
        // busy and its interrupted update would not be listed.
        let waits_for_user = || item.is_present() && matches!(interrupted(item.root()), Ok(Some(_)));
        if !unsettled(engine, item.id())?.is_empty() && !waits_for_user() {
            settle_later(engine, &item);
        }
    }
    for record in intent::outside(engine) {
        // The journal is all that is needed to go on; without one there is
        // nothing left to do.
        if record.root.is_dir() && matches!(interrupted(&record.root), Ok(None)) {
            install::finish_outside(engine, record.id, &record.root);
        }
    }
    Ok(())
}

/// Updates that started their transaction and were not settled, oldest first.
fn unsettled(engine: &Inner, id: CollectionId) -> Result<Vec<Pending>> {
    let mut all = intent::of_item(engine, id)?;
    all.retain(|pending| pending.intent.stage == Stage::Applying);
    all.reverse();
    Ok(all)
}

/// Queues [`settle_pending`] as a job of its own.
pub(super) fn settle_later(engine: &Arc<Inner>, item: &ItemRecord) {
    let id = item.id();
    let spec = JobSpec::new(JobKind::Recovery, &item.collection.name).about(id).folder(item.root()).transient();
    jobs::start(engine, spec, move |engine, job| {
        settle_pending(engine, id, job).inspect_err(|error| {
            tracing::warn!(%error, "an update that has ended is not settled; it is tried again before the next one");
        })?;
        Ok(JobOutcome::Done)
    });
}

/// Writes down updates that have ended without that, because the app or the
/// computer stopped or the database could not be written. For jobs that have the
/// folder, before they rely on what is recorded about it: the blocks an
/// unsettled update holds may be all there is of a kept version.
///
/// Does nothing while an interrupted update waits for the user or the folder is
/// not there; both keep an item from being updated.
pub(crate) fn settle_pending(engine: &Arc<Inner>, id: CollectionId, job: &JobContext) -> Result<()> {
    for pending in unsettled(engine, id)? {
        let item = items::find(engine, id)?;
        let gone = item.installation.base_build.is_some() && !item.is_present();
        if gone || items::needs_recovery(engine, &item) {
            return Ok(());
        }
        settle(engine, &item, &pending, job)?;
    }
    Ok(())
}

/// What an update brings, see [`items::record::NewState`].
struct Lists {
    base: Arc<Manifest>,
    applied: Arc<Manifest>,
    given: Arc<Manifest>,
}

/// They are stored together with the intent; without them it cannot be written
/// down.
fn file_lists(engine: &Inner, item: &ItemRecord, pending: &Pending) -> Result<Option<Lists>> {
    let base = items::manifest(engine, item, pending.base)?;
    let applied = items::manifest(engine, item, pending.intent.applied)?;
    let given = items::manifest(engine, item, pending.intent.given)?;
    let (Some(base), Some(applied), Some(given)) = (base, applied, given) else {
        tracing::warn!("the file list of an interrupted update is missing");
        return Ok(None);
    };
    Ok(Some(Lists { base, applied, given }))
}

/// Whether a transaction came to its end. It changes all of its files or none,
/// so most of them tell, even if somebody has changed a few since. Only files
/// that it changes are asked: all others, such as what a game has written, are
/// the same on both sides.
fn has_finished(witnesses: &[Witness], found: &Manifest) -> bool {
    let now = |witness: &Witness| found.file(&witness.path).map(|file| file.hash);
    let new = witnesses.iter().filter(|witness| now(witness) == witness.after).count();
    let old = witnesses.iter().filter(|witness| now(witness) == witness.before).count();
    // Without any difference it does not matter.
    new >= old
}

/// The transaction has ended without a journal: it either finished, and is
/// written down now, or changed nothing.
fn settle(engine: &Arc<Inner>, item: &ItemRecord, pending: &Pending, job: &JobContext) -> Result<()> {
    let id = item.id();
    let installation = &item.installation;
    let recorded = (installation.base_build, installation.applied_build, installation.active_profile);
    let wanted = (Some(pending.base), Some(pending.intent.applied), pending.intent.profile);
    let Some(Lists { base, applied, given }) = file_lists(engine, item, pending)? else {
        // What the folder holds is found by comparing.
        intent::discard(engine, pending.transaction);
        engine.jobs.background.submit(Task::Compare(id));
        return Ok(());
    };
    let before = items::applied(engine, item)?;
    let found = if item.root().is_dir() {
        let _disk = job.disk()?;
        // The new version may have files that the rules leave out and the old
        // one does not have.
        let scope = items::scope(engine, item)?.including(applied.files.iter().map(|file| &file.path));
        items::scan::read(engine, item.root(), &scope, installation.chunking, &job.ctx)?
    } else {
        Arc::new(Manifest::empty(installation.chunking))
    };
    if recorded != wanted && !has_finished(&pending.intent.witnesses, &found) {
        intent::remove_made(item.root(), pending.intent.made_folder.as_deref());
        intent::step_back(engine, id, pending.transaction, pending.base, &pending.intent);
        engine.jobs.background.submit(Task::Compare(id));
        return Ok(());
    }
    let beside = notes::beside(&found, before.as_deref(), &applied, &[]);
    let folder = managed_base(&found, before.as_deref(), &applied)?;
    let done = Done { base, applied, given, beside, serving: None };
    install::record(engine, id, pending.transaction, &pending.intent, done, &folder, job)?;
    // Something may have been changed in the folder since.
    engine.jobs.background.submit(Task::Compare(id));
    Ok(())
}

/// Whether an update can be finished, as far as that is known without trying.
fn can_continue(engine: &Inner, item: Option<&ItemRecord>, found: &Interrupted, patch: Option<&Path>) -> Result<bool> {
    // Once files are being replaced, all of them have been rebuilt.
    if found.stage == InterruptedStage::Installing || patch.is_none_or(Path::is_file) {
        return Ok(true);
    }
    // Without the patch file somebody else has to have the version.
    let Some(item) = item else { return Ok(false) };
    let Some(pending) = intent::load(engine, found.id)?.filter(|pending| !pending.intent.needs_patch) else {
        return Ok(false);
    };
    Ok(versions::offers(engine, item.id())?.iter().any(|(build, _)| *build == pending.base))
}

/// What the journal of a folder says.
enum Journal {
    None,
    Found(Interrupted),
    /// It is there and nobody can tell what to do with it.
    Unreadable,
}

/// The journal of a folder, for somebody who has the folder.
fn journal(root: &Path) -> Journal {
    let error = match interrupted(root) {
        Ok(found) => return found.map_or(Journal::None, Journal::Found),
        Err(error) => error,
    };
    tracing::warn!(%error, "an interrupted update cannot be read");
    // Trouble with the drive or another program says nothing about the journal.
    match error.kind() {
        ErrorKind::Busy | ErrorKind::Io | ErrorKind::PermissionDenied | ErrorKind::NotFound => Journal::None,
        _ => Journal::Unreadable,
    }
}

/// Whether an update of this folder can neither be finished nor undone, because
/// its journal cannot be read. For somebody who has the folder.
pub(crate) fn is_beyond_recovery(root: &Path) -> bool {
    matches!(journal(root), Journal::Unreadable)
}

/// The same for everybody else; nothing while a job works on it. Looking takes
/// the folder for a moment, because it must not get in the way of an update that
/// is just starting.
fn journal_of(engine: &Arc<Inner>, root: &Path) -> Journal {
    jobs::take_over(engine, root).map_or(Journal::None, |_hold| journal(root))
}

pub(super) fn interrupted_updates(engine: &Arc<Inner>) -> Result<Vec<InterruptedUpdate>> {
    let mut waiting = Vec::new();
    for item in items::records(engine)? {
        if engine.jobs.active_for(item.id()).is_some() {
            continue;
        }
        let listed = |id, started, can_continue, can_restore| InterruptedUpdate {
            id,
            item: Some(item.id()),
            item_name: item.collection.name.clone(),
            path: item.path(),
            started,
            can_continue,
            can_restore,
        };
        if !items::waits_for_decision(engine, &item) {
            // Without a journal the folder is whole, and only what became of it
            // is not written down.
            let can_continue = item.is_present() || item.installation.base_build.is_none();
            for (id, updated) in intent::unreadable(engine, item.id())? {
                waiting.push(listed(id, updated, can_continue, false));
            }
            continue;
        }
        match journal_of(engine, item.root()) {
            Journal::None => {}
            // No id can be read from it: the item's stands in for it.
            Journal::Unreadable => {
                let id = TransactionId(item.id().0);
                waiting.push(listed(id, item.collection.created, false, false));
            }
            Journal::Found(found) => {
                // Without a readable record it can only be undone.
                let (pending, readable) = match intent::load(engine, found.id) {
                    Ok(pending) => (pending, true),
                    Err(error) => {
                        tracing::warn!(%error, "the record of an interrupted update cannot be read");
                        (None, false)
                    }
                };
                let patch = pending.as_ref().and_then(|pending| pending.intent.patch.as_deref());
                let started = pending.as_ref().map_or(item.collection.created, |pending| pending.updated);
                let can_continue = readable && can_continue(engine, Some(&item), &found, patch)?;
                waiting.push(listed(found.id, started, can_continue, true));
            }
        }
    }
    for record in intent::outside(engine) {
        // Added to the library since, and listed as an item.
        if waiting.iter().any(|item| item.id == record.id) {
            continue;
        }
        let found = match journal_of(engine, &record.root) {
            Journal::Found(found) if found.id == record.id => Some(found),
            Journal::Unreadable => None,
            _ => continue,
        };
        let can_continue = match &found {
            Some(found) => can_continue(engine, None, found, Some(&record.patch))?,
            None => false,
        };
        waiting.push(InterruptedUpdate {
            id: record.id,
            item: None,
            item_name: record.name,
            path: record.root,
            started: record.started,
            can_continue,
            can_restore: found.is_some(),
        });
    }
    Ok(waiting)
}

/// Where an interrupted update is.
enum Place {
    Item(CollectionId, PathBuf, String),
    Outside(Outside),
}

fn place(engine: &Arc<Inner>, id: TransactionId) -> Result<Place> {
    let of = |item: ItemRecord| Place::Item(item.id(), item.root().to_owned(), item.collection.name);
    if let Some(collection) = super::item_of(engine, id)? {
        return Ok(of(items::find(engine, collection)?));
    }
    if let Some(record) = intent::outside(engine).into_iter().find(|record| record.id == id) {
        return Ok(Place::Outside(record));
    }
    // A journal without a record, for example of a folder that was moved here.
    let holds = |item: &ItemRecord| {
        items::waits_for_decision(engine, item)
            && matches!(journal_of(engine, item.root()), Journal::Found(found) if found.id == id)
    };
    items::records(engine)?.into_iter().find(holds).map(of).ok_or_else(gone)
}

fn gone() -> Error {
    Error::new(ErrorKind::NotFound, "this update is not waiting any more")
}

/// The journal of this very update.
fn pending_journal(root: &Path, id: TransactionId) -> Result<Interrupted> {
    interrupted(root)?.filter(|journal| journal.id == id).ok_or_else(gone)
}

pub(super) fn resolve(engine: &Arc<Inner>, id: TransactionId, action: RecoveryAction) -> Result<JobId> {
    let place = place(engine, id)?;
    let spec = match &place {
        Place::Item(item, root, name) => JobSpec::new(JobKind::Recovery, name).about(*item).folder(root),
        Place::Outside(record) => JobSpec::new(JobKind::Recovery, &record.name).folder(&record.root),
    };
    let spec = spec.retry(move |engine| resolve(engine, id, action));
    Ok(jobs::start(engine, spec, move |engine, job| {
        // Whatever is left of rebuilding, replacing and checking.
        let steps = [(Phase::Rebuilding, 0.6), (Phase::Installing, 0.1), (Phase::Verifying, 0.3)];
        job.plan(vec![Step::new(1.0, &steps)]);
        match (&place, action) {
            (Place::Item(item, ..), RecoveryAction::Restore) => restore_item(engine, *item, id, job)?,
            (Place::Item(item, ..), RecoveryAction::Continue) => continue_item(engine, *item, id, job)?,
            (Place::Outside(record), action) => {
                pending_journal(&record.root, id)?;
                let _disk = job.disk()?;
                match action {
                    RecoveryAction::Restore => udm_transactions::restore(&record.root, &job.ctx)?,
                    RecoveryAction::Continue => {
                        let sources = Sources { patch: open_patch(Some(&record.patch)), store: engine.store()? };
                        udm_transactions::resume(&record.root, &sources, None, &job.ctx)?;
                    }
                }
                install::finish_outside(engine, id, &record.root);
                if let Some(added) = items::at(engine, &record.root)? {
                    finished(engine, added.id());
                }
            }
        }
        Ok(JobOutcome::Done)
    }))
}

/// Without the file, what it had may still be in the store or on other devices,
/// or not be needed any more.
fn open_patch(path: Option<&Path>) -> Option<Arc<PatchFile>> {
    let opened = PatchFile::open(path?);
    opened.map(Arc::new).inspect_err(|error| tracing::warn!(%error, "the patch cannot be read")).ok()
}

fn restore_item(engine: &Arc<Inner>, id: CollectionId, transaction: TransactionId, job: &JobContext) -> Result<()> {
    let item = items::find(engine, id)?;
    pending_journal(item.root(), transaction)?;
    // A record that cannot be read is given up with the update.
    let pending = intent::load(engine, transaction)
        .inspect_err(|error| tracing::warn!(%error, "the record of an update cannot be read"))
        .unwrap_or_default();
    let _serving = sharing::pause_serving(engine, id);
    let _disk = job.disk()?;
    udm_transactions::restore(item.root(), &job.ctx)?;
    if let Some(pending) = &pending {
        intent::remove_made(item.root(), pending.intent.made_folder.as_deref());
    }
    match pending {
        Some(pending) => intent::step_back(engine, id, transaction, pending.base, &pending.intent),
        None => intent::discard(engine, transaction),
    }
    finished(engine, id);
    Ok(())
}

fn finished(engine: &Inner, id: CollectionId) {
    items::observe::job_finished(engine, Some(id));
    items::content_changed(engine, id);
    keeping::copy::recorded(engine, id);
    engine.jobs.background.submit(Task::Compare(id));
}

/// What [`udm_transactions::resume`] reads from: the patch and the store, and
/// other devices for what neither has.
struct Fetching<'a> {
    engine: &'a Inner,
    collection: CollectionId,
    peers: Vec<PeerRef>,
    transaction: TransactionId,
    sources: Sources,
    /// What other devices can have; `None` if that is not known.
    blocks: Option<HashSet<ContentHash>>,
    job: &'a JobContext,
    /// Given back while waiting for other devices, which can take hours.
    disk: Mutex<Option<DiskPermit<'a>>>,
}

impl BlobSource for Fetching<'_> {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.sources.contains(blob)
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        self.sources.read(blob)
    }

    fn prepare(&self, blobs: &[BlobRef], _ctx: &OpContext) -> Result<()> {
        let not_in_patch = blobs.iter().filter(|blob| !self.sources.in_patch(blob)).copied().collect();
        let missing = self.sources.store.missing(not_in_patch)?;
        if missing.is_empty() {
            return Ok(());
        }
        // Asking for differences would only wait for what nobody has.
        if self.blocks.as_ref().is_some_and(|blocks| missing.iter().any(|blob| !blocks.contains(&blob.hash))) {
            return Err(Error::new(ErrorKind::MissingData, "the patch file is needed to finish this update"));
        }
        drop(self.disk.lock().take());
        let landing = self.sources.store.sink(Owner::Transaction(self.transaction));
        sources::download(self.engine, Some(self.collection), &self.peers, &missing, landing, self.job)?;
        *self.disk.lock() = Some(self.job.disk()?);
        Ok(())
    }
}

/// Ends an update whose record cannot be read. Its transaction is over, so the
/// folder is whole: what that holds becomes the version of the item, and what
/// was saved of the one before is kept with it.
fn adopt(engine: &Arc<Inner>, item: &ItemRecord, transaction: TransactionId, job: &JobContext) -> Result<()> {
    let id = item.id();
    let before = item.installation.base_build;
    // A first installation can have stopped before there was anything.
    if before.is_some() || items::observe::has_content(item) {
        items::scan::record(engine, id, job)?;
        if let Some(folder) = items::applied(engine, &items::find(engine, id)?)? {
            keeping::settle(engine, id, transaction, before, true, &folder)?;
        }
    }
    intent::discard(engine, transaction);
    finished(engine, id);
    Ok(())
}

fn continue_item(engine: &Arc<Inner>, id: CollectionId, transaction: TransactionId, job: &JobContext) -> Result<()> {
    let item = items::find(engine, id)?;
    let unreadable = intent::unreadable(engine, id)?.iter().any(|(unreadable, _)| *unreadable == transaction);
    if unreadable && !items::needs_recovery(engine, &item) {
        return adopt(engine, &item, transaction, job);
    }
    let journal = pending_journal(item.root(), transaction)?;
    let pending = intent::load(engine, transaction)?;
    let lists = pending.as_ref().map(|pending| file_lists(engine, &item, pending)).transpose()?.flatten();
    let store = engine.store()?;
    let history: Option<Arc<dyn BlobSink>> = match (&pending, &lists) {
        _ if !journal.needs_history => None,
        (Some(pending), Some(lists)) => {
            // Other files than the update's may not be as recorded. Only what the
            // folder loses for good is offered to the history, so it need not
            // know what stays.
            let nothing = Manifest::empty(lists.applied.chunking);
            let change = keeping::Change {
                item: &item,
                transaction,
                new_base: &lists.base,
                new_applied: &nothing,
                new_gave: &lists.given,
                keep_previous: pending.intent.keep_previous,
            };
            keeping::history_sink(engine, &change)?
        }
        _ => None,
    };
    // Nothing in particular is known to be needed, so all of it is stored.
    let history = history.or_else(|| {
        journal.needs_history.then(|| Arc::new(store.sink(Owner::Transaction(transaction))) as Arc<dyn BlobSink>)
    });
    let patch = open_patch(pending.as_ref().and_then(|pending| pending.intent.patch.as_deref()));
    let wanted = pending.as_ref().map_or(journal.target, |pending| pending.base);
    let blobs = Fetching {
        engine,
        collection: id,
        peers: sharing::sources(engine, id, wanted)?,
        transaction,
        sources: Sources { patch, store },
        blocks: lists.as_ref().map(|lists| chunk_set(&lists.applied)),
        job,
        disk: Mutex::new(Some(job.disk()?)),
    };
    let serving = sharing::pause_serving(engine, id);
    let report = udm_transactions::resume(item.root(), &blobs, history.as_deref(), &job.ctx)?;
    if let Some(lists) = &lists {
        items::scan::remember_written(engine, item.root(), &lists.applied, &report.verified);
    }
    items::observe::job_finished(engine, Some(id));
    match (pending, lists) {
        (Some(pending), Some(Lists { base, applied, given })) => {
            let before = items::applied(engine, &item)?;
            let found = items::scan::read_folder(engine, &item, &job.ctx)?;
            drop(blobs);
            let beside = notes::beside(&found, before.as_deref(), &applied, &report.kept_copies);
            let folder = managed_base(&found, before.as_deref(), &applied)?;
            let done = Done { base, applied, given, beside, serving: Some(serving) };
            install::record(engine, id, transaction, &pending.intent, done, &folder, job)?;
        }
        // Whatever the folder holds now is its version.
        _ => {
            drop(blobs);
            items::scan::record(engine, id, job)?;
        }
    }
    finished(engine, id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::{TEST_CHUNKING, Tree};

    use super::*;
    use crate::testing::TestEngine;

    #[test]
    fn only_downloads_outlive_the_app() {
        let mut t = TestEngine::new();
        let tree = Tree::new().file("a", "1");
        let id = t.add(&t.folder("App", &tree));
        let target = tree.manifest(TEST_CHUNKING).build_id();
        let (download, nothing) = (TransactionId::new(), TransactionId::new());
        for transaction in [download, nothing] {
            crate::update::leave_download(t.inner(), id, transaction, target);
        }
        // The app died before it had changed or fetched anything.
        let mut early = intent::load(t.inner(), nothing).unwrap().unwrap().intent;
        early.has_downloads = false;
        intent::save(t.inner(), id, nothing, target, &early).unwrap();
        t.reopen();
        let left = intent::of_item(t.inner(), id).unwrap();
        assert_eq!(left.iter().map(|pending| pending.transaction).collect::<Vec<_>>(), [download]);
    }

    #[test]
    fn most_files_tell_whether_a_transaction_finished() {
        let list = |files: &[(&str, &str)]| {
            files.iter().fold(Tree::new(), |tree, (path, content)| tree.file(path, *content)).manifest(TEST_CHUNKING)
        };
        let before = list(&[("a", "1"), ("b", "1"), ("gone", "1"), ("same", "s")]);
        let after = list(&[("a", "2"), ("b", "2"), ("new", "2"), ("same", "s")]);
        let witnesses = intent::witnesses(&before, &after);
        let finished = |found: &[(&str, &str)]| has_finished(&witnesses, &list(found));
        assert!(finished(&[("a", "2"), ("b", "2"), ("new", "2"), ("same", "s")]));
        assert!(finished(&[("a", "mine"), ("b", "2"), ("new", "2"), ("same", "mine")]));
        assert!(finished(&[("a", "1"), ("b", "2"), ("new", "2"), ("same", "s")]), "one file was put back since");
        assert!(!finished(&[("a", "1"), ("b", "1"), ("gone", "1"), ("same", "s")]));
        assert!(!finished(&[("a", "mine"), ("b", "1"), ("gone", "1"), ("same", "s"), ("own", "x")]));
        let first = intent::witnesses(&list(&[]), &after);
        assert!(!has_finished(&first, &list(&[])), "a first installation that did not begin");
        assert!(has_finished(&intent::witnesses(&after, &after), &after), "only another profile, with the same files");
    }
}
