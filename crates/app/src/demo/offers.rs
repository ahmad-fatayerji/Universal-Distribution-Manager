//! Offers in the sample world: a few at the start, and states that follow the
//! jobs as the engine's follow what really happens.

use udm_api::*;

use super::seed::{self, GB, MB, NOW, Trouble, id};
use super::state::{State, not_found};

/// How often a progress is told.
const TELL_EVERY: f32 = 0.5;

fn offer_id(n: u128) -> OfferId {
    id(2_000 + n)
}

fn gone() -> Error {
    Error::new(ErrorKind::NotFound, "this offer is not there any more")
}

fn to(who: u8, state: OfferState) -> OfferedTo {
    let heard = (state != OfferState::NotReached).then_some(NOW - 1_800);
    OfferedTo { who: seed::peer(who), state, heard }
}

impl State {
    /// What was sent and received before the app was opened.
    pub(super) fn seed_offers(&mut self) {
        let named = |name: &str| self.items.iter().find(|item| item.info.name == name);
        let installed = |name: &str| named(name).and_then(|item| Some((item.info.id, item.current()?.label())));
        let crew = self.groups.first().map(|group| Audience::Group { id: group.id, name: group.name.clone() });
        let mut sent = Vec::new();
        if let (Some((item, version)), Some(crew)) = (installed("Project Meridian"), crew) {
            sent.push(Offer {
                id: offer_id(1),
                item,
                name: "Project Meridian".into(),
                version,
                available: true,
                audience: vec![crew],
                invitation: None,
                text: Some("This is the build we play on Friday.".into()),
                made: NOW - 3 * 3_600,
                // What Robin does follows the upload to Robin, where one runs.
                people: vec![
                    to(2, OfferState::HasIt),
                    to(1, OfferState::Getting { done_bytes: 0, total_bytes: 3 * GB }),
                    to(3, OfferState::NotReached),
                ],
            });
        }
        if let Some((item, version)) = installed("Nebula Cinematic Asset Library") {
            sent.push(Offer {
                id: offer_id(2),
                item,
                name: "Nebula Cinematic Asset Library".into(),
                version,
                available: true,
                audience: vec![Audience::Friend { id: seed::device(2), name: "Alex".into() }],
                invitation: None,
                text: None,
                made: NOW - seed::DAY,
                people: vec![to(2, OfferState::NotNow)],
            });
        }
        let meridian = named("Project Meridian").and_then(|item| {
            let version = item.versions.iter().find(|version| !version.is_current && !version.peers.is_empty())?;
            Some(IncomingOffer {
                id: offer_id(10),
                from: seed::peer(1),
                item: item.info.id,
                name: item.info.name.clone(),
                folder: OfferedFolder::Here,
                version: version.clone(),
                text: Some("The harbour crash is fixed, grab it before Friday.".into()),
                received: NOW - 900,
                state: IncomingState::Open,
            })
        });
        let shared = self.shared.iter().zip([(2, None), (3, Some("Last summer, all of it."))]);
        let shared = shared.zip(11..).filter_map(|((item, (from, text)), n)| {
            Some(IncomingOffer {
                id: offer_id(n),
                from: seed::peer(from),
                item: item.collection,
                name: item.name.clone(),
                folder: match &item.suggested_match {
                    Some(folder) => OfferedFolder::LooksLike(folder.clone()),
                    None => OfferedFolder::NotHere,
                },
                version: item.versions.first()?.clone(),
                text: text.map(Into::into),
                received: NOW - 3_600 * n as i64,
                state: IncomingState::Open,
            })
        });
        self.incoming = meridian.into_iter().chain(shared).collect();
        self.sent = sent;
    }

    /// The offer that goes with the version Robin publishes while the app is
    /// open.
    pub(super) fn receive_offer(&mut self, item: CollectionId, version: VersionInfo, events: &mut Vec<Event>) {
        let Ok(at) = self.index(item) else { return };
        let offer = IncomingOffer {
            id: offer_id(20),
            from: seed::peer(1),
            item,
            name: self.items[at].info.name.clone(),
            folder: OfferedFolder::Here,
            version,
            text: Some("New colours are in.".into()),
            received: NOW + self.clock,
            state: IncomingState::Open,
        };
        events.push(Event::OfferReceived { offer: offer.id, from: offer.from.name.clone(), name: offer.name.clone() });
        events.push(Event::OffersChanged);
        self.incoming.insert(0, offer);
    }

    pub(super) fn offers(&self) -> Vec<Offer> {
        let mut offers = self.sent.clone();
        for offer in &mut offers {
            // Removed since it was offered, to free up space.
            offer.available = self.items.iter().any(|item| {
                let here = |version: &VersionInfo| version.is_current || version.kept_bytes > 0;
                item.info.id == offer.item && item.versions.iter().any(|v| v.build == offer.version.build && here(v))
            });
            for person in &mut offer.people {
                let upload = self.jobs.iter().find(|job| {
                    job.info.collection == Some(offer.item)
                        && job.info.person.as_ref().is_some_and(|to| to.id == person.who.id)
                });
                if !matches!(person.state, OfferState::Getting { .. }) {
                    continue;
                }
                person.state = match upload.map(|job| &job.info.state) {
                    Some(JobState::Running(live) | JobState::Paused(live)) => OfferState::Getting {
                        done_bytes: live.progress.done_bytes,
                        total_bytes: live.progress.total_bytes.unwrap_or_default(),
                    },
                    Some(JobState::Completed(_)) => OfferState::HasIt,
                    _ => OfferState::Offered,
                };
            }
        }
        offers
    }

    pub(super) fn incoming_offers(&self) -> Vec<IncomingOffer> {
        let mut offers = self.incoming.clone();
        for offer in &mut offers {
            let here = self.items.iter().find(|item| item.info.id == offer.item);
            if here.is_some() {
                offer.folder = OfferedFolder::Here;
            }
            let wanted = UpdateSource::Version { item: offer.item, build: offer.version.build };
            let getting = self.jobs.iter().any(|job| {
                job.info.state.is_active() && job.info.update.as_ref().is_some_and(|update| update.source == wanted)
            });
            if getting {
                offer.state = IncomingState::Getting;
            } else if here.and_then(|item| item.current()).is_some_and(|now| now.build == offer.version.build) {
                offer.state = IncomingState::HasIt;
            }
        }
        offers
    }

    /// Says from time to time that a progress has moved on.
    pub(super) fn tell_of_progress(&mut self, seconds: f32, events: &mut Vec<Event>) {
        let watched = self.jobs.iter().any(|job| {
            matches!(job.info.state, JobState::Running(_)) && (job.info.person.is_some() || job.info.update.is_some())
        });
        if watched {
            self.offers_told += seconds;
        }
        if self.offers_told >= TELL_EVERY {
            self.offers_told = 0.0;
            events.push(Event::OffersChanged);
        }
    }

    pub(super) fn offer(&mut self, request: OfferRequest) -> Result<OfferId> {
        if (request.audience.is_empty() && request.invitation.is_none()) || !request.allow_uploads {
            return Err(Error::new(ErrorKind::NotPossible, "choose who and allow uploads"));
        }
        if let Some(invitation) = request.invitation {
            self.check_waits(invitation)?;
        }
        let version = self.version_here(request.item, request.build)?.label();
        for &before in &request.follows {
            match self.relate_versions(request.item, request.build, RelationChoice::Newer, before) {
                Err(error) if error.kind() != ErrorKind::Conflict => return Err(error),
                _ => {}
            }
        }
        let name = self.items[self.index(request.item)?].info.name.clone();
        let mut people: Vec<PeerRef> = Vec::new();
        for audience in &request.audience {
            match audience {
                Audience::Friend { id, .. } => {
                    let friend = self.friends.iter().find(|friend| friend.id == *id && !friend.blocked);
                    let friend = friend.ok_or_else(not_found)?;
                    people.push(PeerRef { id: *id, name: friend.name.clone(), presence: friend.presence });
                }
                Audience::Group { id, .. } => {
                    let group = self.groups.iter().find(|group| group.id == *id).ok_or_else(not_found)?;
                    people.extend(group.members.iter().filter(|member| !member.is_me).map(|member| PeerRef {
                        id: member.device,
                        name: member.name.clone(),
                        presence: member.presence,
                    }));
                }
            }
        }
        people.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        people.dedup_by_key(|person| person.id);
        self.set_sharing(true);
        for offer in self.sent.iter_mut().filter(|offer| offer.item == request.item) {
            let covered = |id: DeviceId| people.iter().any(|person| person.id == id);
            offer.audience.retain(|audience| {
                !request.audience.contains(audience) && !matches!(audience, Audience::Friend { id, .. } if covered(*id))
            });
            offer.people.retain(|person| !covered(person.who.id));
            offer.invitation = offer.invitation.filter(|waits| Some(*waits) != request.invitation);
        }
        self.sent.retain(|offer| !offer.audience.is_empty() || offer.invitation.is_some());
        self.clock += 1;
        let id = offer_id(1_000 + self.clock as u128);
        let text: String = request.text.unwrap_or_default().trim().chars().take(MAX_OFFER_TEXT).collect();
        let made = NOW + self.clock;
        let people = people.into_iter().map(|who| {
            let (state, heard) = match who.presence {
                Presence::Offline => (OfferState::NotReached, None),
                _ => (OfferState::Offered, Some(made)),
            };
            OfferedTo { who, state, heard }
        });
        let offer = Offer {
            id,
            item: request.item,
            name,
            version,
            available: true,
            audience: request.audience,
            invitation: request.invitation,
            text: Some(text).filter(|text| !text.is_empty()),
            made,
            people: people.collect(),
        };
        self.sent.insert(0, offer);
        Ok(id)
    }

    pub(super) fn withdraw_offer(&mut self, id: OfferId) -> Result<()> {
        let before = self.sent.len();
        self.sent.retain(|offer| offer.id != id);
        if self.sent.len() == before { Err(gone()) } else { Ok(()) }
    }

    pub(super) fn answer_offer(&mut self, id: OfferId, answer: OfferAnswer) -> Result<()> {
        let OfferAnswer::NotNow = answer;
        self.incoming.iter_mut().find(|offer| offer.id == id).ok_or_else(gone)?.state = IncomingState::NotNow;
        Ok(())
    }

    /// Robin is one version behind and Sam two, Alex has the same one.
    pub(super) fn friend_versions(&self, item: CollectionId) -> Vec<FriendVersion> {
        let Ok(at) = self.index(item) else { return Vec::new() };
        let item = &self.items[at];
        if item.info.name != "Project Meridian" {
            return Vec::new();
        }
        let Some(mine) = item.current() else { return Vec::new() };
        let named = |title: &str| item.versions.iter().find(|version| version.title.as_deref() == Some(title));
        let entry = |who: u8, version: &VersionInfo, download_bytes| FriendVersion {
            who: seed::peer(who),
            version: version.label(),
            heard: NOW - i64::from(who) * 1_200,
            download_bytes: Some(download_bytes),
        };
        let mut found = vec![entry(2, mine, 0)];
        found.extend(named("V1.4.0").map(|older| entry(1, older, 2 * GB + 100 * MB)));
        found.extend(named("V1.3.9").map(|oldest| entry(3, oldest, 3 * GB + 600 * MB)));
        found
    }

    /// A made-up but steady estimate for the sides of the sample world.
    pub(super) fn estimate_patch(&self, base: &PatchBase, new: &PatchTarget) -> Result<Option<PatchEstimate>> {
        // What a changed folder holds is not known before somebody reads it.
        let installed = |folder: &std::path::Path| {
            let item = self.items.iter().find(|item| item.info.path == folder)?;
            item.current().filter(|_| item.trouble != Trouble::Changed)
        };
        let known = |item: CollectionId, build: BuildId| {
            let versions = &self.items[self.index(item)?].versions;
            versions.iter().find(|version| version.build == build).ok_or_else(not_found)
        };
        let from = match base {
            PatchBase::OldFolder(folder) => installed(folder),
            PatchBase::KnownVersion { item, build } => Some(known(*item, *build)?),
            PatchBase::FileList(_) => None,
        };
        let to = match new {
            PatchTarget::Folder(folder) => installed(folder),
            PatchTarget::KnownVersion { item, build } => Some(known(*item, *build)?),
        };
        let (Some(from), Some(to)) = (from, to) else { return Ok(None) };
        let same = from.build == to.build;
        let count = |n: u64| if same { 0 } else { n };
        Ok(Some(PatchEstimate {
            estimated_bytes: count(from.full_size.abs_diff(to.full_size) + to.full_size / 25),
            changed_files: count(to.file_count / 20 + 1),
            added_files: count(12.min(to.file_count)),
            removed_files: count(3.min(from.file_count)),
            full_size: to.full_size,
        }))
    }
}
