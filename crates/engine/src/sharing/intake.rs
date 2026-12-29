//! Taking in what a device sent about shared items: cards, releases, offers
//! and version information. Everything is checked; what does not hold is left
//! out and counted, never a reason to drop the rest.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use udm_api::Event;
use udm_core::release::SignedBytes;
use udm_core::{BuildId, CollectionId, DeviceId, Error, ErrorKind, Result, VersionClaim};
use udm_network::CollectionOffer;
use udm_sharing::{MetadataBundle, verify_release};
use udm_storage::{Collection, VersionEvent};

use super::awaited::{self, Arrival};
use super::book::Terms;
use super::offered::{self, Offers};
use super::releases::{self, within_limits};
use super::wire::{self, Card};
use super::{book, facts, friends, social};
use crate::{Inner, items, now_unix};

const MAX_BUILDS: usize = 256;
const PAGE: u32 = 1000;

/// What one conversation with a device brought. It can break off at any point;
/// [`Intake::finish`] makes the most of what there is.
pub(super) struct Intake {
    device: DeviceId,
    /// The items it offers something of, and those of them that were described.
    offering: BTreeSet<CollectionId>,
    named: BTreeSet<CollectionId>,
    bundles: Vec<(CollectionId, SignedBytes)>,
    offered: Offers,
    /// Items whose content on offer changed, and items about which only
    /// something is said differently.
    content: BTreeSet<CollectionId>,
    described: BTreeSet<CollectionId>,
    /// New releases, and the items whose versions have to be looked at again
    /// because of them.
    arrived: Vec<Arrival>,
    unsettled: BTreeSet<CollectionId>,
    /// For the sharing records, which are written once.
    terms: BTreeMap<CollectionId, Terms>,
    heard: BTreeMap<CollectionId, i64>,
    refused: u32,
}

/// Stores a claim somebody else made. False if there is nothing new in it.
fn record(engine: &Inner, id: CollectionId, claim: VersionClaim) -> Result<bool> {
    Ok(within_limits(engine.db.record_claim(id, claim))?.unwrap_or(false))
}

/// The builds this device knows of an item.
fn known_builds(engine: &Inner, id: CollectionId) -> Result<HashSet<BuildId>> {
    let mut all = HashSet::new();
    let mut offset = 0;
    loop {
        let page = engine.db.known_versions(id, offset, PAGE)?;
        offset += page.len() as u32;
        let last = page.len() < PAGE as usize;
        all.extend(page.into_iter().map(|known| known.build));
        if last {
            return Ok(all);
        }
    }
}

impl Intake {
    pub(super) fn new(device: DeviceId) -> Self {
        Self {
            device,
            offering: BTreeSet::new(),
            named: BTreeSet::new(),
            bundles: Vec::new(),
            offered: Offers::new(),
            content: BTreeSet::new(),
            described: BTreeSet::new(),
            arrived: Vec::new(),
            unsettled: BTreeSet::new(),
            terms: BTreeMap::new(),
            heard: BTreeMap::new(),
            refused: 0,
        }
    }

    /// Call before the first card: an item that is neither here nor on offer is
    /// not worth remembering.
    pub(super) fn expect(&mut self, offers: &[CollectionOffer]) {
        self.offering = offers.iter().map(|offer| offer.collection).collect();
    }

    pub(super) fn offered(&self) -> &Offers {
        &self.offered
    }

    /// A file list of this item was fetched.
    pub(super) fn listed(&mut self, id: CollectionId) {
        self.described.insert(id);
    }

    /// Whether this device takes down what the other says about an item's
    /// versions. About one with a folder here, a friend is only heard if the two
    /// share it.
    fn heeds(&self, engine: &Inner, id: CollectionId) -> Result<bool> {
        let current = facts(engine)?;
        if !current.concerns(self.device, id) {
            return Ok(false);
        }
        Ok(current.may_download(self.device, id)
            || book(engine).read(|records| records.received.contains(&id))?
            || engine.db.installations_of(id)?.is_empty())
    }

    /// What the device shares about one item.
    pub(super) fn card(&mut self, engine: &Inner, card: Card) -> Result<()> {
        let id = card.collection;
        let Some(name) = wire::clean_name(&card.name) else { return Ok(()) };
        if !facts(engine)?.concerns(self.device, id) {
            self.refused += 1;
            return Ok(());
        }
        if engine.db.collection(id)?.is_none() && !self.offering.contains(&id) {
            return Ok(());
        }
        if engine.db.installations_of(id)?.is_empty() {
            self.placeholder(engine, id, name)?;
            self.named.insert(id);
            let terms = Terms { scope: card.scope, chunking: card.chunking };
            if terms.scope.validate().is_ok() && terms.chunking.validate().is_ok() {
                self.terms.insert(id, terms);
            }
        }
        let known = releases::known(engine, id)?;
        for signed in card.releases.iter().filter(|signed| !known.contains(signed)) {
            self.release(engine, id, signed)?;
        }
        self.bundles.extend(card.metadata.map(|bundle| (id, bundle)));
        Ok(())
    }

    /// An item that is not in the library is listed under the name its owner
    /// gives it. If several people offer it, the first name stays.
    fn placeholder(&mut self, engine: &Inner, id: CollectionId, name: String) -> Result<()> {
        let retention = items::retention_from_api(engine.settings()?.default_retention);
        let device = self.device;
        let changed = engine.db.batch(|| {
            let known = engine.db.collection(id)?;
            let others = || -> Result<bool> {
                let offers = engine.db.offers(id)?;
                Ok(offers.iter().flat_map(|(_, devices)| devices).any(|offer| offer.device != device))
            };
            let collection = match known {
                Some(known) if known.name == name || others()? => return Ok(false),
                Some(known) => Collection { name, ..known },
                None => Collection { id, name, retention, following: None, created: now_unix() },
            };
            engine.db.save_collection(&collection)?;
            Ok(true)
        })?;
        if changed {
            self.described.insert(id);
        }
        Ok(())
    }

    /// Stores a release that is new, from anyone who has a say about the item.
    pub(super) fn release(&mut self, engine: &Inner, id: CollectionId, signed: &SignedBytes) -> Result<()> {
        let Ok(release) = verify_release(signed, now_unix()) else {
            self.refused += 1;
            return Ok(());
        };
        let record = release.record();
        let current = facts(engine)?;
        if record.collection != id || record.publisher == current.me || !current.concerns(record.publisher, id) {
            return Ok(());
        }
        friends::remember_device(engine, record.publisher, None, false)?;
        if releases::store(engine, &release)? {
            self.unsettled.insert(id);
            self.arrived.push(Arrival { collection: id, build: record.build, publisher: record.publisher });
        }
        Ok(())
    }

    /// Release history outranks what people say, so it has to be in place
    /// before that is taken in.
    fn settle(&mut self, engine: &Inner) -> Result<()> {
        while let Some(&id) = self.unsettled.first() {
            releases::settle(engine, id)?;
            self.unsettled.remove(&id);
            self.described.insert(id);
        }
        Ok(())
    }

    /// Everything the device can provide now, and then its version information,
    /// which is about these builds among others. Fails if some of it has to be
    /// asked for again; the rest is stored then.
    pub(super) fn offers(&mut self, engine: &Inner, offers: Vec<CollectionOffer>) -> Result<()> {
        let mut lost = false;
        for offer in &offers {
            let id = offer.collection;
            if !facts(engine)?.concerns(self.device, id) {
                self.refused += 1;
                continue;
            }
            // Without a card nothing is known about it, not even a name.
            if engine.db.collection(id)?.is_none() {
                lost |= self.named.contains(&id);
                continue;
            }
            let builds = &offer.builds[..offer.builds.len().min(MAX_BUILDS)];
            let listed = engine.db.batch(|| {
                let mut listed = BTreeSet::new();
                for build in builds {
                    engine.db.record_build(build.build, build.total_size, build.file_count)?;
                    let seen = engine.db.record_version(id, build.build, VersionEvent::Seen, now_unix());
                    if within_limits(seen)?.is_some() {
                        listed.insert(build.build);
                    }
                }
                Ok(listed)
            })?;
            self.offered.entry(id).or_default().extend(listed);
            let known = releases::known(engine, id)?;
            let releases = builds.iter().filter_map(|build| build.release.as_ref());
            for signed in releases.filter(|signed| !known.contains(signed)) {
                self.release(engine, id, signed)?;
            }
        }
        self.settle(engine)?;
        self.metadata(engine)?;
        for offer in offers {
            if !self.offered.contains_key(&offer.collection) || !self.heeds(engine, offer.collection)? {
                continue;
            }
            let claims = offer.builds.into_iter().flat_map(|build| build.claims);
            let mut new = false;
            engine.db.batch(|| {
                for claim in claims.filter(|claim| claim.contributor == Some(self.device)) {
                    new |= record(engine, offer.collection, claim)?;
                }
                Ok(())
            })?;
            if new {
                self.described.insert(offer.collection);
            }
        }
        // Whoever sees the item on offer can link it, which needs its rules.
        self.write_down(engine)?;
        let replaced = offered::replace(engine, self.device, &self.offered)?;
        self.content.extend(replaced.changed);
        if lost || replaced.lost {
            return Err(Error::new(ErrorKind::SourceChanged, "an item was withdrawn by others while it was offered"));
        }
        Ok(())
    }

    /// The device refuses to talk to this one, so nothing of it can be had.
    pub(super) fn turned_away(&mut self, engine: &Inner) -> Result<()> {
        social::turned_away(engine, self.device)?;
        self.content.extend(offered::replace(engine, self.device, &Offers::new())?.changed);
        Ok(())
    }

    fn metadata(&mut self, engine: &Inner) -> Result<()> {
        for (id, signed) in std::mem::take(&mut self.bundles) {
            if !self.heeds(engine, id)? {
                continue;
            }
            let held = known_builds(engine, id)?;
            let received = MetadataBundle::receive(&signed, &held, now_unix());
            let Ok(received) = received else {
                self.refused += 1;
                continue;
            };
            if received.from != self.device || received.collection != id {
                self.refused += 1;
                continue;
            }
            let heard = book(engine).read(|records| records.heard.get(&(self.device, id)).copied())?;
            // An older account would bring withdrawn statements back.
            if heard.is_some_and(|heard| received.issued_unix < heard) {
                continue;
            }
            let newer = heard != Some(received.issued_unix);
            let mut new = newer;
            engine.db.batch(|| {
                match received.order_only {
                    _ if !newer => {}
                    true => engine.db.withdraw_order_by(id, self.device)?,
                    false => engine.db.withdraw_statements_by(id, self.device)?,
                }
                for claim in received.claims {
                    new |= record(engine, id, claim)?;
                }
                within_limits(engine.db.relate_all(id, received.relations))?;
                Ok(())
            })?;
            if newer {
                self.heard.insert(id, received.issued_unix);
            }
            if new {
                self.described.insert(id);
            }
        }
        Ok(())
    }

    /// Notes what belongs to the sharing records.
    fn write_down(&mut self, engine: &Inner) -> Result<()> {
        let (device, terms, heard) = (self.device, std::mem::take(&mut self.terms), std::mem::take(&mut self.heard));
        let wanted = book(engine).read(|records| terms.iter().any(|(id, terms)| records.wants_terms(*id, terms)))?;
        if !wanted && heard.is_empty() {
            return Ok(());
        }
        book(engine).change(|records| {
            for (id, terms) in terms {
                if records.wants_terms(id, &terms) {
                    records.terms.insert(id, terms);
                }
            }
            records.heard.extend(heard.into_iter().map(|(id, issued)| ((device, id), issued)));
        })
    }

    /// Completes what was taken in and tells the rest of the app.
    pub(super) fn finish(mut self, engine: &Arc<Inner>) -> Result<()> {
        self.settle(engine)?;
        self.write_down(engine)?;
        if self.refused > 0 {
            tracing::warn!(count = self.refused, "left out what another device sent without the right to");
        }
        offered::tell(engine, &self.content);
        let described: Vec<_> = self.described.difference(&self.content).copied().collect();
        for &id in &described {
            items::description_changed(engine, id);
        }
        if !described.is_empty() {
            engine.emit(Event::SharingChanged);
        }
        for arrival in self.arrived {
            awaited::arrived(engine, arrival)?;
        }
        awaited::look_again(engine)
    }
}
