//! Noticing that a folder no longer holds what was installed.
//!
//! The watcher reports that a folder changed and has settled; the folder is
//! then compared by a scan that reads only changed files and records nothing.
//! A comparison gives way to any job that wants the folder and is repeated
//! afterwards.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use udm_api::Event;
use udm_core::{CollectionId, Manifest, RelPath, Result};
use udm_integrations::{FolderWatcher, WatchEvent};

use super::memory::OnDisk;
use super::{ItemRecord, applied, changes, content_changed, lookup, needs_recovery, notes, records, scan};
use crate::jobs::{self, Task};
use crate::{Inner, keeping};

/// Starts watching every item and compares each with what was installed.
pub(crate) fn start(engine: &Arc<Inner>) -> Result<()> {
    if !engine.config.background {
        return Ok(());
    }
    // Weak, because the engine owns the watcher.
    let weak = Arc::downgrade(engine);
    let watcher = FolderWatcher::new(engine.config.watch, move |event| {
        if let Some(engine) = weak.upgrade() {
            reported(&engine, &event);
        }
    })?;
    *engine.items.watcher.lock() = Some(Arc::new(watcher));
    for item in records(engine)? {
        watch(engine, &item);
        if item.installation.applied_build.is_some() {
            engine.jobs.background.submit(Task::Compare(item.id()));
        } else if has_content(&item) {
            // Its first scan was cancelled, failed or cut short.
            scan::start(engine, &item);
        }
    }
    Ok(())
}

/// Whether there is anything to scan. A shared item that waits for its first
/// install has an empty folder or none.
pub(crate) fn has_content(item: &ItemRecord) -> bool {
    item.is_present()
        && (item.single_file().is_some()
            || std::fs::read_dir(item.root()).is_ok_and(|mut entries| entries.next().is_some()))
}

pub(crate) fn stop(engine: &Inner) {
    let watcher = engine.items.watcher.lock().take();
    // Dropping waits for its thread, which must not be done under the lock.
    drop(watcher);
}

fn watcher(engine: &Inner) -> Option<Arc<FolderWatcher>> {
    engine.items.watcher.lock().clone()
}

/// Watches the item's folder or file with its current rules, also while it is
/// not there.
pub(crate) fn watch(engine: &Inner, item: &ItemRecord) {
    let Some(watcher) = watcher(engine) else { return };
    unwatch(engine, item.id());
    let path = item.path();
    let single_file = item.single_file().is_some();
    // A single file needs no rules.
    // The rules are enough: files that a version has in spite of them would have
    // to be loaded for every item at every start, and what happens to them is
    // noticed at the next comparison.
    let scope = if single_file { Ok(None) } else { item.rules().map(Some) };
    engine.items.watched.lock().insert(path.clone(), item.id());
    if let Err(error) = scope.and_then(|scope| watcher.watch_even_if_missing(&path, single_file, scope)) {
        tracing::warn!(%error, "a folder is not being watched");
    }
}

pub(crate) fn unwatch(engine: &Inner, id: CollectionId) {
    let Some(watcher) = watcher(engine) else { return };
    let mut paths: Vec<PathBuf> = Vec::new();
    engine.items.watched.lock().retain(|path, item| {
        if *item == id {
            paths.push(path.clone());
        }
        *item != id
    });
    for path in paths {
        watcher.unwatch(&path);
    }
}

fn reported(engine: &Inner, event: &WatchEvent) {
    let (WatchEvent::Changed(path) | WatchEvent::Settled(path) | WatchEvent::Removed(path)) = event;
    let Some(id) = engine.items.watched.lock().get(path).copied() else { return };
    match event {
        // A folder that disappears is reported as removed, one that comes back
        // as changed.
        WatchEvent::Removed(_) => {
            engine.items.with(id, |memory| memory.gone = true);
            content_changed(engine, id);
        }
        WatchEvent::Changed(_) => engine.emit(Event::ItemChanged(id)),
        WatchEvent::Settled(_) => engine.jobs.background.submit(Task::Compare(id)),
    }
}

/// Forgets what a job may have changed, before its end is announced.
pub(crate) fn job_finished(engine: &Inner, id: Option<CollectionId>) {
    engine.items.recheck_interrupted(id);
}

/// Repeats the comparisons that found their folder in use.
pub(crate) fn compare_stale(engine: &Inner) {
    for id in engine.items.take_stale() {
        engine.jobs.background.submit(Task::Compare(id));
    }
}

/// Reads what changed since the last scan, notes whether the folder still holds
/// the installed version and returns what it does hold. While something else has
/// the folder this is put off.
pub(crate) fn compare(engine: &Arc<Inner>, id: CollectionId) -> Result<Option<Arc<Manifest>>> {
    let Some(item) = lookup(engine, id)? else { return Ok(None) };
    let put_off = || engine.items.with(id, |memory| memory.stale = true);
    let Some(hold) = jobs::hold(engine, item.root()) else {
        put_off();
        // It may have been freed just now, too early to see that. Letting go of
        // a folder repeats what was put off.
        drop(jobs::hold(engine, item.root()));
        return Ok(None);
    };
    // Again, now that nothing else changes it.
    let Some(item) = lookup(engine, id)? else { return Ok(None) };
    if item.installation.applied_build.is_none() || !item.is_present() || needs_recovery(engine, &item) {
        return Ok(None);
    }
    match scan::read_folder(engine, &item, &hold.context()) {
        Ok(found) => {
            drop(hold);
            if engine.items.with(id, |memory| std::mem::take(&mut memory.gone)) {
                // It can be used again, even if nothing in it is different.
                content_changed(engine, id);
            }
            Ok(Some(found))
        }
        Err(error) if error.is_cancelled() => {
            put_off();
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Compares what a scan `found` in the item's folder with what was installed,
/// and tells everybody if that is news.
pub(super) fn note(engine: &Inner, item: &ItemRecord, found: &Manifest) -> Result<()> {
    let Some(installed) = applied(engine, item)? else { return Ok(()) };
    let own = notes::own_files(engine, item.installation.id, installed.build_id());
    if holds(&installed, found, &own) {
        scan::recut(engine, item, &installed, found)?;
        set_on_disk(engine, item, OnDisk::Installed);
    } else {
        let installation = &item.installation;
        // What differs can change while the folder stays changed.
        let mut news = false;
        if let Some(applied) = installation.applied_build {
            let differs = changes::between(&installed, found, &own);
            news = notes::differs(engine, installation.id, applied).as_ref() != Some(&differs);
            notes::set_differs(engine, installation.id, Some((applied, differs)));
        }
        let before = on_disk(engine, item);
        set_on_disk(engine, item, OnDisk::Changed(Some(found.build_id())));
        if news && before == on_disk(engine, item) {
            engine.emit(Event::ItemChanged(item.id()));
        }
    }
    Ok(())
}

/// After add-ons were switched in a folder in which other files had changed:
/// those are as they were, so the folder still is not what is recorded. `now` is
/// what it holds.
pub(crate) fn still_changed(engine: &Inner, id: CollectionId, now: Manifest) -> Result<()> {
    let Some(item) = lookup(engine, id)? else { return Ok(()) };
    // As after a scan: what can be restored and offered is told from this list.
    let now = Arc::new(now);
    engine.items.manifests.lock().put(now.build_id(), item.installation.chunking, now.clone());
    note(engine, &item, &now)
}

pub(super) fn set_on_disk(engine: &Inner, item: &ItemRecord, now: OnDisk) {
    let before = on_disk(engine, item);
    if before == now {
        if now == OnDisk::Installed {
            keeping::copy::found_unchanged(engine, item.id());
        }
        return;
    }
    engine.items.with(item.id(), |memory| memory.on_disk = Some(now));
    if now == OnDisk::Installed {
        notes::set_differs(engine, item.installation.id, None);
    }
    if let Some(applied) = item.installation.applied_build {
        notes::set_changed(engine, item.installation.id, applied, now != OnDisk::Installed);
    }
    content_changed(engine, item.id());
    if now == OnDisk::Installed {
        // A safety copy may have stopped at what was different.
        keeping::copy::recorded(engine, item.id());
    }
}

/// What the folder holds as far as is known, at first from the last run.
pub(crate) fn on_disk(engine: &Inner, item: &ItemRecord) -> OnDisk {
    if let Some(known) = engine.items.with(item.id(), |memory| memory.on_disk) {
        return known;
    }
    let installation = &item.installation;
    let changed = installation.applied_build.is_some_and(|build| notes::was_changed(engine, installation.id, build));
    let found = if changed { OnDisk::Changed(None) } else { OnDisk::Installed };
    engine.items.with(item.id(), |memory| *memory.on_disk.get_or_insert(found))
}

/// Every installed file is there unchanged, and beside them are only files that
/// are known to be the user's own.
pub(super) fn holds(installed: &Manifest, found: &Manifest, own: &HashSet<RelPath>) -> bool {
    let mut others = found.files.iter().peekable();
    let is_own = |path: &RelPath| own.contains(path);
    // Both lists are sorted by path.
    for file in &installed.files {
        while let Some(other) = others.next_if(|other| other.path < file.path) {
            if !is_own(&other.path) {
                return false;
            }
        }
        if others.next_if(|other| other.path == file.path).is_none_or(|now| now.hash != file.hash) {
            return false;
        }
    }
    others.all(|other| is_own(&other.path))
}
