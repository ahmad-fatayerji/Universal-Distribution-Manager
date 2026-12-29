//! Offers of one version: making and taking them back here, showing those made
//! to this device, and what friends have installed. How the two devices talk
//! about them is in `social`.
//!
//! While an offer is open it gives those it is for one version, see
//! `Facts::by_offer`. Nothing else about sharing depends on it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use parking_lot::Mutex;
use udm_api::{
    Audience, FriendVersion, IncomingOffer, IncomingState, Offer, OfferAnswer, OfferRequest, OfferState, OfferedFolder,
    OfferedTo,
};
use udm_core::{BuildId, CollectionId, DeviceId, Error, ErrorKind, GroupId, OfferId, Result};
use udm_storage::{SharedWith, VersionEvent};

use super::facts::{Facts, Offered};
use super::ledger::{Ledger, Sent, To};
use super::social::Here;
use super::wire::{self, WireAnswer};
use super::worker::Task;
use super::{book, enable, facts, friends, issued, ledger, link, node, publish, refresh, serve, social};
use crate::patches::estimate;
use crate::{Inner, items, now_unix, versions};

/// Offers made from here that are open at once: as many as a device can be told
/// of.
const MAX_SENT: usize = wire::MAX_OFFERS;
/// How long an offer that everyone has answered stays listed, in seconds.
const ANSWERED_FOR: i64 = 14 * 86_400;
/// Sizes of downloads between two versions that are remembered.
const MAX_SIZES: usize = 1024;

/// What it takes to get from one version to another. Versions never change, so
/// this is never outdated.
#[derive(Default)]
pub(super) struct Sizes(Mutex<HashMap<(BuildId, BuildId), u64>>);

fn refused(message: &str) -> Error {
    Error::new(ErrorKind::NotPossible, message)
}

fn not_there() -> Error {
    Error::new(ErrorKind::NotFound, "this offer is not there any more")
}

/// The open offer of each item that counts for each device.
type ByOffer = BTreeMap<(DeviceId, CollectionId), Offered>;

/// Which offer of an item is open to whom, by who is who in `facts`. Of several
/// for the same person the newest counts.
pub(super) fn open(sent: &[Sent], facts: &Facts) -> ByOffer {
    let mut by_offer = ByOffer::new();
    for (place, sent) in sent.iter().enumerate().rev() {
        let offered = Offered { id: sent.id, build: sent.build, text: sent.text.as_str().into(), place };
        // An admin who takes the item out of a group ends it there.
        let open = |to: &&To| !matches!(to, To::Group(id) if !is_listed(facts, *id, sent.collection));
        for device in sent.audience.iter().filter(open).flat_map(|to| to.people(facts)) {
            by_offer.entry((device, sent.collection)).or_insert_with(|| offered.clone());
        }
    }
    by_offer
}

/// Whether an item is in the list of a group this device belongs to.
pub(super) fn is_listed(facts: &Facts, group: GroupId, collection: CollectionId) -> bool {
    facts.my_group(group).is_some_and(|group| group.shares(collection))
}

pub(super) fn offer(engine: &Arc<Inner>, request: OfferRequest) -> Result<OfferId> {
    let collection = request.item;
    let item = items::find(engine, collection)?;
    items::check_usable(engine, &item)?;
    let waits = request.invitation.is_some();
    publish::check_audience(engine, collection, &request.audience, request.allow_uploads, waits)?;
    if let Some(invitation) = request.invitation {
        issued::check_waits(engine, invitation)?;
    }
    if !versions::measure::complete_here(engine, &item)?.contains(&request.build) {
        return Err(refused("that version is not complete on this computer"));
    }
    let audience: BTreeSet<To> = request
        .audience
        .iter()
        .map(|audience| match audience {
            Audience::Friend { id, .. } => To::Friend(*id),
            Audience::Group { id, .. } => To::Group(*id),
        })
        .chain(request.invitation.map(To::Invite))
        .collect();
    make_room(engine, collection, &audience)?;
    enable(engine)?;
    let groups = audience.iter().filter_map(|to| match to {
        To::Group(group) => Some(*group),
        To::Friend(_) | To::Invite(_) => None,
    });
    let groups: Vec<GroupId> = groups.collect();
    for &group in &groups {
        publish::list(engine, group, collection)?;
    }
    engine.db.record_version(collection, request.build, VersionEvent::Shared, now_unix())?;
    book(engine).change(|records| {
        if !records.received.contains(&collection) {
            records.own.insert(collection);
        }
        records.last_shared.insert(collection, request.build);
    })?;
    refresh(engine)?;
    // Before anybody hears of the offer, so that they never read it without.
    let follows = publish::confirm_order(engine, collection, request.build, &request.follows)?;
    publish::sign_order(engine, collection, request.build, &follows)?;
    let current = facts(engine)?;
    let covered: BTreeSet<DeviceId> = audience.iter().flat_map(|to| to.people(&current)).collect();
    let sent = Sent {
        id: OfferId::new(),
        collection,
        build: request.build,
        audience,
        text: request.text.as_deref().map(wire::clean_text).unwrap_or_default(),
        made: now_unix(),
        answers: Default::default(),
        answered: None,
    };
    let id = sent.id;
    ledger(engine).change(|ledger| {
        ledger.sent.retain_mut(|old| {
            old.collection != collection || {
                old.audience.retain(|to| {
                    !sent.audience.contains(to) && !matches!(to, To::Friend(friend) if covered.contains(friend))
                });
                !old.audience.is_empty()
            }
        });
        ledger.sent.push(sent);
    })?;
    refresh(engine)?;
    items::content_changed(engine, collection);
    node::start(engine)?;
    reach(engine, &people_of(&facts(engine)?.by_offer, id));
    for group in groups {
        friends::tell_members(engine, group)?;
    }
    social::changed(engine);
    Ok(id)
}

/// The oldest offer that everyone has answered makes room for a new one.
fn make_room(engine: &Inner, collection: CollectionId, audience: &BTreeSet<To>) -> Result<()> {
    ledger(engine).change_if_different(|ledger| {
        let replaced = |old: &Sent| old.collection == collection && old.audience.is_subset(audience);
        while ledger.sent.iter().filter(|old| !replaced(old)).count() >= MAX_SENT {
            let Some(over) = ledger.sent.iter().position(|old| old.answered.is_some()) else {
                return Err(refused("there are too many open offers; take some back first"));
            };
            ledger.sent.remove(over);
        }
        Ok(())
    })?
}

/// Everyone for whom this offer is the one that counts.
fn people_of(by_offer: &ByOffer, id: OfferId) -> BTreeSet<DeviceId> {
    let offers = by_offer.iter().filter(|(_, offered)| offered.id == id);
    offers.map(|((device, _), _)| *device).collect()
}

/// Has these devices ask for what is new as soon as they can be reached.
fn reach(engine: &Inner, people: &BTreeSet<DeviceId>) {
    let running = node::running(engine);
    for &device in people {
        engine.sharing.queue.push(Task::News(device));
        engine.sharing.queue.soon(device);
        if running.as_ref().is_none_or(|running| !node::is_connected(running, device)) {
            engine.sharing.queue.push(Task::Call(device));
        }
    }
}

/// Ends offers, or parts of their audience, for which `keep` says no. The caller
/// calls `refresh` afterwards. Returns whether there were any.
pub(super) fn retain(engine: &Inner, keep: impl Fn(CollectionId, To) -> bool) -> Result<bool> {
    let ended = ledger(engine).change_if_different(|ledger| {
        let mut ended = false;
        ledger.sent.retain_mut(|sent| {
            let had = sent.audience.len();
            sent.audience.retain(|to| keep(sent.collection, *to));
            ended |= sent.audience.len() != had;
            !sent.audience.is_empty()
        });
        ended
    })?;
    if ended {
        social::changed(engine);
    }
    Ok(ended)
}

pub(super) fn withdraw(engine: &Inner, id: OfferId) -> Result<()> {
    let people = people_of(&facts(engine)?.by_offer, id);
    // First of all nobody gets it any more. The rest is telling them.
    let gone = ledger(engine).change_if_different(|ledger| {
        let at = ledger.sent.iter().position(|sent| sent.id == id);
        at.map(|at| ledger.sent.remove(at))
    })?;
    let gone = gone.ok_or_else(not_there)?;
    refresh(engine)?;
    social::changed(engine);
    for to in &gone.audience {
        if let To::Group(group) = to
            && !is_given_otherwise(engine, *group, gone.collection)?
        {
            publish::unlist(engine, *group, gone.collection)?;
            friends::tell_members(engine, *group)?;
        }
    }
    reach(engine, &people);
    Ok(())
}

/// Whether somebody in the group gives the item to it, so that it has to stay in
/// its list: this device by sharing it, or another member.
fn is_given_otherwise(engine: &Inner, group: GroupId, collection: CollectionId) -> Result<bool> {
    if engine.db.shared_with(collection)?.contains(&SharedWith::Group(group)) {
        return Ok(true);
    }
    let members = To::Group(group).people(&*facts(engine)?);
    book(engine).read(|records| {
        let mut offered = records.offered.iter().filter(|(device, _)| members.contains(device));
        offered.any(|(_, items)| items.contains(&collection))
    })
}

/// Notes since when offers have been answered by everyone, and drops those that
/// have been for long enough. Their items stay in the lists of groups: some
/// members have them now, and may be giving them to others.
pub(super) fn sweep(engine: &Inner) -> Result<()> {
    let current = facts(engine)?;
    let now = now_unix();
    let ended = ledger(engine).change_if_different(|ledger| {
        let before = ledger.sent.len();
        let by_offer = open(&ledger.sent, &current);
        ledger.sent.retain_mut(|sent| {
            let people = people_of(&by_offer, sent.id);
            let answered = |device: &DeviceId| {
                matches!(sent.answers.get(device), Some((WireAnswer::HasIt | WireAnswer::NotNow, _)))
            };
            let waits = sent.audience.iter().any(|to| to.invitation().is_some());
            let all = !waits && !people.is_empty() && people.iter().all(answered);
            // Not later than now, also if the clock was wrong then.
            sent.answered = all.then(|| sent.answered.unwrap_or(now).min(now));
            sent.answered.is_none_or(|since| now - since <= ANSWERED_FOR)
        });
        ledger.sent.len() != before
    })?;
    if ended {
        refresh(engine)?;
        social::changed(engine);
    }
    Ok(())
}

/// `None` for an invitation that nobody has used: there is nobody to name.
fn audience_of(engine: &Inner, current: &Facts, to: To) -> Result<Option<Audience>> {
    Ok(Some(match to {
        To::Invite(_) => return Ok(None),
        To::Friend(id) => Audience::Friend { id, name: versions::device_name(engine, id)? },
        To::Group(id) => {
            let group = current.groups.iter().find(|group| group.id() == id);
            Audience::Group { id, name: group.map_or_else(String::new, |group| group.name().to_owned()) }
        }
    }))
}

pub(super) fn offers(engine: &Arc<Inner>) -> Result<Vec<Offer>> {
    issued::sweep(engine)?;
    sweep(engine)?;
    // The facts may be from before the last offer, so it is worked out here for
    // whom each of them is.
    let sent = ledger(engine).read(|ledger| ledger.sent.clone())?;
    let current = facts(engine)?;
    let by_offer = open(&sent, &current);
    let state = &engine.sharing.social;
    let mut cache = HashMap::new();
    let mut found = Vec::new();
    for offer in sent.into_iter().rev() {
        let Some(collection) = engine.db.collection(offer.collection)? else { continue };
        let mut people = Vec::new();
        for device in people_of(&by_offer, offer.id) {
            let said = offer.answers.get(&device);
            let answer = match said.map(|(answer, _)| *answer) {
                Some(WireAnswer::Received) => OfferState::Offered,
                Some(WireAnswer::Getting { total, .. }) => {
                    let done = state.progress(device, offer.id).min(total);
                    OfferState::Getting { done_bytes: done, total_bytes: total }
                }
                Some(WireAnswer::HasIt) => OfferState::HasIt,
                Some(WireAnswer::NotNow) => OfferState::NotNow,
                None if state.is_old(device) => OfferState::AppTooOld,
                None => OfferState::NotReached,
            };
            let who = versions::peer(engine, &mut cache, device)?;
            people.push(OfferedTo { who, state: answer, heard: said.map(|(_, at)| *at) });
        }
        people.sort_by(|a, b| a.who.name.cmp(&b.who.name).then_with(|| a.who.id.cmp(&b.who.id)));
        let invitation = offer.audience.iter().find_map(|to| to.invitation());
        let mut audience = Vec::new();
        for to in &offer.audience {
            audience.extend(audience_of(engine, &current, *to)?);
        }
        found.push(Offer {
            id: offer.id,
            item: offer.collection,
            name: collection.name,
            version: versions::version_label(engine, offer.collection, offer.build)?,
            available: serve::offering(engine, offer.collection)?.has(offer.build),
            audience,
            invitation,
            text: Some(offer.text).filter(|text| !text.is_empty()),
            made: offer.made,
            people,
        });
    }
    Ok(found)
}

/// How much `device` has to download of the version it is getting on an offer
/// made from here, and how much of it is done, as it said.
pub(super) fn reported(engine: &Inner, collection: CollectionId, device: DeviceId) -> Result<Option<(u64, u64)>> {
    let Some(id) = facts(engine)?.by_offer.get(&(device, collection)).map(|offered| offered.id) else {
        return Ok(None);
    };
    let total = ledger(engine).read(|ledger| {
        let sent = ledger.sent.iter().find(|sent| sent.id == id)?;
        match sent.answers.get(&device) {
            Some((WireAnswer::Getting { total, .. }, _)) => Some(*total),
            _ => None,
        }
    })?;
    Ok(total.map(|total| (total, engine.sharing.social.progress(device, id).min(total))))
}

pub(super) fn incoming(engine: &Inner) -> Result<Vec<IncomingOffer>> {
    if ledger(engine).read(|ledger| ledger.received.is_empty())? {
        return Ok(Vec::new());
    }
    let here = Here::new(engine)?;
    here.keep_up()?;
    let received = ledger(engine).read(|ledger| ledger.received.clone())?;
    let library = items::records(engine)?;
    let mut cache = HashMap::new();
    let mut found = Vec::new();
    for offer in received.into_iter().rev() {
        let id = offer.collection;
        // Until the item has been described there is nothing to show.
        let Some(collection) = engine.db.collection(id)? else { continue };
        let listed = match versions::list(engine, id) {
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            listed => listed?,
        };
        let Some(version) = listed.into_iter().find(|version| version.build == offer.build) else { continue };
        let folder = if library.iter().any(|item| item.id() == id) {
            OfferedFolder::Here
        } else {
            match link::suggestion(engine, id, &collection.name, &library)? {
                Some(path) => OfferedFolder::LooksLike(path),
                None => OfferedFolder::NotHere,
            }
        };
        let outcome = here.outcome(&offer)?;
        // What cannot be had is not held out; what is here or on its way is.
        if offer.gone && matches!(outcome, WireAnswer::Received | WireAnswer::NotNow) {
            continue;
        }
        let state = match outcome {
            WireAnswer::Received => IncomingState::Open,
            WireAnswer::Getting { .. } => IncomingState::Getting,
            WireAnswer::HasIt => IncomingState::HasIt,
            WireAnswer::NotNow => IncomingState::NotNow,
        };
        found.push(IncomingOffer {
            id: offer.id,
            from: versions::peer(engine, &mut cache, offer.from)?,
            item: id,
            name: collection.name,
            folder,
            version,
            text: Some(offer.text).filter(|text| !text.is_empty()),
            received: offer.received,
            state,
        });
    }
    Ok(found)
}

pub(super) fn answer(engine: &Inner, id: OfferId, answer: OfferAnswer) -> Result<()> {
    let OfferAnswer::NotNow = answer;
    let from = ledger(engine).change_if_different(|ledger: &mut Ledger| {
        let offer = ledger.received.iter_mut().find(|offer| offer.id == id)?;
        offer.not_now = true;
        Some(offer.from)
    })?;
    let from = from.ok_or_else(not_there)?;
    social::changed(engine);
    social::tell(engine, from);
    Ok(())
}

/// What somebody with `from` would download to get `to`. `None` while a file
/// list is missing, which may still come.
fn size_between(engine: &Inner, id: CollectionId, from: BuildId, to: BuildId) -> Result<Option<u64>> {
    if from == to {
        return Ok(Some(0));
    }
    let sizes = &engine.sharing.sizes.0;
    if let Some(known) = sizes.lock().get(&(from, to)) {
        return Ok(Some(*known));
    }
    let Some(found) = estimate::download(engine, id, from, to)? else { return Ok(None) };
    let mut known = sizes.lock();
    if known.len() >= MAX_SIZES {
        known.clear();
    }
    known.insert((from, to), found);
    Ok(Some(found))
}

pub(super) fn friend_versions(engine: &Inner, id: CollectionId) -> Result<Vec<FriendVersion>> {
    let current = facts(engine)?;
    let theirs = ledger(engine).read(|ledger| {
        let of_item = ledger.versions.iter().filter(|((_, collection), _)| *collection == id);
        of_item.map(|((device, _), installed)| (*device, *installed)).collect::<Vec<_>>()
    })?;
    if theirs.is_empty() {
        return Ok(Vec::new());
    }
    let giving: BTreeSet<DeviceId> = book(engine).read(|records| {
        let giving = records.offered.iter().filter(|(_, items)| items.contains(&id));
        giving.map(|(device, _)| *device).collect()
    })?;
    let item = items::lookup(engine, id)?;
    let here: Option<BuildId> = item.as_ref().and_then(|item| item.installation.base_build);
    let mut cache = HashMap::new();
    let mut found = Vec::new();
    for (device, installed) in theirs {
        // Anybody can claim to have a version of anything.
        let gives = giving.contains(&device);
        let known = current.in_common(device, id, gives)
            || current.is_known(device) && current.by_offer.contains_key(&(device, id))
            || gives && item.is_none();
        if !known {
            continue;
        }
        found.push(FriendVersion {
            who: versions::peer(engine, &mut cache, device)?,
            version: versions::version_label(engine, id, installed.build)?,
            heard: installed.heard,
            download_bytes: match here {
                Some(here) => size_between(engine, id, installed.build, here)?,
                None => None,
            },
        });
    }
    found.sort_by(|a, b| a.who.name.cmp(&b.who.name).then_with(|| a.who.id.cmp(&b.who.id)));
    Ok(found)
}
