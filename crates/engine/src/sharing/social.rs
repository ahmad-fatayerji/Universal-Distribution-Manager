//! How two devices tell each other about offers: each sends everything it has to
//! say to the other (`wire::Social`), which replaces what it said before. So a
//! message that is lost, repeated or late changes nothing, and nothing has to be
//! queued for somebody who is away.
//!
//! What a device is told is decided here, for that device alone: the offers made
//! to it, the answers to its own offers, and the installed versions of items the
//! two share. The answers of others never leave their sender, and claiming to
//! offer or to have something teaches nobody what is on this device.
//!
//! All locks here are leaves.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use udm_api::{Event, JobInfo, JobState, UpdateSource};
use udm_core::{BuildId, CollectionId, ContentHash, DeviceId, Error, ErrorKind, OfferId, Phase, Result};

use super::facts::Facts;
use super::ledger::{Installed, Received};
use super::node::{self, Running};
use super::wire::{self, Reply, Request, Social, WireAnswer, WireOffer};
use super::worker::Task;
use super::{book, exchange, facts, ledger, newest, offers, serve};
use crate::items::ItemRecord;
use crate::{Inner, items, jobs, now_unix, versions};

/// Messages taken from one device in a while; what is said beyond that is asked
/// for again later.
pub(super) const MESSAGES: (u32, Duration) = (30, Duration::from_secs(10));
/// How often one device may have the user told that an offer arrived. Others
/// are only listed.
const NOTES: (u32, Duration) = (8, Duration::from_secs(600));
/// A progress is not sent more often than this.
const BETWEEN: Duration = Duration::from_secs(1);
/// The same for [`Event::OffersChanged`].
const EVENTS: Duration = Duration::from_millis(500);
/// How old the time something was heard may get while nothing changes, in
/// seconds.
const FRESH: u64 = 60;
/// Offers kept from one member of a group who is no friend, and from all of
/// them together. Friends are chosen by the user; members are not.
const MEMBER_OFFERS: usize = 32;
const ALL_MEMBER_OFFERS: usize = 1024;
/// Installed versions kept of everybody who is no friend.
const ALL_MEMBER_VERSIONS: usize = 16_384;
/// How long it is remembered what the user said to an offer that its sender does
/// not mention any more. It is not shown meanwhile. If it comes back this soon
/// it was left out or taken back by mistake, and is no news to anybody; later it
/// is an offer like any other.
const MISSING_FOR: Duration = Duration::from_secs(600);
/// Offers remembered like that at once; the oldest give way.
const MAX_MISSING: usize = 256;

/// Counts what each device does in a while.
#[derive(Default)]
struct Rate(Mutex<HashMap<DeviceId, (Instant, u32)>>);

impl Rate {
    fn allows(&self, device: DeviceId, (most, window): (u32, Duration)) -> bool {
        let mut counts = self.0.lock();
        let (since, count) = counts.entry(device).or_insert((Instant::now(), 0));
        if since.elapsed() >= window {
            (*since, *count) = (Instant::now(), 0);
        }
        *count = count.saturating_add(1);
        *count <= most
    }
}

/// What a device was told last.
#[derive(Debug, Clone, Copy)]
struct Told {
    /// The number of the message.
    number: u64,
    digest: ContentHash,
    at: Instant,
}

/// An offer that its sender does not mention any more.
struct Missing {
    offer: Received,
    until: Instant,
}

pub(super) struct State {
    /// Tells the messages of this run from those of others.
    run: u64,
    count: AtomicU64,
    /// Run and number of the newest message of each device since it connected.
    heard: Mutex<HashMap<DeviceId, (u64, u64)>>,
    messages: Rate,
    notes: Rate,
    /// Devices whose app did not understand any of this when they were last
    /// here, and whether that is the present connection.
    old: Mutex<HashMap<DeviceId, bool>>,
    told: Mutex<HashMap<DeviceId, Told>>,
    /// Oldest first. Not kept on disk: it is only about the next few minutes.
    missing: Mutex<Vec<Missing>>,
    /// How much of the offers made from here each device said it has fetched.
    progress: Mutex<HashMap<DeviceId, HashMap<OfferId, u64>>>,
    /// Something that others are told may be different now.
    dirty: AtomicBool,
    /// Those who were told something a moment ago: whether that is still true is
    /// looked at when it is not too early to tell them again.
    waiting: Mutex<BTreeSet<DeviceId>>,
    /// Whose offers are being fetched here.
    fetching: Mutex<BTreeSet<DeviceId>>,
    /// When the UI was last told, and whether it has to be told again.
    events: Mutex<(Option<Instant>, bool)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            // Random, and not the time, which may be set back.
            run: OfferId::new().0.as_u64_pair().0,
            count: AtomicU64::new(0),
            heard: Mutex::default(),
            messages: Rate::default(),
            notes: Rate::default(),
            old: Mutex::default(),
            told: Mutex::default(),
            missing: Mutex::default(),
            progress: Mutex::default(),
            dirty: AtomicBool::new(false),
            waiting: Mutex::default(),
            fetching: Mutex::default(),
            events: Mutex::default(),
        }
    }
}

impl State {
    /// Whether the app of this device was too old when it was last here.
    pub(super) fn is_old(&self, device: DeviceId) -> bool {
        self.old.lock().contains_key(&device)
    }

    pub(super) fn gone(&self, device: DeviceId) {
        self.told.lock().remove(&device);
        self.heard.lock().remove(&device);
        // Its app may have been updated when it comes back.
        if let Some(now) = self.old.lock().get_mut(&device) {
            *now = false;
        }
    }

    pub(super) fn outdated(&self) {
        self.dirty.store(true, Ordering::Release);
    }

    /// How much of an offer made from here the device said it has.
    pub(super) fn progress(&self, device: DeviceId, offer: OfferId) -> u64 {
        self.progress.lock().get(&device).and_then(|offers| offers.get(&offer)).copied().unwrap_or(0)
    }

    /// The number of a message that is prepared from now on. It is drawn before
    /// anything is looked up: several can be prepared at once, and one that says
    /// what was true before a change must not count for more than one that was
    /// begun after it.
    pub(super) fn begin(&self) -> u64 {
        self.count.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Completes the message with this number, and notes what it says. The other
    /// device goes by the greatest number, whichever message is ready last.
    ///
    /// Something may have changed since it was prepared, and then have been found
    /// to be what the message before says. So it is looked at once more.
    pub(super) fn says(&self, device: DeviceId, number: u64, social: Social) -> Result<Social> {
        let digest = digest(&social)?;
        let mut told = self.told.lock();
        if told.get(&device).is_none_or(|last| last.number < number) {
            told.insert(device, Told { number, digest, at: Instant::now() });
        }
        drop(told);
        self.waiting.lock().insert(device);
        Ok(Social { run: self.run, number, ..social })
    }

    /// Remembers offers that are not mentioned any more, as far as the user knew
    /// of them.
    fn miss(&self, offers: Vec<Received>) {
        let mut missing = self.missing.lock();
        for offer in offers.into_iter().filter(|offer| offer.announced) {
            missing.retain(|past| past.offer.id != offer.id);
            missing.push(Missing { offer, until: Instant::now() + MISSING_FOR });
        }
        let excess = missing.len().saturating_sub(MAX_MISSING);
        missing.drain(..excess);
    }

    /// One of them that is mentioned again soon enough. It stays remembered: that
    /// it is back may fail to be written down.
    fn is_back(&self, is_it: impl Fn(&Received) -> bool) -> Option<Received> {
        let mut missing = self.missing.lock();
        missing.retain(|past| Instant::now() < past.until);
        missing.iter().map(|past| &past.offer).find(|offer| is_it(offer)).cloned()
    }

    /// As if those that are missing had been for long.
    #[cfg(test)]
    pub(super) fn time_is_up(&self) {
        self.missing.lock().iter_mut().for_each(|past| past.until = Instant::now());
    }

    /// The messages that were begun.
    #[cfg(test)]
    pub(super) fn begun(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(super) fn missing(&self) -> usize {
        self.missing.lock().len()
    }

    /// Whether this message is newer than all before it, of which it is then
    /// one. Only what is said on the present connection counts, and that is said
    /// by the device itself.
    fn is_news(&self, device: DeviceId, social: &Social) -> bool {
        let mut heard = self.heard.lock();
        let last = heard.get(&device);
        let news = last.is_none_or(|(run, number)| *run != social.run || *number < social.number);
        if news {
            heard.insert(device, (social.run, social.number));
        }
        news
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

/// Whether an installation is one of the version that was offered.
fn is_for(job: &JobInfo, offer: &Received) -> bool {
    let wanted = UpdateSource::Version { item: offer.collection, build: offer.build };
    job.update.as_ref().is_some_and(|update| update.source == wanted)
}

/// What happens on this device, looked up once for everybody who is told of it.
pub(super) struct Here<'a> {
    engine: &'a Inner,
    facts: Arc<Facts>,
    /// The user has nothing against others knowing what is installed.
    tells: bool,
    installs: OnceCell<Vec<JobInfo>>,
    items: RefCell<HashMap<CollectionId, Option<ItemRecord>>>,
}

impl<'a> Here<'a> {
    pub(super) fn new(engine: &'a Inner) -> Result<Self> {
        let tells = engine.settings()?.tell_installed_version;
        Ok(Self { engine, facts: facts(engine)?, tells, installs: OnceCell::new(), items: RefCell::default() })
    }

    fn installs(&self) -> &[JobInfo] {
        self.installs.get_or_init(|| {
            let mut jobs = jobs::list(self.engine);
            jobs.retain(|job| job.update.is_some());
            jobs
        })
    }

    fn running(&self) -> impl Iterator<Item = &JobInfo> {
        self.installs().iter().filter(|job| job.state.is_active())
    }

    fn item<R>(&self, id: CollectionId, look: impl FnOnce(&ItemRecord) -> R) -> Result<Option<R>> {
        let mut items = self.items.borrow_mut();
        let item = match items.entry(id) {
            std::collections::hash_map::Entry::Occupied(known) => known.into_mut(),
            std::collections::hash_map::Entry::Vacant(new) => new.insert(items::lookup(self.engine, id)?),
        };
        Ok(item.as_ref().map(look))
    }

    fn base(&self, id: CollectionId) -> Result<Option<BuildId>> {
        Ok(self.item(id, |item| item.installation.base_build)?.flatten())
    }

    /// The version that is installed, unless its folder has changed since.
    fn installed(&self, id: CollectionId) -> Result<Option<BuildId>> {
        let found = self.item(id, |item| {
            let unchanged =
                || versions::measure::folder_content(self.engine, Some(item)) == item.installation.applied_build;
            item.installation.base_build.filter(|_| item.is_present() && unchanged())
        })?;
        Ok(found.flatten())
    }

    /// Notes what must not be forgotten: that a version was here once, and that
    /// a "not now" ended when the user started to get it.
    pub(super) fn keep_up(&self) -> Result<()> {
        let received = ledger(self.engine).read(|ledger| ledger.received.clone())?;
        let mut news = HashMap::new();
        for offer in &received {
            let since = |job: &&JobInfo| job.state.is_active() || job.started >= offer.received;
            let installs: Vec<&JobInfo> =
                self.installs().iter().filter(since).filter(|job| is_for(job, offer)).collect();
            // It may have been replaced by another version already.
            let had = offer.had
                || installs.iter().any(|job| matches!(job.state, JobState::Completed(_)))
                || self.base(offer.collection)? == Some(offer.build);
            let fetched = offer.fetched || !installs.is_empty();
            let after_all = offer.not_now && installs.iter().any(|job| job.state.is_active());
            if (had, fetched) != (offer.had, offer.fetched) || after_all {
                news.insert(offer.id, (had, fetched, after_all));
            }
        }
        if news.is_empty() {
            return Ok(());
        }
        ledger(self.engine).change(|ledger| {
            for offer in &mut ledger.received {
                // Only what is news: the user may have answered meanwhile.
                if let Some((had, fetched, after_all)) = news.get(&offer.id) {
                    offer.had |= had;
                    offer.fetched |= fetched;
                    offer.not_now &= !after_all;
                }
            }
        })?;
        changed(self.engine);
        Ok(())
    }

    /// What became of an offer made to this device, from what really happened
    /// here.
    pub(super) fn outcome(&self, offer: &Received) -> Result<WireAnswer> {
        if let Some(job) = self.running().find(|job| is_for(job, offer)) {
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
        let base = self.base(offer.collection)?;
        Ok(if base == Some(offer.build) || offer.had && base.is_some() {
            WireAnswer::HasIt
        } else if offer.not_now {
            WireAnswer::NotNow
        } else {
            WireAnswer::Received
        })
    }

    /// The same as its sender is told. That a version is here which was not
    /// fetched on this offer says what is installed, which is told only as far
    /// as installed versions are.
    fn answer(&self, offer: &Received, tellable: impl Fn(CollectionId) -> bool) -> Result<WireAnswer> {
        Ok(match self.outcome(offer)? {
            WireAnswer::HasIt if !offer.fetched && !tellable(offer.collection) => match offer.not_now {
                true => WireAnswer::NotNow,
                false => WireAnswer::Received,
            },
            answer => answer,
        })
    }

    /// Everything `device` is told, without the number of the message. `None`
    /// if there is no talking to it.
    pub(super) fn snapshot(&self, device: DeviceId) -> Result<Option<Social>> {
        let (engine, current) = (self.engine, &self.facts);
        if !current.is_known(device) || !current.enabled {
            return Ok(None);
        }
        let offered = current.offered_to(device).into_iter().take(wire::MAX_OFFERS);
        let offered = offered.map(|(collection, offered)| WireOffer {
            id: offered.id,
            collection,
            build: offered.build,
            text: offered.text.to_string(),
            gone: false,
        });
        let mut offers: Vec<WireOffer> = offered.collect();
        let received = ledger(engine).read(|ledger| {
            let received = ledger.received.iter().rev().filter(|offer| offer.from == device);
            received.take(wire::MAX_OFFERS).cloned().collect::<Vec<_>>()
        })?;
        // Only while the engine is open; closing, nothing is prepared any more.
        if let Some(shared) = engine.sharing.engine() {
            for offer in &mut offers {
                offer.gone = !serve::offering(&shared, offer.collection)?.has(offer.build);
            }
        }
        let gives = book(engine).read(|records| records.offered.get(&device).cloned().unwrap_or_default())?;
        let tellable = |id: CollectionId| self.tells && current.in_common(device, id, gives.contains(&id));
        let mut social = Social { offers, ..Social::default() };
        for offer in &received {
            social.answers.push((offer.theirs, self.answer(offer, tellable)?));
        }
        let mut shared: BTreeSet<CollectionId> = current.shared_with(device).into_iter().collect();
        shared.extend(&gives);
        for id in shared.into_iter().filter(|id| tellable(*id)) {
            if social.versions.len() == wire::MAX_VERSIONS {
                break;
            }
            social.versions.extend(self.installed(id)?.map(|build| (id, build)));
        }
        Ok(Some(social))
    }
}

fn digest(social: &Social) -> Result<ContentHash> {
    let said = postcard::to_allocvec(&(&social.offers, &social.versions, &social.answers));
    Ok(ContentHash::of(&said.map_err(|e| Error::internal(e.to_string()))?))
}

/// The snapshot for a message that is about to be sent, noted as told.
pub(super) fn outgoing(engine: &Inner, device: DeviceId) -> Result<Option<Social>> {
    let state = &engine.sharing.social;
    let number = state.begin();
    let here = Here::new(engine)?;
    here.keep_up()?;
    here.snapshot(device)?.map(|social| state.says(device, number, social)).transpose()
}

/// Forgets what people who are not known any more, or have nothing to do with an
/// item, offered and said.
pub(super) fn forget_strangers(engine: &Inner) -> Result<()> {
    let current = facts(engine)?;
    let state = &engine.sharing.social;
    let (over, forgotten) = ledger(engine).change_if_different(|ledger| {
        // Whoever learnt of somebody new may have been here first.
        let current = newest(engine, &current);
        let before = ledger.versions.len();
        let received = std::mem::take(&mut ledger.received).into_iter();
        let (kept, over): (Vec<_>, Vec<_>) = received.partition(|offer| current.concerns(offer.from, offer.collection));
        ledger.received = kept;
        ledger.versions.retain(|(device, collection), _| current.concerns(*device, *collection));
        for sent in &mut ledger.sent {
            sent.answers.retain(|device, _| current.is_known(*device));
        }
        let forgotten = !over.is_empty() || before != ledger.versions.len();
        (over, forgotten)
    })?;
    // An item that is not in the list of a group any more may be again soon.
    state.miss(over);
    state.missing.lock().retain(|past| current.is_known(past.offer.from));
    state.progress.lock().retain(|device, _| current.is_known(*device));
    if forgotten {
        notify(engine, false);
    }
    Ok(())
}

/// A device does not talk to this one any more, so that it cannot say that its
/// offers have ended. What was said to them is kept in case it does again.
pub(super) fn turned_away(engine: &Inner, device: DeviceId) -> Result<()> {
    let ended = ledger(engine).change_if_different(|ledger| {
        let open = ledger.received.iter_mut().filter(|offer| offer.from == device && !offer.gone);
        open.map(|offer| offer.gone = true).count() > 0
    })?;
    if ended {
        notify(engine, false);
    }
    Ok(())
}

/// Takes in what a device says. Returns whether there is an offer it has not
/// been answered yet.
pub(super) fn apply(engine: &Inner, device: DeviceId, social: Social) -> Result<bool> {
    let state = &engine.sharing.social;
    if state.old.lock().remove(&device).is_some() {
        notify(engine, false);
    }
    let current = facts(engine)?;
    if !current.is_known(device) {
        return Ok(false);
    }
    let friend = current.friends.contains_key(&device);
    // One offer for an item, and one item for an offer.
    let (mut items, mut ids) = (HashSet::new(), HashSet::new());
    let mut wanted: Vec<&WireOffer> = social.offers.iter().collect();
    wanted.retain(|offer| {
        current.concerns(device, offer.collection) && items.insert(offer.collection) && ids.insert(offer.id)
    });
    let mut versions = BTreeMap::new();
    for &(collection, build) in &social.versions {
        if current.concerns(device, collection) && engine.db.collection(collection)?.is_some() {
            versions.insert(collection, build);
        }
    }
    let mut progress = HashMap::new();
    let answers: HashMap<OfferId, WireAnswer> = social.answers.iter().copied().collect();
    let now = now_unix();
    // Compared without assuming that the clock only goes forward.
    let stale = |heard: i64| now.abs_diff(heard) >= FRESH;

    let taken = ledger(engine).change_if_different(|ledger| {
        // Within the change, so that the order in which messages are taken in is
        // the order in which they are compared.
        if !state.is_news(device, &social) {
            return None;
        }
        let (mut kept, others): (Vec<_>, Vec<_>) =
            std::mem::take(&mut ledger.received).into_iter().partition(|seen| seen.from == device);
        let before = kept.clone();
        if !friend {
            let members = others.iter().filter(|seen| !current.friends.contains_key(&seen.from)).count();
            wanted.truncate(MEMBER_OFFERS.min(ALL_MEMBER_OFFERS.saturating_sub(members)));
        }
        let mut new = false;
        let mut mine = Vec::new();
        for offer in wanted.iter().rev() {
            // What is remembered belongs to the version: offering it once more
            // is no news.
            let same =
                |seen: &Received| (seen.from, seen.collection, seen.build) == (device, offer.collection, offer.build);
            let known = match kept.iter().position(same) {
                Some(at) => Some(kept.swap_remove(at)),
                None => state.is_back(same),
            };
            new |= known.as_ref().is_none_or(|known| known.theirs != offer.id);
            let known = known.unwrap_or_else(|| Received {
                id: OfferId::new(),
                theirs: offer.id,
                from: device,
                collection: offer.collection,
                build: offer.build,
                text: String::new(),
                received: now,
                gone: false,
                had: false,
                fetched: false,
                not_now: false,
                announced: false,
            });
            mine.push(Received { theirs: offer.id, text: wire::clean_text(&offer.text), gone: offer.gone, ..known });
        }
        // Another version in its place is a new word about the item, now or
        // while it was missing. Without one it may be back in a moment.
        let is_replaced = |past: &Received| {
            let other = |offer: &&WireOffer| offer.collection == past.collection && offer.build != past.build;
            past.from == device && wanted.iter().any(other)
        };
        kept.retain(|seen| !is_replaced(seen));
        state.missing.lock().retain(|past| !is_replaced(&past.offer));
        state.miss(kept);
        mine.sort_by_key(|offer| offer.received);
        let mut different = mine != before;
        ledger.received = others;
        ledger.received.extend(mine);
        ledger.received.sort_by_key(|offer| offer.received);

        // Only a device itself says what it did, and only with the offer that is
        // open to it.
        for sent in &mut ledger.sent {
            let open = current.by_offer.get(&(device, sent.collection)).is_some_and(|offered| offered.id == sent.id);
            let Some(answer) = answers.get(&sent.id).filter(|_| open) else { continue };
            let answer = match *answer {
                WireAnswer::Getting { done, total } => {
                    let done = done.min(total);
                    different |= state.progress(device, sent.id) != done;
                    progress.insert(sent.id, done);
                    WireAnswer::Getting { done: 0, total }
                }
                answer => answer,
            };
            let entry = sent.answers.entry(device).or_insert_with(|| {
                different = true;
                (answer, now)
            });
            if entry.0 != answer || stale(entry.1) {
                different = true;
                *entry = (answer, now);
            }
        }

        let members = ledger.versions.keys().filter(|(of, _)| *of != device && !current.friends.contains_key(of));
        let room = if friend { usize::MAX } else { ALL_MEMBER_VERSIONS.saturating_sub(members.count()) };
        ledger.versions.retain(|(of, collection), _| {
            let kept = *of != device || versions.contains_key(collection);
            different |= !kept;
            kept
        });
        for (&collection, &build) in versions.iter().take(room) {
            let known = ledger.versions.get(&(device, collection));
            if known.is_none_or(|known| known.build != build || stale(known.heard)) {
                different = true;
                ledger.versions.insert((device, collection), Installed { build, heard: now });
            }
        }
        Some((new, different))
    })?;
    let Some((new, different)) = taken else { return Ok(false) };
    state.progress.lock().insert(device, progress);
    if different {
        offers::sweep(engine)?;
        notify(engine, false);
    }
    // What an offer is about has to be described before it can be shown.
    if new {
        for offer in &social.offers {
            if engine.db.known_version(offer.collection, offer.build)?.is_none() {
                engine.sharing.queue.push(Task::Refresh(device));
                break;
            }
        }
    }
    announce_arrivals(engine)?;
    Ok(new)
}

/// The answering side. That something goes wrong here must not look as if this
/// app did not know what it was asked, so it is put off instead.
pub(super) fn answer(engine: &Inner, device: DeviceId, social: Social) -> Reply {
    if !engine.sharing.social.messages.allows(device, MESSAGES) {
        return Reply::Later;
    }
    match apply(engine, device, social).and_then(|_| outgoing(engine, device)) {
        Ok(Some(social)) => Reply::Social(social),
        Ok(None) => Reply::Later,
        Err(error) => {
            tracing::warn!(%error, "offers from another device could not be taken in");
            Reply::Later
        }
    }
}

/// Tells a connected device everything and takes in what it says in return.
pub(super) fn send(engine: &Inner, running: &Running, device: DeviceId) -> Result<()> {
    let state = &engine.sharing.social;
    if engine.config.without_offers || state.old.lock().get(&device) == Some(&true) {
        return Ok(());
    }
    let Some(social) = outgoing(engine, device)? else { return Ok(()) };
    let request = wire::encode(&Request::Social(social))?;
    let answered = running.node.try_sync(device, request).and_then(|reply| reply.map(|r| wire::reply(&r)).transpose());
    let failed = match answered {
        Ok(Some(Reply::Social(theirs))) => {
            if apply(engine, device, theirs)? {
                // They do not know yet that it arrived, or what was said to it
                // when it was offered before.
                engine.sharing.queue.push(Task::Social(device));
            }
            return Ok(());
        }
        Ok(Some(Reply::Later)) => Error::new(ErrorKind::Busy, "the other device asks to wait"),
        Ok(Some(_)) => Error::malformed("the other device answered something else"),
        // An app from before this could not answer. One that is about to close
        // could not either, but does not answer what it has always understood.
        Ok(None) if exchange::tell(running, device).is_ok() => {
            state.old.lock().insert(device, true);
            notify(engine, false);
            return Ok(());
        }
        Ok(None) => Error::new(ErrorKind::Network, "the other device could not answer"),
        Err(error) => error,
    };
    // It is tried again soon, but not at every moment.
    state.told.lock().remove(&device);
    state.waiting.lock().remove(&device);
    Err(failed)
}

/// Says once that an offer has arrived, as soon as there is something to show.
pub(super) fn announce_arrivals(engine: &Inner) -> Result<()> {
    let waiting = ledger(engine).read(|ledger| {
        let waiting = ledger.received.iter().filter(|offer| !offer.announced && !offer.gone);
        waiting.cloned().collect::<Vec<_>>()
    })?;
    let mut described = HashMap::new();
    for offer in waiting {
        let Some(collection) = engine.db.collection(offer.collection)? else { continue };
        if engine.db.known_version(offer.collection, offer.build)?.is_some() {
            described.insert(offer.id, collection.name);
        }
    }
    if described.is_empty() {
        return Ok(());
    }
    let arrived = ledger(engine).change_if_different(|ledger| {
        let new = ledger.received.iter_mut().filter(|offer| !offer.announced && described.contains_key(&offer.id));
        new.map(|offer| {
            offer.announced = true;
            (offer.id, offer.from, offer.collection, offer.build)
        })
        .collect::<Vec<_>>()
    })?;
    if arrived.is_empty() {
        return Ok(());
    }
    let here = Here::new(engine)?;
    for (offer, from, item, build) in arrived {
        // What is installed already is no news, and one who offers all the time
        // is only listed.
        if here.base(item)? == Some(build) || !engine.sharing.social.notes.allows(from, NOTES) {
            continue;
        }
        let from = versions::device_name(engine, from)?;
        engine.emit(Event::OfferReceived { offer, from, name: described.remove(&offer).unwrap_or_default() });
    }
    changed(engine);
    Ok(())
}

/// Called every moment while the app stays open: sends what has become
/// different, and tells the UI about the progress of what is being fetched.
pub(super) fn tick(engine: &Inner, running: &Running) -> Result<()> {
    notify(engine, true);
    let done = catch_up(engine, running);
    if done.is_err() {
        // Everything is looked at again.
        engine.sharing.social.outdated();
    }
    done
}

fn catch_up(engine: &Inner, running: &Running) -> Result<()> {
    let state = &engine.sharing.social;
    let dirty = state.dirty.swap(false, Ordering::AcqRel);
    let here = Here::new(engine)?;
    let mut fetching = BTreeSet::new();
    if ledger(engine).read(|ledger| !ledger.received.is_empty())? {
        let running: Vec<&JobInfo> = here.running().collect();
        fetching = ledger(engine).read(|ledger| {
            let wanted = ledger.received.iter().filter(|offer| running.iter().any(|job| is_for(job, offer)));
            wanted.map(|offer| offer.from).collect()
        })?;
    }
    // Once more after the last one, which says how it ended.
    let before = std::mem::replace(&mut *state.fetching.lock(), fetching.clone());
    let mut due: BTreeSet<DeviceId> = &before | &fetching;
    if !due.is_empty() {
        notify(engine, false);
    }
    due.append(&mut state.waiting.lock());
    if dirty {
        due.extend(here.facts.contacts());
    }
    if due.is_empty() {
        return Ok(());
    }
    // Also for those who are away: they are told when they come back.
    here.keep_up()?;
    for device in due {
        if !node::is_connected(running, device) || state.old.lock().get(&device) == Some(&true) {
            continue;
        }
        let told = state.told.lock().get(&device).copied();
        if told.is_some_and(|told| told.at.elapsed() < BETWEEN) {
            state.waiting.lock().insert(device);
        } else if let Some(social) = here.snapshot(device)?
            && told.map(|told| told.digest) != Some(digest(&social)?)
        {
            engine.sharing.queue.push(Task::Social(device));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_was_told_what_the_message_with_the_greatest_number_says() {
        let (state, device, item) = (State::default(), DeviceId([1; 32]), CollectionId::new());
        let social = |n: u64| Social { versions: vec![(item, BuildId([n as u8; 32]))], ..Social::default() };
        let told = || state.told.lock().get(&device).map(|told| told.digest);
        let says = |number| assert_eq!(state.says(device, number, social(number)).unwrap().number, number);
        says(5);
        // Begun before, but ready after the other one, which will replace it.
        says(4);
        assert_eq!(told(), Some(digest(&social(5)).unwrap()));
        says(6);
        assert_eq!(told(), Some(digest(&social(6)).unwrap()));
    }
}
