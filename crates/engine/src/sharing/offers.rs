//! Offers of one version: making and taking them back here, showing those made
//! to this device, and what friends have installed. How the two devices talk
//! about them is in `social`.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use udm_api::{
    Audience, FriendVersion, IncomingOffer, IncomingState, Offer, OfferAnswer, OfferRequest, OfferState, OfferedFolder,
    OfferedTo, PatchBase, PatchTarget,
};
use udm_core::{BuildId, CollectionId, DeviceId, Error, ErrorKind, GroupId, OfferId, Result};
use udm_sharing::Action;
use udm_storage::{SharedWith, VersionEvent};

use super::facts::Facts;
use super::ledger::{Ledger, Sent, To};
use super::wire::{self, WireAnswer};
use super::worker::Task;
use super::{book, enable, facts, friends, identity, ledger, link, node, publish, refresh, social};
use crate::patches::estimate;
use crate::{Inner, items, now_unix, versions};

/// Offers made from here that are remembered at once.
const MAX_SENT: usize = 256;
/// How long an offer that everyone has answered stays listed.
const ANSWERED_FOR: i64 = 14 * 86_400;

fn refused(message: &str) -> Error {
    Error::new(ErrorKind::NotPossible, message)
}

fn to(audience: &Audience) -> To {
    match audience {
        Audience::Friend { id, .. } => To::Friend(*id),
        Audience::Group { id, .. } => To::Group(*id),
    }
}

pub(super) fn offer(engine: &Arc<Inner>, request: OfferRequest) -> Result<OfferId> {
    let item = items::find(engine, request.item)?;
    items::check_usable(engine, &item)?;
    publish::check_audience(engine, request.item, &request.audience, request.allow_uploads)?;
    if !versions::measure::complete_here(engine, &item)?.contains(&request.build) {
        return Err(refused("that version is not complete on this computer"));
    }
    enable(engine)?;
    let collection = request.item;
    let audience: BTreeSet<To> = request.audience.iter().map(to).collect();
    if ledger(engine).read(|ledger| ledger.sent.len())? >= MAX_SENT {
        return Err(refused("there are too many open offers; take some back first"));
    }
    let mut added = add_to_groups(engine, collection, &audience)?;
    engine.db.record_version(collection, request.build, VersionEvent::Shared, now_unix())?;
    book(engine).change(|records| {
        if !records.received.contains(&collection) {
            records.own.insert(collection);
        }
    })?;
    let id = OfferId::new();
    let replaced = ledger(engine).change(|ledger| {
        let mut replaced = Vec::new();
        ledger.sent.retain_mut(|old| {
            if old.collection != collection {
                return true;
            }
            old.audience.retain(|to| !audience.contains(to));
            let gone = old.audience.is_empty();
            if gone {
                replaced.push(old.clone());
            }
            !gone
        });
        // What was added for the offer that is replaced now counts for this one.
        let kept = replaced.iter().flat_map(|old| &old.added);
        added.extend(kept.filter(|group| audience.contains(&To::Group(**group))));
        ledger.sent.push(Sent {
            id,
            collection,
            build: request.build,
            audience: audience.into_iter().collect(),
            text: request.text.as_deref().map(wire::clean_text).unwrap_or_default(),
            made: now_unix(),
            added,
            answers: Default::default(),
            answered: None,
        });
        replaced
    })?;
    release_groups(engine, &replaced)?;
    refresh(engine)?;
    items::content_changed(engine, collection);
    node::start(engine)?;
    reach(engine, &people_of(engine, id)?)?;
    for group in request.audience.iter().filter_map(|to| match to {
        Audience::Group { id, .. } => Some(*id),
        Audience::Friend { .. } => None,
    }) {
        friends::tell_members(engine, group)?;
    }
    social::changed(engine);
    Ok(id)
}

/// Adds the item to the history of the groups it is offered to, without which
/// their members would not take it from this device. Returns where it was added.
fn add_to_groups(engine: &Inner, collection: CollectionId, audience: &BTreeSet<To>) -> Result<BTreeSet<GroupId>> {
    let name = engine.db.collection(collection)?.map(|collection| collection.name).unwrap_or_default();
    let mut added = BTreeSet::new();
    for group in audience.iter().filter_map(|to| match to {
        To::Group(group) => Some(*group),
        To::Friend(_) => None,
    }) {
        if !friends::mine(engine, group)?.shares(collection) {
            let action = Action::ShareCollection { collection, name: name.clone() };
            super::groups::append(engine, &*identity(engine)?, group, action)?;
            added.insert(group);
        }
    }
    Ok(added)
}

/// Takes an item out of the groups it was only added to for offers that are
/// gone.
fn release_groups(engine: &Inner, gone: &[Sent]) -> Result<()> {
    for sent in gone {
        for &group in &sent.added {
            let open = ledger(engine).read(|ledger| {
                let same = |other: &&Sent| other.collection == sent.collection;
                ledger.sent.iter().filter(same).any(|other| other.audience.contains(&To::Group(group)))
            })?;
            if open || engine.db.shared_with(sent.collection)?.contains(&SharedWith::Group(group)) {
                continue;
            }
            let action = Action::WithdrawCollection { collection: sent.collection };
            let withdrawn = friends::mine(engine, group)
                .and_then(|_| super::groups::append(engine, &*identity(engine)?, group, action));
            match withdrawn {
                Ok(()) => friends::tell_members(engine, group)?,
                Err(error) => tracing::warn!(%error, "the item stays listed in a group"),
            }
        }
    }
    Ok(())
}

fn people_of(engine: &Inner, id: OfferId) -> Result<BTreeSet<DeviceId>> {
    let current = facts(engine)?;
    ledger(engine).read(|ledger| {
        ledger.sent.iter().find(|sent| sent.id == id).map(|sent| sent.people(&current)).unwrap_or_default()
    })
}

/// Has these devices ask for what is new as soon as they can be reached.
fn reach(engine: &Inner, people: &BTreeSet<DeviceId>) -> Result<()> {
    let running = node::running(engine);
    for &device in people {
        engine.sharing.queue.push(Task::News(device));
        engine.sharing.queue.soon(device);
        if running.as_ref().is_none_or(|running| !node::is_connected(running, device)) {
            engine.sharing.queue.push(Task::Call(device));
        }
    }
    Ok(())
}

/// Ends offers, or parts of their audience, for which `keep` says no. The caller
/// calls `refresh` afterwards. Returns whom it concerned.
pub(super) fn retain(engine: &Inner, keep: impl Fn(CollectionId, To) -> bool) -> Result<BTreeSet<DeviceId>> {
    let current = facts(engine)?;
    let (gone, people) = ledger(engine).change_if_different(|ledger| {
        let mut gone = Vec::new();
        let mut people = BTreeSet::new();
        ledger.sent.retain_mut(|sent| {
            let before = sent.people(&current);
            let had = sent.audience.len();
            sent.audience.retain(|to| keep(sent.collection, *to));
            if sent.audience.len() != had {
                people.extend(before);
            }
            let open = !sent.audience.is_empty();
            if !open {
                gone.push(sent.clone());
            }
            open
        });
        (gone, people)
    })?;
    release_groups(engine, &gone)?;
    if !people.is_empty() {
        social::changed(engine);
    }
    Ok(people)
}

/// Forgets what people who are not known any more offered and said they have.
pub(super) fn forget_strangers(engine: &Inner, current: &Facts) -> Result<()> {
    ledger(engine).change_if_different(|ledger| {
        ledger.received.retain(|offer| current.is_known(offer.from));
        ledger.versions.retain(|(device, _), _| current.is_known(*device));
    })
}

pub(super) fn withdraw(engine: &Inner, id: OfferId) -> Result<()> {
    let people = people_of(engine, id)?;
    let gone = ledger(engine).change_if_different(|ledger| {
        let at = ledger.sent.iter().position(|sent| sent.id == id);
        at.map(|at| ledger.sent.remove(at))
    })?;
    let gone = gone.ok_or_else(|| Error::new(ErrorKind::NotFound, "this offer is not there any more"))?;
    release_groups(engine, std::slice::from_ref(&gone))?;
    refresh(engine)?;
    reach(engine, &people)?;
    social::changed(engine);
    Ok(())
}

/// Notes since when offers have been answered by everyone, and drops those that
/// have been for long enough.
pub(super) fn sweep(engine: &Inner) -> Result<()> {
    let current = facts(engine)?;
    let now = now_unix();
    let gone = ledger(engine).change_if_different(|ledger| {
        let mut gone = Vec::new();
        ledger.sent.retain_mut(|sent| {
            let people = sent.people(&current);
            let answered = |device: &DeviceId| {
                matches!(sent.answers.get(device), Some((WireAnswer::HasIt | WireAnswer::NotNow, _)))
            };
            let all = !people.is_empty() && people.iter().all(answered);
            sent.answered = all.then(|| sent.answered.unwrap_or(now));
            let over = sent.answered.is_some_and(|since| since + ANSWERED_FOR < now);
            if over {
                gone.push(sent.clone());
            }
            !over
        });
        gone
    })?;
    if !gone.is_empty() {
        release_groups(engine, &gone)?;
        refresh(engine)?;
    }
    Ok(())
}

fn audience_of(engine: &Inner, current: &Facts, to: To) -> Result<Audience> {
    Ok(match to {
        To::Friend(id) => Audience::Friend { id, name: versions::device_name(engine, id)? },
        To::Group(id) => {
            let group = current.groups.iter().find(|group| group.id() == id);
            Audience::Group { id, name: group.map_or_else(String::new, |group| group.name().to_owned()) }
        }
    })
}

pub(super) fn offers(engine: &Inner) -> Result<Vec<Offer>> {
    sweep(engine)?;
    let current = facts(engine)?;
    let sent = ledger(engine).read(|ledger| ledger.sent.clone())?;
    let mut cache = HashMap::new();
    let mut found = Vec::new();
    for offer in sent.into_iter().rev() {
        let Some(collection) = engine.db.collection(offer.collection)? else { continue };
        let mut people = Vec::new();
        for device in offer.people(&current) {
            let said = offer.answers.get(&device);
            let state = match said.map(|(answer, _)| *answer) {
                Some(WireAnswer::Received) => OfferState::Offered,
                Some(WireAnswer::Getting { done, total }) => {
                    OfferState::Getting { done_bytes: done.min(total), total_bytes: total }
                }
                Some(WireAnswer::HasIt) => OfferState::HasIt,
                Some(WireAnswer::NotNow) => OfferState::NotNow,
                None if engine.sharing.social.is_old(device) => OfferState::AppTooOld,
                None => OfferState::NotReached,
            };
            let who = versions::peer(engine, &mut cache, device)?;
            people.push(OfferedTo { who, state, heard: said.map(|(_, at)| *at) });
        }
        people.sort_by(|a, b| a.who.name.cmp(&b.who.name).then_with(|| a.who.id.cmp(&b.who.id)));
        let audience = offer.audience.iter().map(|to| audience_of(engine, &current, *to)).collect::<Result<_>>()?;
        found.push(Offer {
            id: offer.id,
            item: offer.collection,
            name: collection.name,
            version: versions::version_label(engine, offer.collection, offer.build)?,
            audience,
            text: Some(offer.text).filter(|text| !text.is_empty()),
            made: offer.made,
            people,
        });
    }
    Ok(found)
}

/// How much `device` said it is downloading of an item because of an offer.
pub(super) fn wanted(engine: &Inner, collection: CollectionId, device: DeviceId) -> Result<Option<u64>> {
    ledger(engine).read(|ledger| {
        let offers = ledger.sent.iter().filter(|sent| sent.collection == collection);
        offers.filter_map(|sent| sent.answers.get(&device)).find_map(|(answer, _)| match answer {
            WireAnswer::Getting { total, .. } => Some(*total),
            _ => None,
        })
    })
}

pub(super) fn incoming(engine: &Inner) -> Result<Vec<IncomingOffer>> {
    let current = facts(engine)?;
    let received = ledger(engine).read(|ledger| ledger.received.clone())?;
    let library = items::records(engine)?;
    let jobs = social::downloads(engine);
    let mut cache = HashMap::new();
    let mut found = Vec::new();
    for offer in received.into_iter().rev().filter(|offer| current.is_known(offer.from)) {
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
        let state = match social::observe(engine, &offer, &jobs)? {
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
    let from = from.ok_or_else(|| Error::new(ErrorKind::NotFound, "this offer is not there any more"))?;
    social::changed(engine);
    social::tell(engine, from);
    Ok(())
}

pub(super) fn friend_versions(engine: &Inner, id: CollectionId) -> Result<Vec<FriendVersion>> {
    let current = facts(engine)?;
    let offered = book(engine).read(|records| records.offered.clone())?;
    let theirs = ledger(engine).read(|ledger| {
        let of_item = ledger.versions.iter().filter(|((_, collection), _)| *collection == id);
        of_item.map(|((device, _), installed)| (*device, *installed)).collect::<Vec<_>>()
    })?;
    let here: Option<BuildId> = items::lookup(engine, id)?.and_then(|item| item.installation.base_build);
    let mut cache = HashMap::new();
    let mut found = Vec::new();
    for (device, installed) in theirs {
        let shared = current.may_download(device, id) || offered.get(&device).is_some_and(|items| items.contains(&id));
        if !current.is_known(device) || !shared {
            continue;
        }
        let estimate = match here {
            Some(here) if here == installed.build => Some(0),
            Some(here) => {
                let from = PatchBase::KnownVersion { item: id, build: installed.build };
                let to = PatchTarget::KnownVersion { item: id, build: here };
                estimate::estimate(engine, from, to)?.map(|found| found.estimated_bytes)
            }
            None => None,
        };
        found.push(FriendVersion {
            who: versions::peer(engine, &mut cache, device)?,
            version: versions::version_label(engine, id, installed.build)?,
            heard: installed.heard,
            download_bytes: estimate,
        });
    }
    found.sort_by(|a, b| a.who.name.cmp(&b.who.name).then_with(|| a.who.id.cmp(&b.who.id)));
    Ok(found)
}
