//! What there is to say about friends and one folder, in one line: beside
//! *Offer…* on its page, and in its row on Home. Of several things only the first
//! that applies is said.

use udm_api::{
    Audience, BuildId, CollectionId, DeviceId, FriendVersion, GroupId, InvitationId, Offer, OfferState, PeerRef,
    Presence, Relationship, VersionInfo, peer_names,
};

use crate::nav::OfferTo;

/// Whose disc stands before the line.
#[derive(Debug, Clone)]
pub enum Whom {
    People(Vec<PeerRef>),
    Group,
    /// Whoever will use an invitation.
    New,
}

#[derive(Debug, Clone)]
pub struct FriendLine {
    pub whom: Whom,
    pub words: String,
    /// Whom the offer page is about after a click on it.
    pub to: OfferTo,
}

/// The offers of the version that is installed, the newest first.
struct Offered<'a>(Vec<&'a Offer>);

impl<'a> Offered<'a> {
    fn of(offers: &'a [Offer], item: CollectionId, installed: BuildId) -> Self {
        Self(offers.iter().filter(|offer| offer.item == item && offer.version.build == installed).collect())
    }

    fn who(&self, is: impl Fn(OfferState) -> bool) -> Vec<PeerRef> {
        let mut found: Vec<PeerRef> = Vec::new();
        for person in self.0.iter().flat_map(|offer| &offer.people).filter(|person| is(person.state)) {
            if !found.iter().any(|known| known.id == person.who.id) {
                found.push(person.who.clone());
            }
        }
        found
    }

    fn invitation(&self) -> Option<InvitationId> {
        self.0.iter().find_map(|offer| offer.invitation)
    }

    /// The offer to a group that somebody has still to answer, and how many have
    /// the version.
    fn group(&self) -> Option<(GroupId, usize, usize)> {
        self.0.iter().filter(|offer| !offer.is_answered()).find_map(|offer| {
            let group = offer.audience.iter().find_map(|audience| match audience {
                Audience::Group { id, .. } => Some(*id),
                Audience::Friend { .. } => None,
            })?;
            let have = offer.people.iter().filter(|person| person.state == OfferState::HasIt).count();
            (!offer.people.is_empty()).then_some((group, have, offer.people.len()))
        })
    }

    /// Where a click on a line about `who` leads: to the group they were offered
    /// it with, or to them.
    fn leads_to(&self, who: DeviceId) -> OfferTo {
        let offer = self.0.iter().find(|offer| offer.people.iter().any(|person| person.who.id == who));
        let to = offer.into_iter().flat_map(|offer| &offer.audience).find_map(|audience| match audience {
            Audience::Friend { id, .. } if *id == who => Some(OfferTo::Friend(who)),
            Audience::Group { id, .. } => Some(OfferTo::Group(*id)),
            Audience::Friend { .. } => None,
        });
        to.unwrap_or(OfferTo::Friend(who))
    }

    fn about(&self, who: Vec<PeerRef>, words: impl FnOnce(&str, bool) -> String) -> Option<FriendLine> {
        let first = who.first()?.id;
        let words = words(&peer_names(&who), who.len() > 1);
        Some(FriendLine { to: self.leads_to(first), whom: Whom::People(who), words })
    }
}

/// "Nobody has it yet", "3 of 5 have it", "All 5 have it".
pub fn how_many(have: usize, all: usize) -> String {
    match have {
        0 => "Nobody has it yet".into(),
        _ if have == all => format!("All {all} have it"),
        _ => format!("{have} of {all} have it"),
    }
}

fn is_offered(state: OfferState) -> bool {
    matches!(state, OfferState::Offered | OfferState::AppTooOld)
}

/// Beside *Offer…* on the page of a folder.
pub fn beside_offer(
    item: CollectionId,
    installed: &VersionInfo,
    versions: &[VersionInfo],
    offers: &[Offer],
    have: &[FriendVersion],
) -> Option<FriendLine> {
    let offered = Offered::of(offers, item, installed.build);
    let are = |many: bool| if many { "are" } else { "is" };
    let has = |many: bool| if many { "have" } else { "has" };
    let same = || {
        let mut who = offered.who(|state| state == OfferState::HasIt);
        let said = have.iter().filter(|friend| friend.version.build == installed.build);
        for friend in said {
            if !who.iter().any(|known| known.id == friend.who.id) {
                who.push(friend.who.clone());
            }
        }
        who
    };
    let older = || {
        let is_older = |friend: &&FriendVersion| {
            let version = versions.iter().find(|version| version.build == friend.version.build);
            friend.version.title.is_some()
                && version.is_some_and(|version| matches!(version.relationship, Relationship::Older(_)))
        };
        let friend = have.iter().filter(is_older).min_by_key(|friend| friend.who.presence == Presence::Offline)?;
        let title = friend.version.title.clone()?;
        offered.about(vec![friend.who.clone()], |name, _| format!("{name} has {title}"))
    };
    let getting = offered.who(|state| matches!(state, OfferState::Getting { .. }));
    offered
        .about(getting, |names, many| format!("{names} {} getting it", are(many)))
        .or_else(|| {
            let (group, have, all) = offered.group()?;
            Some(FriendLine { whom: Whom::Group, words: how_many(have, all), to: OfferTo::Group(group) })
        })
        .or_else(|| offered.about(offered.who(is_offered), |names, _| format!("Offered to {names}")))
        .or_else(|| {
            let waits = offered.who(|state| state == OfferState::NotReached);
            offered.about(waits, |names, _| format!("Waits for {names}"))
        })
        .or_else(|| {
            let refused = offered.who(|state| state == OfferState::NotNow);
            offered.about(refused, |names, _| format!("{names} said not now"))
        })
        .or_else(|| offered.about(same(), |names, many| format!("{names} {} it too", has(many))))
        .or_else(|| {
            let invitation = offered.invitation()?;
            let words = "Invitation not used yet".into();
            Some(FriendLine { whom: Whom::New, words, to: OfferTo::Invited(invitation) })
        })
        .or_else(older)
}

#[allow(dead_code)] // For Home, which is built next.
/// What became of an offer, after the version in a row of Home: "3 of 5 have it".
/// What has ended is said until the folder was opened, for which `seen` stands.
pub fn on_home(item: CollectionId, installed: BuildId, offers: &[Offer], seen: bool) -> Option<String> {
    let offered = Offered::of(offers, item, installed);
    let names = |is: &dyn Fn(OfferState) -> bool| {
        let who = offered.who(is);
        (!who.is_empty()).then(|| (peer_names(&who), who.len() > 1))
    };
    if let Some((names, many)) = names(&|state| matches!(state, OfferState::Getting { .. })) {
        return Some(format!("{names} {} getting it", if many { "are" } else { "is" }));
    }
    if let Some((_, have, all)) = offered.group() {
        let words = how_many(have, all);
        return Some(match have {
            0 => "nobody has it yet".into(),
            _ if have == all => format!("all {all} have it"),
            _ => words,
        });
    }
    if let Some((names, _)) = names(&is_offered) {
        return Some(format!("offered to {names}"));
    }
    if let Some((names, _)) = names(&|state| state == OfferState::NotReached) {
        return Some(format!("waits for {names}"));
    }
    if offered.invitation().is_some() {
        return Some("invitation not used yet".into());
    }
    if seen {
        return None;
    }
    if let Some((names, _)) = names(&|state| state == OfferState::NotNow) {
        return Some(format!("{names} said not now"));
    }
    names(&|state| state == OfferState::HasIt)
        .map(|(names, many)| format!("{names} {} it too", if many { "have" } else { "has" }))
}

#[allow(dead_code)] // For Home, which is built next.
/// How far somebody is who is getting this folder's version from here.
pub fn getting(item: CollectionId, offers: &[Offer]) -> Option<(PeerRef, u64, u64)> {
    let people = offers.iter().filter(|offer| offer.item == item).flat_map(|offer| &offer.people);
    people.into_iter().find_map(|person| match person.state {
        OfferState::Getting { done_bytes, total_bytes } => Some((person.who.clone(), done_bytes, total_bytes)),
        _ => None,
    })
}
