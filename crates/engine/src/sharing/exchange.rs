//! The conversation between two devices, both sides of it.

use std::collections::BTreeSet;
use std::sync::Arc;

use udm_api::Event;
use udm_core::release::SignedBytes;
use udm_core::{CollectionId, DeviceId, Error, ErrorKind, GroupId, OpContext, Result};
use udm_network::{BuildOffer, CollectionOffer};

use super::facts::Facts;
use super::intake::Intake;
use super::node::{self, Running};
use super::wire::{self, Answer, Ask, Card, Member, Reply, Request};
use super::worker::Task;
use super::{book, cards, display_name, facts, friends, groups, refresh as refresh_facts, releases, serve, social};
use crate::{Inner, items, versions};

/// Messages taken for one device's shared items, at most.
const MAX_PAGES: usize = 64;
/// File lists fetched ahead for each item per conversation.
const LISTS_AHEAD: usize = 4;
/// Items not in the library whose file list is fetched per conversation, to
/// find out which folder here might be one, and how large such a list may be.
const STRANGE_LISTS: usize = 32;
const MAX_STRANGE_LIST: u64 = 16 * 1024 * 1024;

fn card_size(card: &Card) -> usize {
    let releases = card.releases.iter().map(wire::size_of_signed).sum::<usize>();
    let metadata = card.metadata.as_ref().map_or(0, wire::size_of_signed);
    let scope = card.scope.exclude.iter().map(String::len).sum::<usize>();
    let only = card.scope.only.iter().flatten().map(|path| path.as_str().len()).sum::<usize>();
    releases + metadata + scope + only + card.name.len() + 128
}

/// The cards after `after`, as many as fit into `room`. All of it goes by one
/// state of the facts: an offer that ends in between would otherwise look like
/// an item that is shared as a whole.
pub(super) fn page(
    engine: &Arc<Inner>,
    current: &Facts,
    device: DeviceId,
    after: Option<CollectionId>,
    room: usize,
) -> Result<(Vec<Card>, bool)> {
    let shared = current.shared_with(device);
    let from = after.map_or(0, |after| shared.partition_point(|id| *id <= after));
    let mut taken = Vec::new();
    let mut left = room;
    for &collection in &shared[from..] {
        let offering = serve::offering(engine, collection)?;
        let Some(card) = &offering.card else { continue };
        // Who was offered one version hears of the others only what it follows.
        let narrow = match current.only(device, collection) {
            Some(build) => {
                let metadata = cards::order_of(engine, collection, build)?;
                Some(Card { metadata, releases: Vec::new(), ..card.clone() })
            }
            None => None,
        };
        let card = narrow.as_ref().unwrap_or(card);
        // One that is too large by itself goes without what can be missed.
        let shortened = (card_size(card) > room).then(|| Card { metadata: None, releases: Vec::new(), ..card.clone() });
        let card = shortened.as_ref().unwrap_or(card);
        let size = card_size(card);
        if size > room {
            continue;
        }
        if size > left || taken.len() == wire::MAX_CARDS {
            return Ok((taken, true));
        }
        left -= size;
        taken.push(card.clone());
    }
    Ok((taken, false))
}

/// What this device says to a request of a known one.
pub(super) fn answer(engine: &Arc<Inner>, device: DeviceId, request: &[u8]) -> Result<Vec<u8>> {
    let reply = match wire::request(request)? {
        Request::Exchange(ask) => Reply::Exchange(answer_exchange(engine, device, ask)?),
        Request::Departed { group, entries } => {
            learn(engine, group, entries)?;
            Reply::Done
        }
        Request::News => {
            engine.sharing.queue.push(Task::Refresh(device));
            Reply::Done
        }
        // As an app from before offers, which cannot read the message.
        Request::Social(_) if engine.config.without_offers => {
            return Err(Error::malformed("a message from another device could not be read"));
        }
        Request::Social(message) => social::answer(engine, device, message),
    };
    wire::encode(&reply)
}

fn answer_exchange(engine: &Arc<Inner>, device: DeviceId, ask: Ask) -> Result<Answer> {
    note(engine, device, &ask.name, &ask.hints)?;
    let me = facts(engine)?.me;
    let groups = groups::missing(engine, me, device, &ask.groups)?;
    let used: usize = groups.iter().flat_map(|news| &news.entries).map(wire::size_of_signed).sum();
    let (cards, more) = page(engine, &*facts(engine)?, device, ask.after, wire::ROOM - used)?;
    // Whoever asks has something to tell, too.
    if !engine.sharing.queue.is_fresh(device) {
        engine.sharing.queue.push(Task::Refresh(device));
    }
    let members = match ask.after {
        None => members(engine, device)?,
        Some(_) => Vec::new(),
    };
    Ok(Answer { name: display_name(engine)?, hints: hints(engine), groups, members, cards, more })
}

/// The others in the groups that the asker and this device belong to, as far
/// as it is known where they are.
fn members(engine: &Inner, asker: DeviceId) -> Result<Vec<Member>> {
    let me = facts(engine)?.me;
    let mut others = BTreeSet::new();
    for group in &facts(engine)?.groups {
        if group.role(me).is_some() && group.role(asker).is_some() {
            others.extend(group.members().keys().copied().filter(|member| *member != me && *member != asker));
        }
    }
    let known = book(engine).read(|records| {
        let found = others.iter().filter_map(|device| Some((*device, records.hints.get(device)?.clone())));
        found.take(wire::MAX_MEMBERS).collect::<Vec<_>>()
    })?;
    known
        .into_iter()
        .map(|(device, hints)| Ok(Member { device, name: versions::device_name(engine, device)?, hints }))
        .collect()
}

/// Takes note of where co-members are said to be. What a device says about
/// itself counts for more, so this never replaces the address of one that is
/// connected.
fn meet(engine: &Inner, running: &Running, members: Vec<Member>) -> Result<()> {
    let current = facts(engine)?;
    for member in members {
        let device = member.device;
        let friend = current.friends.contains_key(&device)
            && book(engine).read(|records| records.hints.contains_key(&device))?;
        if device == current.me || friend || !current.is_known(device) || node::is_connected(running, device) {
            continue;
        }
        if engine.db.device(device)?.is_none() {
            friends::remember_device(engine, device, Some(&member.name), false)?;
        }
        note_address(engine, device, &member.hints)?;
    }
    Ok(())
}

fn hints(engine: &Inner) -> Vec<u8> {
    node::running(engine).map(|running| running.node.address_hints()).unwrap_or_default()
}

/// Remembers what a device says about itself.
fn note(engine: &Inner, device: DeviceId, name: &str, hints: &[u8]) -> Result<()> {
    friends::remember_device(engine, device, Some(name), false)?;
    note_address(engine, device, hints)
}

fn note_address(engine: &Inner, device: DeviceId, hints: &[u8]) -> Result<()> {
    if hints.is_empty() || book(engine).read(|records| records.hints.get(&device).is_some_and(|h| h == hints))? {
        return Ok(());
    }
    book(engine).change(|records| _ = records.hints.insert(device, hints.to_vec()))?;
    node::add_address(engine, device, hints);
    Ok(())
}

/// Takes in group entries and acts on what they change.
fn learn(engine: &Inner, group: GroupId, entries: Vec<SignedBytes>) -> Result<()> {
    if !groups::receive(engine, group, entries)? {
        return Ok(());
    }
    refresh_facts(engine)?;
    // Somebody may be a publisher now whose releases are here already.
    let current = facts(engine)?;
    let state = current.groups.iter().find(|state| state.id() == group);
    for &collection in state.into_iter().flat_map(|state| state.collections().keys()) {
        if releases::settle(engine, collection)? {
            items::description_changed(engine, collection);
        }
    }
    engine.emit(Event::SharingChanged);
    Ok(())
}

/// Fetches everything new from a device.
pub(super) fn refresh(engine: &Arc<Inner>, running: &Running, device: DeviceId) -> Result<()> {
    let mut intake = Intake::new(device);
    let result = match running.node.connect(device).and_then(|()| running.node.offers(device)) {
        Ok(offers) => converse(engine, running, device, offers, &mut intake),
        Err(error) => {
            // What a device says to those it blocks, and to those it does not
            // know (any more). One that is away says neither.
            if matches!(error.kind(), ErrorKind::Unauthorized | ErrorKind::NotFound) {
                intake.turned_away(engine)?;
            }
            Err(error)
        }
    };
    // Also after half a conversation: what was stored counts.
    intake.finish(engine)?;
    if let Err(error) = social::announce_arrivals(engine) {
        tracing::warn!(%error, "an offer that arrived could not be shown yet");
    }
    result
}

fn converse(
    engine: &Arc<Inner>,
    running: &Running,
    device: DeviceId,
    offers: Vec<CollectionOffer>,
    intake: &mut Intake,
) -> Result<()> {
    intake.expect(&offers);
    let mut after = None;
    for _ in 0..MAX_PAGES {
        let me = facts(engine)?.me;
        let groups = match after {
            None => groups::summaries(engine, me, device)?,
            Some(_) => Vec::new(),
        };
        let answer = ask(engine, running, device, groups, after)?;
        for news in answer.groups {
            learn(engine, news.group, news.entries)?;
        }
        // After the histories, which say who the members are.
        meet(engine, running, answer.members)?;
        let mut last = after;
        for card in answer.cards {
            // Out of order would let a peer make this go round for ever.
            if last.is_some_and(|last| card.collection <= last) {
                break;
            }
            last = Some(card.collection);
            intake.card(engine, card)?;
        }
        if !answer.more || last == after {
            break;
        }
        after = last;
    }
    let candidates = strange_lists(engine, &offers)?;
    intake.offers(engine, offers)?;
    fetch_lists(engine, running, device, intake, candidates)
}

fn ask(
    engine: &Inner,
    running: &Running,
    device: DeviceId,
    groups: Vec<(GroupId, Vec<udm_core::ContentHash>)>,
    after: Option<CollectionId>,
) -> Result<Answer> {
    let ask = Ask { name: display_name(engine)?, hints: running.node.address_hints(), groups, after };
    let reply = running.node.sync(device, wire::encode(&Request::Exchange(ask))?)?;
    let Reply::Exchange(answer) = wire::reply(&reply)? else {
        return Err(Error::malformed("the other device answered something else"));
    };
    note(engine, device, &answer.name, &answer.hints)?;
    Ok(answer)
}

/// Fetches the rest of a group's history from the one who let this device in,
/// until it says that this device belongs to the group.
pub(super) fn catch_up(
    engine: &Inner,
    running: &Running,
    device: DeviceId,
    group: GroupId,
    ctx: &OpContext,
) -> Result<()> {
    let me = facts(engine)?.me;
    while !groups::is_member(engine, group, me)? {
        ctx.check()?;
        let before = groups::length(engine, group)?;
        let answer = ask(engine, running, device, vec![(group, groups::summary(engine, group)?)], None)?;
        for news in answer.groups.into_iter().filter(|news| news.group == group) {
            learn(engine, group, news.entries)?;
        }
        if groups::length(engine, group)? == before {
            return Err(Error::new(ErrorKind::MissingData, "the group's history could not be completed"));
        }
    }
    Ok(())
}

/// The versions to look at for items that are not in the library, if it has any
/// folder they could be compared with.
fn strange_lists(engine: &Inner, offers: &[CollectionOffer]) -> Result<Vec<(CollectionId, BuildOffer)>> {
    if items::records(engine)?.is_empty() {
        return Ok(Vec::new());
    }
    let mut wanted = Vec::new();
    for offer in offers {
        // The current version comes first.
        let Some(build) = offer.builds.first() else { continue };
        let blocks = build.total_size / u64::from(udm_core::ChunkingParams::DEFAULT.avg);
        let likely = build.file_count.saturating_mul(128).saturating_add(blocks.saturating_mul(48));
        if likely <= MAX_STRANGE_LIST
            && items::lookup(engine, offer.collection)?.is_none()
            && engine.db.manifest(build.build, None)?.is_none()
        {
            wanted.push((offer.collection, build.clone()));
            if wanted.len() == STRANGE_LISTS {
                break;
            }
        }
    }
    Ok(wanted)
}

/// The file lists of what is offered for items that have a folder here, so that
/// the download sizes and "nothing to download" are known without asking again,
/// and some of those that have none.
fn fetch_lists(
    engine: &Arc<Inner>,
    running: &Running,
    device: DeviceId,
    intake: &mut Intake,
    strange: Vec<(CollectionId, BuildOffer)>,
) -> Result<()> {
    let mut wanted = Vec::new();
    for (&collection, builds) in intake.offered() {
        let Some(item) = items::lookup(engine, collection)? else { continue };
        let mut missing = 0;
        for &build in builds {
            if missing < LISTS_AHEAD && items::manifest(engine, &item, build)?.is_none() {
                wanted.push((collection, build));
                missing += 1;
            }
        }
    }
    let known = intake.offered();
    wanted.extend(strange.iter().filter(|(id, _)| known.contains_key(id)).map(|(id, build)| (*id, build.build)));
    for (collection, build) in wanted {
        let ctx = OpContext::detached();
        match running.node.fetch_manifest(device, collection, build, &ctx) {
            Ok(list) => {
                super::download::store_list(engine, collection, &list)?;
                intake.listed(collection);
            }
            Err(error) => tracing::debug!(%error, "a file list could not be fetched"),
        }
    }
    Ok(())
}

/// Says that there is something to fetch.
pub(super) fn tell(running: &Running, device: DeviceId) -> Result<()> {
    running.node.sync(device, wire::encode(&Request::News)?).map(drop)
}

pub(super) fn depart(running: &Running, device: DeviceId, group: GroupId, entries: Vec<SignedBytes>) -> Result<()> {
    running.node.sync(device, wire::encode(&Request::Departed { group, entries })?).map(drop)
}
