//! What two devices say to each other inside `udm-network`'s opaque messages:
//! display names, group histories, signed releases, version information and
//! "there is news".
//!
//! One version byte, then `postcard`. Everything that arrives is bounded here
//! before anything looks at it; what it means is checked by `udm-sharing`.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use udm_api::MAX_OFFER_TEXT;
use udm_core::release::SignedBytes;
use udm_core::{
    BuildId, ChunkingParams, CollectionId, ContentHash, DeviceId, Error, ErrorKind, GroupId, OfferId, Result,
    TrackedScope,
};
use udm_network::MAX_SYNC_BYTES;

const VERSION: u8 = 1;

/// Longest display name accepted or sent, in characters.
pub(super) const MAX_DEVICE_NAME: usize = 64;
const MAX_HINT_BYTES: usize = 2048;
/// Groups asked about in one message.
pub(super) const MAX_GROUPS: usize = 256;
pub(super) const MAX_SUMMARY: usize = 128;
/// Group entries in one message; the rest follows in the next round.
pub(super) const MAX_ENTRIES: usize = 4096;
pub(super) const MAX_CARDS: usize = 1024;
/// Members whose whereabouts are passed on in one message.
pub(super) const MAX_MEMBERS: usize = 256;
/// The newest releases of each publisher that are passed on.
pub(super) const MAX_RELEASES: usize = 64;
/// Releases passed on about one item, of all publishers together.
pub(super) const MAX_CARD_RELEASES: usize = 256;
/// Offers between two devices at once, each of another item.
pub(super) const MAX_OFFERS: usize = 128;
/// Installed versions told at once.
pub(super) const MAX_VERSIONS: usize = 512;
/// Room for what a message carries besides its framing.
pub(super) const ROOM: usize = MAX_SYNC_BYTES - 64 * 1024;
/// The part of the room that group histories may take.
pub(super) const GROUP_ROOM: usize = ROOM / 2;
/// What is sent of a group's history to someone who leaves it.
pub(super) const PARTING_ROOM: usize = 256 * 1024;
/// Version information larger than this is not sent.
pub(super) const MAX_BUNDLE_BYTES: usize = 1024 * 1024;
/// The answer to an invitation must fit what the network accepts. Small in tests
/// of this module, where no group gets a history of that size.
pub(super) const JOIN_ROOM: usize = if cfg!(test) { 2048 } else { 900 * 1024 };

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Request {
    /// "Here is what I have of our groups; what is new, and what do you share
    /// with me?"
    Exchange(Ask),
    /// Entries of a group that the receiver will not be able to ask for any
    /// more, for example the one that removes it.
    Departed { group: GroupId, entries: Vec<SignedBytes> },
    /// "Something changed, ask again."
    News,
    /// Offers, answers and installed versions. A device whose app is from
    /// before this says that it could not answer.
    Social(Social),
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Reply {
    Exchange(Answer),
    Done,
    /// What the answering device has to say in return.
    Social(Social),
    /// Too much at once; ask again later.
    Later,
}

/// Everything one device has to tell another about offers between the two and
/// about what it has installed. Each message replaces the one before, so that a
/// lost or repeated one does no harm.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Social {
    /// Drawn anew each time the sender's app starts.
    pub run: u64,
    /// Counts the messages of a run. No clock is asked: it may be wrong.
    pub number: u64,
    /// The offers that are open to the receiver, the newest first, one for each
    /// item.
    pub offers: Vec<WireOffer>,
    /// What the sender did with the receiver's offers.
    pub answers: Vec<(OfferId, WireAnswer)>,
    /// The version installed of each item the two share.
    pub versions: Vec<(CollectionId, BuildId)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct WireOffer {
    pub id: OfferId,
    pub collection: CollectionId,
    pub build: BuildId,
    pub text: String,
    /// The version cannot be had from the sender for now.
    pub gone: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum WireAnswer {
    /// The offer arrived.
    Received,
    Getting {
        done: u64,
        total: u64,
    },
    HasIt,
    NotNow,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Ask {
    pub name: String,
    /// Where the sender can be reached next time.
    pub hints: Vec<u8>,
    pub groups: Vec<(GroupId, Vec<ContentHash>)>,
    /// Shared items are sent in the order of their ids, a message at a time:
    /// those after this one, or from the start.
    pub after: Option<CollectionId>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Answer {
    pub name: String,
    pub hints: Vec<u8>,
    pub groups: Vec<GroupNews>,
    /// Where the other members of those groups can be found, so that they can
    /// reach each other without the one who invited them.
    pub members: Vec<Member>,
    pub cards: Vec<Card>,
    /// There are more cards after the last one.
    pub more: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct GroupNews {
    pub group: GroupId,
    /// What the asker lacks, ancestors first.
    pub entries: Vec<SignedBytes>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Member {
    pub device: DeviceId,
    pub name: String,
    pub hints: Vec<u8>,
}

/// What the sender shares with the receiver about one collection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Card {
    pub collection: CollectionId,
    pub name: String,
    /// Which files are tracked and how they are cut, so that whoever links a
    /// folder gets the same versions and blocks.
    pub scope: TrackedScope,
    pub chunking: ChunkingParams,
    pub releases: Vec<SignedBytes>,
    /// The sender's own version information, see `udm_sharing::metadata`.
    pub metadata: Option<SignedBytes>,
}

/// What an invitee sends to the inviter.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Join {
    pub name: String,
    pub hints: Vec<u8>,
    /// `udm_sharing::Acceptance`.
    pub acceptance: Vec<u8>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Joined {
    pub name: String,
    /// The group's history from its start; empty for a friend.
    pub entries: Vec<SignedBytes>,
}

fn too_much() -> Error {
    Error::new(ErrorKind::LimitExceeded, "the other device sends too much at once")
}

pub(super) fn encode<T: Serialize>(message: &T) -> Result<Vec<u8>> {
    let bytes = postcard::to_extend(message, vec![VERSION])
        .map_err(|e| Error::internal(format!("could not encode a message: {e}")))?;
    if bytes.len() > MAX_SYNC_BYTES {
        return Err(too_much());
    }
    Ok(bytes)
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let unreadable = || Error::malformed("a message from another device could not be read");
    if bytes.len() > MAX_SYNC_BYTES {
        return Err(too_much());
    }
    let (&version, body) = bytes.split_first().ok_or_else(unreadable)?;
    if version != VERSION {
        return Err(Error::new(ErrorKind::Unsupported, "the other device uses a newer version of this app"));
    }
    let (message, rest) = postcard::take_from_bytes(body).map_err(|_| unreadable())?;
    if !rest.is_empty() {
        return Err(unreadable());
    }
    Ok(message)
}

fn bounded(within: bool) -> Result<()> {
    if within { Ok(()) } else { Err(too_much()) }
}

fn social_within(social: &Social) -> Result<()> {
    bounded(
        social.offers.len() <= MAX_OFFERS
            && social.offers.iter().all(|offer| offer.text.len() <= 4 * MAX_OFFER_TEXT)
            && social.answers.len() <= MAX_OFFERS
            && social.versions.len() <= MAX_VERSIONS,
    )
}

pub(super) fn request(bytes: &[u8]) -> Result<Request> {
    let request: Request = decode(bytes)?;
    match &request {
        Request::Exchange(ask) => bounded(
            ask.name.len() <= 4 * MAX_DEVICE_NAME
                && ask.hints.len() <= MAX_HINT_BYTES
                && ask.groups.len() <= MAX_GROUPS
                && ask.groups.iter().all(|(_, summary)| summary.len() <= MAX_SUMMARY),
        )?,
        Request::Departed { entries, .. } => bounded(entries.len() <= MAX_ENTRIES)?,
        Request::News => {}
        Request::Social(social) => social_within(social)?,
    }
    Ok(request)
}

pub(super) fn reply(bytes: &[u8]) -> Result<Reply> {
    let reply: Reply = decode(bytes)?;
    if let Reply::Exchange(answer) = &reply {
        let entries: usize = answer.groups.iter().map(|news| news.entries.len()).sum();
        bounded(
            answer.name.len() <= 4 * MAX_DEVICE_NAME
                && answer.hints.len() <= MAX_HINT_BYTES
                && answer.groups.len() <= MAX_GROUPS
                && entries <= MAX_ENTRIES
                && answer.members.len() <= MAX_MEMBERS
                && answer
                    .members
                    .iter()
                    .all(|m| m.name.len() <= 4 * MAX_DEVICE_NAME && m.hints.len() <= MAX_HINT_BYTES)
                && answer.cards.len() <= MAX_CARDS
                && answer.cards.iter().all(|card| card.releases.len() <= MAX_CARD_RELEASES),
        )?;
    }
    if let Reply::Social(social) = &reply {
        social_within(social)?;
    }
    Ok(reply)
}

pub(super) fn join(bytes: &[u8]) -> Result<Join> {
    let join: Join = decode(bytes)?;
    bounded(join.name.len() <= 4 * MAX_DEVICE_NAME && join.hints.len() <= MAX_HINT_BYTES)?;
    Ok(join)
}

pub(super) fn joined(bytes: &[u8]) -> Result<Joined> {
    let joined: Joined = decode(bytes)?;
    bounded(joined.name.len() <= 4 * MAX_DEVICE_NAME && joined.entries.len() <= MAX_ENTRIES)?;
    Ok(joined)
}

/// Bytes a signed record takes in a message.
pub(super) fn size_of_signed(signed: &SignedBytes) -> usize {
    signed.payload.len() + signed.signature.len() + 40
}

/// Characters that would let a text pose as other text around it.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

/// A name from somewhere else, fit to be shown: printable, bounded, without
/// characters that are [`hidden`].
pub(super) fn clean_name(name: &str) -> Option<String> {
    let cleaned: String = name.chars().filter(|c| !hidden(*c)).take(MAX_DEVICE_NAME).collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

/// The words of an offer, on one line and fit to be shown. Empty if there are
/// none.
pub(super) fn clean_text(text: &str) -> String {
    let words = text.split(char::is_whitespace).map(|word| word.chars().filter(|c| !hidden(*c)).collect::<String>());
    let line = words.filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
    line.chars().take(MAX_OFFER_TEXT).collect::<String>().trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_versioned_bounded_and_complete() {
        let bytes = encode(&Request::News).unwrap();
        assert!(matches!(request(&bytes), Ok(Request::News)));
        let mut newer = bytes.clone();
        newer[0] = 2;
        assert_eq!(request(&newer).unwrap_err().kind(), ErrorKind::Unsupported);
        assert_eq!(request(&[&bytes[..], &[0]].concat()).unwrap_err().kind(), ErrorKind::Malformed);
        assert_eq!(request(&[]).unwrap_err().kind(), ErrorKind::Malformed);
        assert_eq!(request(&vec![1; MAX_SYNC_BYTES + 1]).unwrap_err().kind(), ErrorKind::LimitExceeded);
        let many = vec![(GroupId::new(), Vec::new()); MAX_GROUPS + 1];
        let ask = Ask { name: String::new(), hints: Vec::new(), groups: many, after: None };
        let bytes = encode(&Request::Exchange(ask)).unwrap();
        assert_eq!(request(&bytes).unwrap_err().kind(), ErrorKind::LimitExceeded);
    }

    /// The requests an app from before offers knows.
    #[derive(Debug, Serialize, Deserialize)]
    enum Former {
        Exchange(Ask),
        Departed { group: GroupId, entries: Vec<SignedBytes> },
        News,
    }

    #[test]
    fn an_app_from_before_offers_reads_everything_else() {
        let news = encode(&Request::News).unwrap();
        assert!(matches!(decode(&news), Ok(Former::News)));
        let ask = Ask { name: "Sam".into(), hints: Vec::new(), groups: Vec::new(), after: None };
        assert!(
            matches!(decode(&encode(&Request::Exchange(ask)).unwrap()), Ok(Former::Exchange(ask)) if ask.name == "Sam")
        );
        let entries = Request::Departed { group: GroupId::new(), entries: Vec::new() };
        assert!(matches!(decode(&encode(&entries).unwrap()), Ok(Former::Departed { .. })));

        // It takes the new one for damaged and answers that it could not.
        let social = encode(&Request::Social(Social::default())).unwrap();
        assert_eq!(decode::<Former>(&social).unwrap_err().kind(), ErrorKind::Malformed);
    }

    #[test]
    fn names_from_elsewhere_cannot_disguise_themselves() {
        assert_eq!(clean_name("  Alex\u{202e}\n "), Some("Alex".into()));
        assert_eq!(clean_name("\u{200b} \t"), None);
        assert_eq!(clean_name(&"a".repeat(500)).unwrap().chars().count(), MAX_DEVICE_NAME);
    }
}
