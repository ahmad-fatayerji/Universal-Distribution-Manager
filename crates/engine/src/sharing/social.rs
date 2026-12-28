//! How two devices tell each other about offers: each sends everything it has to
//! say to the other (`wire::Social`), which replaces what it said before. So a
//! message that is lost, repeated or late changes nothing, and nothing has to be
//! queued for somebody who is away.
//!
//! What a device is told is decided here, for that device alone: the offers made
//! to it, the answers to its own offers, and the installed versions of items the
//! two share. The answers of others never leave their sender.
//!
//! All locks here are leaves.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use udm_api::{Event, JobInfo, JobState, UpdateSource};
use udm_core::{CollectionId, ContentHash, DeviceId, Error, ErrorKind, OfferId, Phase, Result};

use super::ledger::{Installed, Received};
use super::node::{self, Running};
use super::wire::{self, Reply, Request, Social, WireAnswer, WireOffer};
use super::worker::Task;
use super::{book, exchange, facts, ledger, offers};
use crate::{Inner, items, jobs, now_unix, versions};

/// Messages taken from one device in [`WINDOW`]; what is said beyond that is
/// asked for again later.
const PER_WINDOW: u32 = 60;
const WINDOW: Duration = Duration::from_secs(10);
/// A progress is not sent more often than this.
const BETWEEN: Duration = Duration::from_secs(1);
/// The same for [`Event::OffersChanged`].
const EVENTS: Duration = Duration::from_millis(500);
/// How old the time something was heard may get while nothing changes.
const FRESH: i64 = 60;

#[derive(Default)]
pub(super) struct State {
    epoch: OnceLock<u64>,
    count: AtomicU64,
    /// Newest message of each device in this run.
    heard: Mutex<HashMap<DeviceId, (u64, u64)>>,
    rates: Mutex<HashMap<DeviceId, (Instant, u32)>>,
    /// Devices whose app does not understand any of this.
    old: Mutex<HashSet<DeviceId>>,
    /// What each device was told last, and when.
    told: Mutex<HashMap<DeviceId, (ContentHash, Instant)>>,
    /// Something that others are told may be different now.
    dirty: AtomicBool,
    fetching: AtomicBool,
    /// When the UI was last told, and whether it has to be told again.
    events: Mutex<(Option<Instant>, bool)>,
}

impl State {
    pub(super) fn is_old(&self, device: DeviceId) -> bool {
        self.old.lock().contains(&device)
    }

    pub(super) fn gone(&self, device: DeviceId) {
        self.told.lock().remove(&device);
        // Its app may have been updated when it comes back.
        self.old.lock().remove(&device);
    }

    pub(super) fn outdated(&self) {
        self.dirty.store(true, Ordering::Release);
    }

    fn allowed(&self, device: DeviceId) -> bool {
        let mut rates = self.rates.lock();
        let (since, count) = rates.entry(device).or_insert((Instant::now(), 0));
        if since.elapsed() >= WINDOW {
            (*since, *count) = (Instant::now(), 0);
        }
        *count += 1;
        *count <= PER_WINDOW
    }
}

/// Offers or what became of them changed.
pub(super) fn changed(engine: &Inner) {
    engine.sharing.social.outdated();
    notify(engine, false);
}

/// Tells the UI, or notes that it has to be told in a moment.
fn notify(engine: &Inner, only_pending: bool) {
    let now = {
        let mut events = engine.sharing.social.events.lock();
        let (last, pending) = &mut *events;
        *pending |= !only_pending;
        // Without the worker's clock nothing would be said later.
        let due = !engine.config.background || last.is_none_or(|last| last.elapsed() >= EVENTS);
        let now = due && *pending;
        if now {
            (*last, *pending) = (Some(Instant::now()), false);
        }
        now
    };
    if now {
        engine.emit(Event::OffersChanged);
    }
}

/// Has a device told what is new, now or when it can be reached.
pub(super) fn tell(engine: &Inner, device: DeviceId) {
    engine.sharing.queue.soon(device);
    let connected = node::running(engine).is_some_and(|running| node::is_connected(&running, device));
    engine.sharing.queue.push(if connected { Task::Social(device) } else { Task::Call(device) });
}

/// The installs that are under way.
pub(super) fn downloads(engine: &Inner) -> Vec<JobInfo> {
    let mut jobs = jobs::list(engine);
    jobs.retain(|job| job.state.is_active() && job.update.is_some());
    jobs
}

fn is_for(job: &JobInfo, offer: &Received) -> bool {
    let wanted = UpdateSource::Version { item: offer.collection, build: offer.build };
    job.update.as_ref().is_some_and(|update| update.source == wanted)
}

/// What became of an offer made to this device, from what really happened here.
pub(super) fn observe(engine: &Inner, offer: &Received, jobs: &[JobInfo]) -> Result<WireAnswer> {
    if let Some(job) = jobs.iter().find(|job| is_for(job, offer)) {
        let total = job.update.as_ref().map_or(0, |update| update.download_bytes);
        let done = match &job.state {
            JobState::Running(live) | JobState::Paused(live) => match live.progress.phase {
                Phase::Downloading => live.progress.done_bytes.min(total),
                Phase::Discovering | Phase::Scanning | Phase::Planning => 0,
                _ => total,
            },
            _ => 0,
        };
        return Ok(WireAnswer::Getting { done, total });
    }
    let installed =
        items::lookup(engine, offer.collection)?.is_some_and(|item| item.installation.base_build == Some(offer.build));
    // That it was here before the offer says which version is installed, which
    // the user may not want to tell.
    let tellable = !offer.had_before || engine.settings()?.tell_installed_version;
    Ok(if offer.had || installed && tellable {
        WireAnswer::HasIt
    } else if offer.not_now {
        WireAnswer::NotNow
    } else {
        WireAnswer::Received
    })
}

/// Everything `device` is told, without the number of the message.
pub(super) fn snapshot(engine: &Inner, device: DeviceId) -> Result<Social> {
    let current = facts(engine)?;
    let mut social = Social::default();
    if !current.is_known(device) || !current.enabled {
        return Ok(social);
    }
    let (sent, received) = ledger(engine).read(|ledger| {
        let sent = ledger.sent.iter().rev().filter(|sent| sent.people(&current).contains(&device));
        let sent = sent.take(wire::MAX_OFFERS).map(|sent| WireOffer {
            id: sent.id,
            collection: sent.collection,
            build: sent.build,
            text: sent.text.clone(),
        });
        let received = ledger.received.iter().rev().filter(|offer| offer.from == device);
        (sent.collect::<Vec<_>>(), received.take(wire::MAX_OFFERS).cloned().collect::<Vec<_>>())
    })?;
    social.offers = sent;
    let jobs = downloads(engine);
    for offer in &received {
        let answer = observe(engine, offer, &jobs)?;
        latch(engine, offer.id, answer)?;
        social.answers.push((offer.theirs, answer));
    }
    if engine.settings()?.tell_installed_version {
        // An offer gives one version; which one is installed here stays out of
        // it.
        let mut shared = current.shared_with(device);
        shared.retain(|id| current.only(device, *id).is_none());
        let offered = book(engine).read(|records| records.offered.get(&device).cloned().unwrap_or_default())?;
        shared.extend(offered);
        shared.sort_unstable();
        shared.dedup();
        for id in shared {
            if social.versions.len() == wire::MAX_VERSIONS {
                break;
            }
            if current.concerns(device, id)
                && let Some(build) = installed(engine, id)?
            {
                social.versions.push((id, build));
            }
        }
    }
    Ok(social)
}

/// The version of an item that is installed, unless its folder has changed since.
fn installed(engine: &Inner, id: CollectionId) -> Result<Option<udm_core::BuildId>> {
    let Some(item) = items::lookup(engine, id)?.filter(|item| item.is_present()) else { return Ok(None) };
    let unchanged = versions::measure::folder_content(engine, Some(&item)) == item.installation.applied_build;
    Ok(item.installation.base_build.filter(|_| unchanged))
}

/// Keeps what must not be forgotten: that it was installed once, and that a
/// "not now" ended when the user started to get it.
fn latch(engine: &Inner, id: OfferId, answer: WireAnswer) -> Result<()> {
    ledger(engine).change_if_different(|ledger| {
        if let Some(offer) = ledger.received.iter_mut().find(|offer| offer.id == id) {
            offer.had |= answer == WireAnswer::HasIt;
            offer.not_now &= !matches!(answer, WireAnswer::Getting { .. });
        }
    })
}

fn sequence(engine: &Inner) -> Result<(u64, u64)> {
    let state = &engine.sharing.social;
    let epoch = match state.epoch.get() {
        Some(epoch) => *epoch,
        None => {
            // Later than the run before, also if the clock was set back.
            let now = u64::try_from(now_unix()).unwrap_or(0);
            let epoch = ledger(engine).change(|ledger| {
                ledger.epoch = now.max(ledger.epoch + 1);
                ledger.epoch
            })?;
            *state.epoch.get_or_init(|| epoch)
        }
    };
    Ok((epoch, state.count.fetch_add(1, Ordering::Relaxed) + 1))
}

fn digest(social: &Social) -> Result<ContentHash> {
    let said = postcard::to_allocvec(&(&social.offers, &social.versions, &social.answers));
    Ok(ContentHash::of(&said.map_err(|e| Error::internal(e.to_string()))?))
}

/// The snapshot for a message that is about to be sent, noted as told.
fn outgoing(engine: &Inner, device: DeviceId) -> Result<Social> {
    let mut social = snapshot(engine, device)?;
    engine.sharing.social.told.lock().insert(device, (digest(&social)?, Instant::now()));
    social.sequence = sequence(engine)?;
    Ok(social)
}

/// Takes in what a device says. Returns whether it offers something new.
fn apply(engine: &Inner, device: DeviceId, social: Social) -> Result<bool> {
    let state = &engine.sharing.social;
    state.old.lock().remove(&device);
    let current = facts(engine)?;
    if !current.is_known(device) {
        return Ok(false);
    }
    let before = ledger(engine).read(|ledger| ledger.heard.get(&device).copied())?;
    {
        let mut heard = state.heard.lock();
        if heard.get(&device).copied().or(before).is_some_and(|last| social.sequence <= last) {
            return Ok(false);
        }
        heard.insert(device, social.sequence);
    }
    let wanted: Vec<WireOffer> =
        social.offers.into_iter().filter(|offer| current.concerns(device, offer.collection)).collect();
    let mut had_before = HashSet::new();
    for offer in &wanted {
        let here = items::lookup(engine, offer.collection)?;
        if here.is_some_and(|item| item.installation.base_build == Some(offer.build)) {
            had_before.insert(offer.id);
        }
    }
    let now = now_unix();
    let answers: HashMap<OfferId, WireAnswer> = social.answers.into_iter().collect();
    let mut versions_heard = HashMap::new();
    for (collection, build) in social.versions {
        if current.concerns(device, collection) && engine.db.collection(collection)?.is_some() {
            versions_heard.insert(collection, build);
        }
    }
    let (new, offers_changed, versions_changed) = ledger(engine).change_if_different(|ledger| {
        let before = (ledger.received.clone(), ledger.sent.clone());
        // What it offers now, keeping what is remembered about offers seen.
        let mut new = false;
        let mine: Vec<Received> = wanted
            .iter()
            .map(|offer| {
                let known = ledger.received.iter().find(|seen| seen.from == device && seen.theirs == offer.id);
                match known.filter(|seen| seen.collection == offer.collection && seen.build == offer.build) {
                    Some(seen) => seen.clone(),
                    None => {
                        new = true;
                        Received {
                            id: OfferId::new(),
                            theirs: offer.id,
                            from: device,
                            collection: offer.collection,
                            build: offer.build,
                            text: wire::clean_text(&offer.text),
                            received: now,
                            had_before: had_before.contains(&offer.id),
                            had: false,
                            not_now: false,
                            announced: false,
                        }
                    }
                }
            })
            .collect();
        let others = ledger.received.iter().filter(|seen| seen.from != device).cloned();
        let mut received: Vec<Received> = others.chain(mine.into_iter().rev()).collect();
        received.sort_by_key(|offer| offer.received);
        ledger.received = received;
        // Only a device itself says what it did.
        for sent in &mut ledger.sent {
            if let Some(&answer) = answers.get(&sent.id)
                && sent.people(&current).contains(&device)
            {
                let entry = sent.answers.entry(device).or_insert((answer, now));
                if entry.0 != answer || now - entry.1 >= FRESH {
                    *entry = (answer, now);
                }
            }
        }
        let mut versions_changed = false;
        ledger.versions.retain(|(of, collection), _| {
            let kept = *of != device || versions_heard.contains_key(collection);
            versions_changed |= !kept;
            kept
        });
        for (&collection, &build) in &versions_heard {
            let entry = ledger.versions.entry((device, collection));
            let entry = entry.and_modify(|known| {
                versions_changed |= known.build != build;
                if known.build != build || now - known.heard >= FRESH {
                    *known = Installed { build, heard: now };
                }
            });
            entry.or_insert_with(|| {
                versions_changed = true;
                Installed { build, heard: now }
            });
        }
        let offers_changed = before != (ledger.received.clone(), ledger.sent.clone());
        if offers_changed || versions_changed {
            ledger.heard.insert(device, social.sequence);
        }
        (new, offers_changed, versions_changed)
    })?;
    if offers_changed {
        offers::sweep(engine)?;
        notify(engine, false);
    }
    if versions_changed {
        engine.emit(Event::SharingChanged);
    }
    Ok(new)
}

/// The answering side.
pub(super) fn answer(engine: &Arc<Inner>, device: DeviceId, social: Social) -> Result<Reply> {
    if !engine.sharing.social.allowed(device) {
        return Ok(Reply::Later);
    }
    let undescribed = |id| engine.db.collection(id).map(|found| found.is_none());
    let mut unknown = false;
    for offer in &social.offers {
        unknown |= undescribed(offer.collection)?;
    }
    if apply(engine, device, social)? && unknown {
        engine.sharing.queue.push(Task::Refresh(device));
    }
    announce_arrivals(engine)?;
    Ok(Reply::Social(outgoing(engine, device)?))
}

/// Tells a connected device everything and takes in what it says in return.
pub(super) fn send(engine: &Inner, running: &Running, device: DeviceId) -> Result<()> {
    if engine.config.without_offers || engine.sharing.social.is_old(device) || !facts(engine)?.is_known(device) {
        return Ok(());
    }
    let request = wire::encode(&Request::Social(outgoing(engine, device)?))?;
    let result = running.node.sync(device, request).and_then(|reply| wire::reply(&reply));
    let failed = match result {
        Ok(Reply::Social(theirs)) => {
            if apply(engine, device, theirs)? {
                // They do not know yet that it arrived.
                engine.sharing.queue.push(Task::Social(device));
            }
            return announce_arrivals(engine);
        }
        Ok(Reply::Later) => Error::new(ErrorKind::Busy, "the other device asks to wait"),
        Ok(_) => Error::malformed("the other device answered something else"),
        // An app from before this answers that it could not. One that is gone
        // does not answer what it has always understood, either.
        Err(error) if error.kind() == ErrorKind::Network && exchange::tell(running, device).is_ok() => {
            engine.sharing.social.old.lock().insert(device);
            changed(engine);
            return Ok(());
        }
        Err(error) => error,
    };
    engine.sharing.social.told.lock().remove(&device);
    Err(failed)
}

/// Says once that an offer has arrived, as soon as there is something to show.
pub(super) fn announce_arrivals(engine: &Inner) -> Result<()> {
    let waiting = ledger(engine).read(|ledger| {
        let waiting = ledger.received.iter().filter(|offer| !offer.announced);
        waiting.cloned().collect::<Vec<_>>()
    })?;
    for offer in waiting {
        let Some(collection) = engine.db.collection(offer.collection)? else { continue };
        if engine.db.known_version(offer.collection, offer.build)?.is_none() {
            continue;
        }
        let first = ledger(engine).change_if_different(|ledger| {
            let found = ledger.received.iter_mut().find(|seen| seen.id == offer.id);
            found.is_some_and(|seen| !std::mem::replace(&mut seen.announced, true))
        })?;
        if first {
            let from = versions::device_name(engine, offer.from)?;
            engine.emit(Event::OfferReceived { offer: offer.id, from, name: collection.name });
            changed(engine);
        }
    }
    Ok(())
}

/// Called every moment while the app stays open: sends what has become
/// different, and tells the UI about the progress of what is being fetched.
pub(super) fn tick(engine: &Inner, running: &Running) -> Result<()> {
    let state = &engine.sharing.social;
    notify(engine, true);
    let received = ledger(engine).read(|ledger| ledger.received.clone())?;
    let fetching = !received.is_empty() && {
        let jobs = downloads(engine);
        received.iter().any(|offer| jobs.iter().any(|job| is_for(job, offer)))
    };
    // Once more after the last one, which says how it ended.
    let ended = state.fetching.swap(fetching, Ordering::AcqRel);
    if fetching || ended {
        notify(engine, false);
    }
    if !state.dirty.swap(false, Ordering::AcqRel) && !fetching && !ended {
        return Ok(());
    }
    for device in facts(engine)?.contacts() {
        if !node::is_connected(running, device) || state.is_old(device) {
            continue;
        }
        let told = state.told.lock().get(&device).copied();
        if told.is_some_and(|(_, at)| at.elapsed() < BETWEEN) {
            state.outdated();
        } else if told.map(|(hash, _)| hash) != Some(digest(&snapshot(engine, device)?)?) {
            engine.sharing.queue.push(Task::Social(device));
        }
    }
    Ok(())
}
