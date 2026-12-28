//! Identity, friends, groups, invitations, sharing, the `Host` for peers and the
//! exchange of offers and version information.
//!
//! What the rest of the engine relies on:
//!
//! * Every device that appears in offers, claims or group logs is saved with
//!   `Database::save_device`, so that it has a name.
//! * An offered build is stored with `record_build` and `record_version(Seen)`,
//!   its claims and release history with `record_claim` and `relate_all`, then
//!   `items::content_changed` is called for it. After storing a file list that
//!   was missing, `engine.versions.forget_item(id)`.
//! * Networking starts by itself only with `config.background`. Otherwise it
//!   starts when something here first needs it, if sharing is switched on: the
//!   command line can download without staying online.
//! * Offers are made of `versions::measure::complete_here`, always for base
//!   versions, and data is served from the item's folder and the chunk store.
//!
//! **Locks**, in order: the one for making and removing friends, the facts'
//! rebuild lock, the group histories, the sharing records. All others are
//! leaves. None is held while a user's file is read, a block is hashed or the
//! network is used, with two exceptions: the node starts under a lock of its
//! own, and the sharing records are written to their small file under theirs,
//! so that no older state can replace a newer.
//!
//! **After a crash** the database, the sharing records and the group histories
//! can each be ahead of the others by one step. Every step is therefore written
//! so that it can be repeated, and is: what releases establish and what a group
//! no longer allows are worked out again from what is stored when the network
//! starts, linking continues where it stopped (`link::resume`), and people who
//! have to be told something stay noted until they were (`partings`).

mod book;
mod cards;
mod download;
mod exchange;
mod facts;
mod friends;
mod groups;
mod intake;
mod issued;
mod ledger;
mod link;
mod node;
mod offered;
mod offers;
mod partings;
mod publish;
mod releases;
mod serve;
mod social;
#[cfg(test)]
mod tests;
mod wire;
mod worker;

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock, Weak};

use parking_lot::{Mutex, RwLock};
use udm_api::{
    Audience, Channel, ConnectionState, Event, Friend, FriendVersion, GroupInfo, IncomingOffer, Invitation,
    InvitationInfo, IssuedInvitation, LinkTarget, MyDevice, Offer, OfferAnswer, OfferRequest, PeerRef, Presence, Role,
    SharePreview, ShareRequest, SharedItem,
};
use udm_core::release::SignedBytes;
use udm_core::{
    BuildId, CollectionId, DeviceId, Error, ErrorKind, GroupId, InvitationId, JobId, Manifest, OfferId, OpContext,
    RelPath, Result,
};
use udm_network::{LandingStore, RemoteBlobs};
use udm_sharing::{Evidence, Identity, VerifiedRelease};
use udm_storage::{Device, SharedWith};

use book::Book;
use facts::{Facts, NOBODY, Offered};
use ledger::{Ledger, To};
pub(crate) use serve::ServingPaused;

use crate::Inner;
use crate::jobs::JobContext;

const PAGE: u32 = 500;

/// The network node and what is known about who is online.
#[derive(Default)]
pub(crate) struct State {
    /// For the calls that have only a borrowed engine and need the node.
    me: OnceLock<Weak<Inner>>,
    book: OnceLock<Book>,
    ledger: OnceLock<Book<Ledger>>,
    issued: OnceLock<Book<issued::Kept>>,
    social: social::State,
    /// Held while somebody becomes a friend or stops being one, so that nobody
    /// who is being removed slips in again.
    befriending: Mutex<()>,
    identity: Mutex<Option<Arc<Identity>>>,
    /// `None` until first asked for.
    facts: RwLock<Option<Arc<Facts>>>,
    rebuilding: Mutex<()>,
    groups: groups::Logs,
    releases: releases::Cache,
    /// How alike two versions are, for suggestions.
    alike: link::Alike,
    sizes: offers::Sizes,
    online: node::Online,
    serving: serve::Serving,
    queue: worker::Queue,
    /// Everybody has been asked for news, where the app does not stay open.
    caught_up: AtomicBool,
}

impl State {
    fn engine(&self) -> Option<Arc<Inner>> {
        self.me.get()?.upgrade()
    }
}

fn book(engine: &Inner) -> &Book {
    engine.sharing.book.get_or_init(|| Book::new(engine.config.data_dir.join("sharing.dat")))
}

fn ledger(engine: &Inner) -> &Book<Ledger> {
    engine.sharing.ledger.get_or_init(|| Book::new(engine.config.data_dir.join("offers.dat")))
}

/// This device's key, created now if there is none yet.
fn identity(engine: &Inner) -> Result<Arc<Identity>> {
    let (loaded, created) = {
        let mut identity = engine.sharing.identity.lock();
        if let Some(identity) = identity.as_ref() {
            return Ok(identity.clone());
        }
        let created = engine.config.keys.load()?.is_none();
        let loaded = Arc::new(Identity::load_or_create(engine.config.keys.as_ref())?);
        *identity = Some(loaded.clone());
        (loaded, created)
    };
    if created {
        // They do not know yet who this device is.
        rebuild(engine)?;
    }
    Ok(loaded)
}

/// The same without creating one.
fn existing_identity(engine: &Inner) -> Result<Option<Arc<Identity>>> {
    let known = engine.sharing.identity.lock().is_some() || engine.config.keys.load()?.is_some();
    known.then(|| identity(engine)).transpose()
}

fn devices(engine: &Inner) -> Result<Vec<Device>> {
    let mut all = Vec::new();
    loop {
        let page = engine.db.devices(all.len() as u32, PAGE)?;
        let last = page.len() < PAGE as usize;
        all.extend(page);
        if last {
            return Ok(all);
        }
    }
}

fn display_name(engine: &Inner) -> Result<String> {
    let chosen = book(engine).read(|records| records.name.clone())?;
    let computer = || std::env::var("COMPUTERNAME").ok().and_then(|name| wire::clean_name(&name));
    Ok(chosen.or_else(computer).unwrap_or_else(|| "This PC".into()))
}

fn build_facts(engine: &Inner) -> Result<Facts> {
    let mut facts = Facts {
        me: existing_identity(engine)?.map_or(NOBODY, |identity| identity.device_id()),
        enabled: engine.settings()?.sharing_enabled,
        groups: groups::states(engine)?,
        ..Facts::default()
    };
    let (own, trusted_groups, trusted_friends) = book(engine)
        .read(|records| (records.own.clone(), records.trusted_groups.clone(), records.trusted_friends.clone()))?;
    facts.own = own;
    for device in devices(engine)? {
        if device.blocked {
            facts.blocked.insert(device.id);
        } else if device.friend {
            let shared = engine.db.collections_shared_with(SharedWith::Friend(device.id))?;
            let publishes = trusted_friends.iter().filter(|(friend, _)| *friend == device.id);
            facts.friends.insert(
                device.id,
                udm_sharing::Friend {
                    may_download: shared.into_iter().collect(),
                    may_publish: publishes.map(|(_, collection)| *collection).collect(),
                },
            );
        }
    }
    for group in &facts.groups {
        let shared = engine.db.collections_shared_with(SharedWith::Group(group.id()))?;
        facts.uploads.extend(shared.into_iter().map(|collection| (group.id(), collection)));
    }
    facts.trusted = facts.uploads.union(&trusted_groups).copied().collect();
    facts.by_offer = ledger(engine).read(|ledger| {
        let mut by_offer = BTreeMap::new();
        // The newest first: it is what counts for somebody whom two are for.
        for sent in ledger.sent.iter().rev() {
            // An admin who takes the item out of a group ends it there.
            let open = |to: &&To| !matches!(to, To::Group(id) if !is_listed(&facts, *id, sent.collection));
            for device in sent.audience.iter().filter(open).flat_map(|to| to.people(&facts)) {
                let offered = Offered { id: sent.id, build: sent.build };
                by_offer.entry((device, sent.collection)).or_insert(offered);
            }
        }
        by_offer
    })?;
    Ok(facts)
}

/// Whether an item is in the list of a group this device belongs to.
fn is_listed(facts: &Facts, group: GroupId, collection: CollectionId) -> bool {
    facts.my_group(group).is_some_and(|group| group.shares(collection))
}

/// Who may do what, as of the last change.
fn facts(engine: &Inner) -> Result<Arc<Facts>> {
    if let Some(facts) = engine.sharing.facts.read().as_ref() {
        return Ok(facts.clone());
    }
    rebuild(engine)
}

fn rebuild(engine: &Inner) -> Result<Arc<Facts>> {
    // Two rebuilds at once could leave the older one in place.
    let _turn = engine.sharing.rebuilding.lock();
    let built = Arc::new(build_facts(engine)?);
    *engine.sharing.facts.write() = Some(built.clone());
    Ok(built)
}

/// Friends, groups, audiences or consent changed.
fn refresh(engine: &Inner) -> Result<()> {
    let current = rebuild(engine)?;
    let left = leave_behind(engine, &current)?;
    if issued::settle(engine)? || left {
        rebuild(engine)?;
    }
    engine.sharing.serving.all_outdated();
    engine.sharing.social.outdated();
    social::forget_strangers(engine)?;
    offered::forget_strangers(engine)
}

/// What was arranged with a group ends when this device does not belong to it
/// any more, however that came about. Coming back later must not make anything
/// available again that the user has not shared anew. True if there was any.
fn leave_behind(engine: &Inner, current: &Facts) -> Result<bool> {
    if current.me == NOBODY {
        return Ok(false);
    }
    // A group whose history cannot be read is no group that was left.
    let left = |group: &GroupId| {
        let state = current.groups.iter().find(|state| state.id() == *group);
        state.is_some_and(|state| state.role(current.me).is_none())
    };
    let stale: Vec<_> = current.trusted.iter().filter(|(group, _)| left(group)).collect();
    // The same goes for an offer of something that is not in the group's list
    // any more.
    let over = |collection: CollectionId, to: To| match to {
        To::Group(group) => left(&group) || current.my_group(group).is_some_and(|group| !group.shares(collection)),
        To::Friend(_) | To::Invite(_) => false,
    };
    let offers_ended = offers::retain(engine, |collection, to| !over(collection, to))?;
    if stale.is_empty() {
        return Ok(offers_ended);
    }
    engine.db.batch(|| {
        for (group, collection) in &stale {
            engine.db.stop_sharing_with(*collection, SharedWith::Group(*group))?;
        }
        Ok(())
    })?;
    book(engine).change(|records| records.trusted_groups.retain(|(group, _)| !left(group)))?;
    Ok(true)
}

/// Switches sharing on because the user did something that needs it, and goes
/// online where the app stays open.
fn enable(engine: &Arc<Inner>) -> Result<()> {
    let changed = engine.db.batch(|| {
        let mut settings = engine.settings()?;
        let was = std::mem::replace(&mut settings.sharing_enabled, true);
        if !was {
            engine.db.save_settings(&settings)?;
        }
        Ok(!was)
    })?;
    if changed {
        refresh(engine)?;
        engine.emit(Event::SettingsChanged);
    }
    if engine.config.background {
        node::start(engine)?;
    }
    Ok(())
}

/// Starts networking if sharing is on and `config.background` is set. A failure
/// is logged and does not keep the app from opening.
pub(crate) fn on_open(engine: &Arc<Inner>) -> Result<()> {
    _ = engine.sharing.me.set(Arc::downgrade(engine));
    // Invitations may have expired while the app was closed.
    if let Err(error) = issued::sweep(engine) {
        tracing::warn!(%error, "invitations made here could not be settled");
    }
    if engine.config.background {
        if let Err(error) = link::resume(engine) {
            tracing::warn!(%error, "a linked item has not taken over the rules of the shared one yet");
        }
        if engine.settings()?.sharing_enabled {
            node::start(engine)?;
        }
    }
    Ok(())
}

/// Stops the network and every thread of this module. Jobs have ended by then,
/// so none may still be waiting for one that serves others.
pub(crate) fn shutdown(engine: &Inner) {
    node::stop(engine);
}

/// Now and then, also while sharing is off: drops the texts of invitations that
/// have expired.
pub(crate) fn look_again(engine: &Inner) {
    if let Err(error) = issued::expire(engine) {
        tracing::warn!(%error, "invitations made here could not be looked at");
    }
}

/// The settings were saved: sharing, limits, relays or discovery may have
/// changed. Apply what can be applied without a restart.
pub(crate) fn settings_changed(engine: &Arc<Inner>) -> Result<()> {
    let settings = engine.settings()?;
    engine.sharing.social.outdated();
    if !settings.sharing_enabled {
        node::stop(engine);
    }
    refresh(engine)?;
    if settings.sharing_enabled {
        node::apply_settings(engine, &settings)?;
        if engine.config.background {
            node::start(engine)?;
        }
    }
    engine.emit(Event::SharingChanged);
    Ok(())
}

/// An item's content, name or version information changed, or its folder went
/// away or came back; offers that include it are outdated. Called from many
/// places, some of which have the folder, so it must only take note and return.
pub(crate) fn item_changed(engine: &Inner, id: CollectionId) {
    engine.sharing.serving.outdated(id);
    engine.sharing.queue.changed(id);
    engine.sharing.social.outdated();
}

/// What is stored changed, and with it what is complete enough to be offered.
/// Whoever changed the versions of an item says so with [`item_changed`].
pub(crate) fn storage_changed(engine: &Inner) {
    engine.sharing.serving.all_outdated();
    // Those who were offered a version hear whether it can still be had.
    engine.sharing.social.outdated();
}

/// An item left the library; its collection is already gone from the database.
pub(crate) fn item_removed(engine: &Inner, id: CollectionId) {
    engine.sharing.serving.forget(id);
    engine.sharing.releases.forget(id);
    if let Err(error) = offers::retain(engine, |collection, _| collection != id) {
        tracing::warn!(%error, "the offers of a removed item could not be cleared");
    }
    let forgotten = book(engine).change(|records| {
        let offering = records.offered.iter().filter(|(_, items)| items.contains(&id));
        let offering: Vec<DeviceId> = offering.map(|(device, _)| *device).collect();
        records.forget_collection(id);
        offering
    });
    match forgotten.and_then(|offering| refresh(engine).map(|()| offering)) {
        // For them it is one that could be linked again.
        Ok(offering) => {
            offering.into_iter().for_each(|device| engine.sharing.queue.push(worker::Task::Refresh(device)))
        }
        Err(error) => {
            tracing::warn!(%error, "what was remembered about sharing a removed item could not be cleared");
        }
    }
}

/// The item was scanned with new rules, its own or those of the shared item it
/// was linked to. Either way there is nothing left to take over.
pub(crate) fn rules_changed(engine: &Inner, id: CollectionId) {
    if let Err(error) = link::adopted(engine, id) {
        tracing::warn!(%error, "an item will be scanned once more than needed");
    }
}

/// Whether a device can be reached now. Cheap: called for lists.
pub(crate) fn presence(engine: &Inner, device: DeviceId) -> Presence {
    node::presence(engine, device)
}

/// Whether a file's name suggests something private.
pub(crate) fn looks_private(path: &RelPath) -> bool {
    publish::looks_private(path)
}

/// A device that signed something, as far as it is one to name: the name is
/// empty unless it is a friend or a member of one of the groups.
pub(crate) fn signer(engine: &Inner, device: DeviceId) -> Result<PeerRef> {
    let known = facts(engine)?.contacts().contains(&device);
    let name = match engine.db.device(device)? {
        Some(record) if known => record.name,
        _ => String::new(),
    };
    Ok(PeerRef { id: device, name, presence: presence(engine, device) })
}

/// Who an item is shared with.
pub(crate) fn audiences(engine: &Inner, id: CollectionId) -> Result<Vec<Audience>> {
    publish::audiences(engine, id)
}

/// The channel of each build that a signed release names.
pub(crate) fn channels(engine: &Inner, id: CollectionId) -> Result<HashMap<BuildId, Channel>> {
    let known = releases::known(engine, id)?;
    if known.all.is_empty() {
        return Ok(HashMap::new());
    }
    let current = facts(engine)?;
    let counted = known.by_build(id, &current);
    Ok(counted.into_iter().map(|(build, release)| (build, release.record().channel)).collect())
}

/// Whether releases of this item signed by `device` are authoritative, see
/// `udm_sharing::Access::may_publish`. Only then can the user let versions from
/// there be installed by themselves.
pub(crate) fn may_publish(engine: &Inner, id: CollectionId, device: DeviceId) -> Result<bool> {
    Ok(facts(engine)?.may_publish(device, id))
}

/// What a release that came with a file establishes about its item, which is
/// nothing unless its publisher may publish there. Stores nothing.
pub(crate) fn evidence(engine: &Inner, release: &VerifiedRelease) -> Result<Evidence> {
    Ok(facts(engine)?.evidence(release, crate::now_unix()))
}

/// Takes in a signed release that came with a file, like one from a device.
pub(crate) fn release_from_file(engine: &Arc<Inner>, id: CollectionId, signed: &SignedBytes) -> Result<()> {
    let mut intake = intake::Intake::new(facts(engine)?.me);
    let result = intake.release(engine, id, signed);
    intake.finish(engine)?;
    result
}

/// Whom to ask for the content of a build: the devices that offer it, then all
/// others that offer any version of the item, because versions share blocks.
/// Those that cannot be reached now are listed as offline.
pub(crate) fn sources(engine: &Inner, id: CollectionId, build: BuildId) -> Result<Vec<PeerRef>> {
    download::sources(engine, id, build)
}

/// The file list of an offered build, from the database or from a peer that
/// offers it, and stored. [`ErrorKind::MissingData`] when nobody can be reached
/// who has it.
pub(crate) fn fetch_manifest(
    engine: &Inner,
    id: CollectionId,
    build: BuildId,
    ctx: &OpContext,
) -> Result<Arc<Manifest>> {
    download::fetch_manifest(engine, id, build, ctx)
}

/// Downloads from `peers` into `landing` when `prepare` is called on it. Follows
/// the job's pause (`job.pause.bind`) and tells it how many devices are sending
/// (`job.count_peers`). Its `status` says how much was there before and how much
/// has arrived.
pub(crate) fn download(
    engine: &Inner,
    id: CollectionId,
    peers: &[DeviceId],
    landing: Arc<dyn LandingStore>,
    job: &JobContext,
) -> Result<Arc<RemoteBlobs>> {
    download::download(engine, id, peers, landing, job)
}

/// Closes what is open below the item's folder and keeps it closed. For an
/// update, from before its transaction until the new state is recorded.
pub(crate) fn pause_serving(engine: &Arc<Inner>, id: CollectionId) -> ServingPaused {
    serve::pause(engine, id)
}

fn connection(engine: &Inner) -> ConnectionState {
    node::running(engine).map_or(ConnectionState::Off, |running| running.reach())
}

pub(crate) fn my_device(engine: &Inner) -> Result<MyDevice> {
    Ok(MyDevice { id: facts(engine)?.me, display_name: display_name(engine)?, connection: connection(engine) })
}

pub(crate) fn set_display_name(engine: &Inner, name: &str) -> Result<()> {
    let name = wire::clean_name(name).ok_or_else(|| Error::new(ErrorKind::NotPossible, "enter a name"))?;
    book(engine).change(|records| records.name = Some(name))?;
    for device in facts(engine)?.contacts() {
        engine.sharing.queue.push(worker::Task::News(device));
    }
    engine.emit(Event::SharingChanged);
    Ok(())
}

pub(crate) fn friends(engine: &Inner) -> Result<Vec<Friend>> {
    friends::friends(engine)
}

pub(crate) fn groups(engine: &Inner) -> Result<Vec<GroupInfo>> {
    friends::groups_info(engine)
}

/// The engine as jobs and the node hold it.
fn shared(engine: &Inner) -> Result<Arc<Inner>> {
    engine.sharing.engine().ok_or(Error::Cancelled)
}

pub(crate) fn create_group(engine: &Inner, name: &str) -> Result<GroupId> {
    friends::create_group(&shared(engine)?, name)
}

pub(crate) fn create_invitation(engine: &Inner, group: Option<GroupId>, role: Role) -> Result<Invitation> {
    friends::create_invitation(&shared(engine)?, group, role)
}

pub(crate) fn invitations(engine: &Inner) -> Result<Vec<IssuedInvitation>> {
    issued::list(engine)
}

pub(crate) fn invitation(engine: &Inner, id: InvitationId) -> Result<Invitation> {
    issued::text(engine, id)
}

pub(crate) fn withdraw_invitation(engine: &Inner, id: InvitationId) -> Result<()> {
    issued::withdraw(engine, id)
}

pub(crate) fn inspect_invitation(engine: &Inner, text: &str) -> Result<InvitationInfo> {
    friends::inspect_invitation(engine, text)
}

pub(crate) fn accept_invitation(engine: &Arc<Inner>, text: &str) -> Result<JobId> {
    friends::accept_invitation(engine, text)
}

pub(crate) fn set_role(engine: &Inner, group: GroupId, device: DeviceId, role: Role) -> Result<()> {
    friends::set_role(engine, group, device, role)
}

pub(crate) fn remove_member(engine: &Inner, group: GroupId, device: DeviceId) -> Result<()> {
    friends::remove_member(engine, group, device)
}

pub(crate) fn leave_group(engine: &Inner, group: GroupId) -> Result<()> {
    friends::leave_group(engine, group)
}

pub(crate) fn remove_friend(engine: &Inner, device: DeviceId) -> Result<()> {
    friends::remove_friend(engine, device)
}

pub(crate) fn set_blocked(engine: &Inner, device: DeviceId, blocked: bool) -> Result<()> {
    friends::set_blocked(engine, device, blocked)
}

pub(crate) fn preview_share(engine: &Inner, id: CollectionId) -> Result<SharePreview> {
    publish::preview(engine, id)
}

pub(crate) fn share(engine: &Arc<Inner>, request: ShareRequest) -> Result<JobId> {
    publish::share(engine, request)
}

pub(crate) fn stop_sharing(engine: &Inner, id: CollectionId, audience: Audience) -> Result<()> {
    publish::stop(engine, id, audience)
}

pub(crate) fn shared_items(engine: &Inner) -> Result<Vec<SharedItem>> {
    // Somebody who does not stay online asks around first.
    download::online_if_possible(engine);
    link::shared_items(engine)
}

/// A folder that is not in the library: `items::add::register` with
/// `Rules::Shared`, then `items::scan::start` if it exists. An item that is in
/// the library (`items::at`): change its id in the database in one step while
/// holding the folder (`jobs::take_over`), then `items::identity_changed`, then
/// `items::scan::adopt_rules` with the release's rules and block size.
pub(crate) fn link_shared_item(engine: &Arc<Inner>, collection: CollectionId, target: LinkTarget) -> Result<()> {
    link::link(engine, collection, target)
}

pub(crate) fn offer(engine: &Arc<Inner>, request: OfferRequest) -> Result<OfferId> {
    offers::offer(engine, request)
}

pub(crate) fn withdraw_offer(engine: &Inner, id: OfferId) -> Result<()> {
    offers::withdraw(engine, id)
}

pub(crate) fn offers(engine: &Arc<Inner>) -> Result<Vec<Offer>> {
    offers::offers(engine)
}

pub(crate) fn incoming_offers(engine: &Inner) -> Result<Vec<IncomingOffer>> {
    // Somebody who does not stay online asks around first.
    download::online_if_possible(engine);
    offers::incoming(engine)
}

pub(crate) fn answer_offer(engine: &Inner, id: OfferId, answer: OfferAnswer) -> Result<()> {
    offers::answer(engine, id, answer)
}

pub(crate) fn friend_versions(engine: &Inner, id: CollectionId) -> Result<Vec<FriendVersion>> {
    offers::friend_versions(engine, id)
}
