//! The `udm/1` protocol: one request and one answer per QUIC stream.
//!
//! A message is `tag (1) | length (u32 LE) | postcard body`. The length is
//! checked against the limit of its tag before anything is allocated. A blob
//! answer continues after its message with one item per requested blob:
//! `encoding (1) | length (u32 LE) | bytes`. A manifest answer continues with
//! the zstd-compressed manifest up to the end of the stream.

use std::time::Duration;

use iroh::endpoint::RecvStream;
use serde::{Deserialize, Serialize};
use udm_core::limits::{MAX_BLOB_BYTES, MAX_MANIFEST_BYTES};
use udm_core::{BlobRef, BuildId, CollectionId, DeviceId, Error, ErrorKind, Result};

use crate::host::{BuildOffer, CollectionOffer};

pub(crate) const ALPN: &[u8] = b"udm/1";
pub(crate) const VERSION: u16 = 1;

pub(crate) const MAX_AVAILABILITY: usize = 4096;
pub(crate) const MAX_FETCH_BLOBS: usize = 512;
/// Total size of the blobs of one request, unless it asks for a single one.
pub(crate) const MAX_FETCH_BYTES: u64 = 32 * 1024 * 1024;
/// Largest message of [`crate::Node::sync`], in either direction.
pub const MAX_SYNC_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_OFFER_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_INVITATION_BYTES: usize = 64 * 1024;
pub(crate) const MAX_INVITATION_REPLY_BYTES: usize = 1024 * 1024;
const MAX_OFFERED_COLLECTIONS: usize = 1024;
const MAX_OFFERED_BUILDS: usize = 256;
const MAX_OFFERED_CLAIMS: usize = 16;
const MAX_SIGNED_BYTES: usize = 64 * 1024;

pub(crate) const ITEM_HEADER: usize = 5;
pub(crate) const ITEM_RAW: u8 = 0;
pub(crate) const ITEM_ZSTD: u8 = 1;
pub(crate) const ITEM_MISSING: u8 = 2;

/// Requests that are treated specially before their body is read.
pub(crate) const TAG_OFFERS: u8 = 2;
pub(crate) const TAG_SYNC: u8 = 6;
pub(crate) const TAG_INVITE: u8 = 7;
pub(crate) const TAG_PING: u8 = 8;

/// Room for the postcard framing around a byte payload of the given size.
const SLACK: usize = 16;

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum Request {
    Hello { min: u16, max: u16 },
    Offers,
    Manifest { collection: CollectionId, build: BuildId },
    Availability { collection: CollectionId, blobs: Vec<BlobRef> },
    Fetch { collection: CollectionId, blobs: Vec<BlobRef> },
    Sync(Vec<u8>),
    Invite(Vec<u8>),
    Ping,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum Response {
    Welcome {
        version: u16,
    },
    Offers(Vec<CollectionOffer>),
    /// Followed by the compressed manifest, `raw_len` bytes once unpacked.
    Manifest {
        raw_len: u64,
    },
    /// Bit `i` of byte `i / 8`: the `i`-th asked blob is available.
    Availability(Vec<u8>),
    Blobs,
    Sync(Vec<u8>),
    Invite(Vec<u8>),
    Pong,
    /// Unknown and not permitted look exactly like this.
    NotAvailable,
    Refused,
    Failed,
}

/// Messages that carry their own tag and size limit.
pub(crate) trait Message: Serialize + for<'de> Deserialize<'de> {
    fn tag(&self) -> u8;
    /// Largest body for a tag, or `None` for an unknown tag.
    fn limit(tag: u8) -> Option<usize>;
}

impl Message for Request {
    fn tag(&self) -> u8 {
        match self {
            Self::Hello { .. } => 1,
            Self::Offers => TAG_OFFERS,
            Self::Manifest { .. } => 3,
            Self::Availability { .. } => 4,
            Self::Fetch { .. } => 5,
            Self::Sync(_) => TAG_SYNC,
            Self::Invite(_) => TAG_INVITE,
            Self::Ping => TAG_PING,
        }
    }

    fn limit(tag: u8) -> Option<usize> {
        // A blob reference is a 32 byte hash and a length of at most 5 bytes.
        const REF: usize = 37;
        Some(match tag {
            1..=3 | TAG_PING => 64,
            4 => 32 + MAX_AVAILABILITY * REF,
            5 => 32 + MAX_FETCH_BLOBS * REF,
            TAG_SYNC => MAX_SYNC_BYTES + SLACK,
            TAG_INVITE => MAX_INVITATION_BYTES + SLACK,
            _ => return None,
        })
    }
}

impl Message for Response {
    fn tag(&self) -> u8 {
        match self {
            Self::Welcome { .. } => 65,
            Self::Offers(_) => 66,
            Self::Manifest { .. } => 67,
            Self::Availability(_) => 68,
            Self::Blobs => 69,
            Self::Sync(_) => 70,
            Self::Invite(_) => 71,
            Self::Pong => 72,
            Self::NotAvailable => 73,
            Self::Refused => 74,
            Self::Failed => 75,
        }
    }

    fn limit(tag: u8) -> Option<usize> {
        Some(match tag {
            65 | 67 | 69 | 72..=75 => 32,
            66 => MAX_OFFER_BYTES,
            68 => MAX_AVAILABILITY / 8 + SLACK,
            70 => MAX_SYNC_BYTES + SLACK,
            71 => MAX_INVITATION_REPLY_BYTES + SLACK,
            _ => return None,
        })
    }
}

pub(crate) fn invalid(message: &str) -> Error {
    Error::malformed(format!("the other device sent an invalid message: {message}"))
}

pub(crate) fn network(message: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Network, format!("the connection failed: {message}"))
}

pub(crate) fn encode<M: Message>(message: &M) -> Result<Vec<u8>> {
    let tag = message.tag();
    let out = postcard::to_extend(message, vec![tag, 0, 0, 0, 0])
        .map_err(|e| Error::internal(format!("could not encode a message: {e}")))?;
    let body = out.len() - ITEM_HEADER;
    if Some(body) > M::limit(tag) {
        return Err(Error::internal("a message is too large to send"));
    }
    let mut out = out;
    out[1..ITEM_HEADER].copy_from_slice(&(body as u32).to_le_bytes());
    Ok(out)
}

/// Splits a header into tag and checked body length.
pub(crate) fn parse_header<M: Message>(header: [u8; ITEM_HEADER]) -> Result<(u8, usize)> {
    let tag = header[0];
    let length = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let limit = M::limit(tag).ok_or_else(|| invalid("unknown kind"))?;
    if length > limit {
        return Err(Error::new(ErrorKind::LimitExceeded, "the other device sent a message that is too large"));
    }
    Ok((tag, length))
}

pub(crate) fn decode<M: Message>(tag: u8, body: &[u8]) -> Result<M> {
    let (message, rest) = postcard::take_from_bytes::<M>(body).map_err(|_| invalid("unreadable"))?;
    if !rest.is_empty() || message.tag() != tag {
        return Err(invalid("unexpected content"));
    }
    Ok(message)
}

/// Fails a step that makes no progress for too long.
pub(crate) async fn within<T>(limit: Duration, step: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(limit, step).await.map_err(|_| network("the device stopped answering"))?
}

/// Reads what has arrived into the front of `buffer`, waiting at most `idle`
/// for the first byte. The stream ending here is an error.
pub(crate) async fn read_some(recv: &mut RecvStream, buffer: &mut [u8], idle: Duration) -> Result<usize> {
    let read = within(idle, async { recv.read(buffer).await.map_err(network) }).await?;
    read.ok_or_else(|| network("the answer ended early"))
}

/// Fills `buffer`. Slow is fine, standing still for longer than `idle` is not.
pub(crate) async fn read_exact(recv: &mut RecvStream, buffer: &mut [u8], idle: Duration) -> Result<()> {
    let mut filled = 0;
    while filled < buffer.len() {
        filled += read_some(recv, &mut buffer[filled..], idle).await?;
    }
    Ok(())
}

pub(crate) async fn read_header<M: Message>(recv: &mut RecvStream, idle: Duration) -> Result<(u8, usize)> {
    let mut header = [0; ITEM_HEADER];
    read_exact(recv, &mut header, idle).await?;
    parse_header::<M>(header)
}

pub(crate) async fn read_body<M: Message>(
    recv: &mut RecvStream,
    (tag, length): (u8, usize),
    idle: Duration,
) -> Result<M> {
    let mut body = vec![0; length];
    read_exact(recv, &mut body, idle).await?;
    decode(tag, &body)
}

/// Reads one message and tells how many bytes it took.
pub(crate) async fn read_message<M: Message>(recv: &mut RecvStream, idle: Duration) -> Result<(M, usize)> {
    let header = read_header::<M>(recv, idle).await?;
    Ok((read_body(recv, header, idle).await?, ITEM_HEADER + header.1))
}

/// Encoding and length of an item, checked against the blob that was asked for.
pub(crate) fn parse_item(header: [u8; ITEM_HEADER], blob: &BlobRef) -> Result<(u8, usize)> {
    let encoding = header[0];
    let length = u32::from_le_bytes([header[1], header[2], header[3], header[4]]);
    let fits = match encoding {
        ITEM_RAW => length == blob.len,
        ITEM_ZSTD => length <= blob.len,
        ITEM_MISSING => length == 0,
        _ => false,
    };
    if fits { Ok((encoding, length as usize)) } else { Err(invalid("a data block of the wrong size")) }
}

pub(crate) fn item_header(encoding: u8, length: usize) -> [u8; ITEM_HEADER] {
    let [a, b, c, d] = (length as u32).to_le_bytes();
    [encoding, a, b, c, d]
}

/// Structural limits of a blob list, checked by both sides.
pub(crate) fn check_blobs(blobs: &[BlobRef], fetch: bool) -> Result<()> {
    let max = if fetch { MAX_FETCH_BLOBS } else { MAX_AVAILABILITY };
    let too_big = blobs.iter().any(|b| u64::from(b.len) > MAX_BLOB_BYTES);
    let total: u64 = blobs.iter().map(|b| u64::from(b.len)).sum();
    if blobs.len() > max || too_big || (fetch && blobs.len() > 1 && total > MAX_FETCH_BYTES) {
        return Err(Error::new(ErrorKind::LimitExceeded, "too much data was requested at once"));
    }
    Ok(())
}

/// Checks the announced size of a manifest and returns the most compressed
/// bytes it can take: zstd adds only a few bytes per block to what it cannot
/// shrink. Without that bound, a stream of empty blocks would never end.
pub(crate) fn manifest_limit(raw_len: u64) -> Result<u64> {
    if raw_len > MAX_MANIFEST_BYTES {
        return Err(Error::new(ErrorKind::LimitExceeded, "the version information is too large"));
    }
    Ok(raw_len + raw_len / 128 + 1024)
}

/// What is wrong with one offered version, if anything.
fn check_offer(offer: &BuildOffer) -> Result<()> {
    let signed = offer.release.as_ref().map_or(0, |r| r.payload.len() + r.signature.len());
    if offer.claims.len() > MAX_OFFERED_CLAIMS || signed > MAX_SIGNED_BYTES {
        return Err(Error::new(ErrorKind::LimitExceeded, "a version comes with too much information"));
    }
    for claim in &offer.claims {
        claim.fact.validate()?;
        if claim.build != offer.build {
            return Err(invalid("a statement about a different version"));
        }
    }
    Ok(())
}

/// Cuts our own offers down to what a peer accepts, keeping the first ones, so
/// that an unusually large history does not make everything unavailable.
pub(crate) fn fit_offers(mut offers: Vec<CollectionOffer>) -> Result<Vec<CollectionOffer>> {
    let before: usize = offers.iter().map(|o| o.builds.len()).sum();
    offers.truncate(MAX_OFFERED_COLLECTIONS);
    let mut room = MAX_OFFER_BYTES - SLACK - offers.len() * 32;
    for collection in &mut offers {
        collection.builds.truncate(MAX_OFFERED_BUILDS);
        let mut kept = Vec::with_capacity(collection.builds.len());
        for mut build in std::mem::take(&mut collection.builds) {
            build.claims.truncate(MAX_OFFERED_CLAIMS);
            let size = postcard::experimental::serialized_size(&build)
                .map_err(|e| Error::internal(format!("could not encode a message: {e}")))?;
            if size <= room && check_offer(&build).is_ok() {
                room -= size;
                kept.push(build);
            }
        }
        collection.builds = kept;
    }
    let after: usize = offers.iter().map(|o| o.builds.len()).sum();
    if after < before {
        tracing::warn!(left_out = before - after, "not every version could be offered");
    }
    Ok(offers)
}

/// Checks received offers and drops any claim of authority.
pub(crate) fn accept_offers(mut offers: Vec<CollectionOffer>, from: DeviceId) -> Result<Vec<CollectionOffer>> {
    if offers.len() > MAX_OFFERED_COLLECTIONS || offers.iter().any(|o| o.builds.len() > MAX_OFFERED_BUILDS) {
        return Err(Error::new(ErrorKind::LimitExceeded, "the other device offers too much at once"));
    }
    for build in offers.iter_mut().flat_map(|o| &mut o.builds) {
        check_offer(build)?;
        for claim in std::mem::take(&mut build.claims) {
            build.claims.push(claim.received_from(from));
        }
    }
    Ok(offers)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use udm_core::release::SignedBytes;
    use udm_core::version::{MetadataSource, VersionFact};
    use udm_core::{Confidence, ContentHash, VersionClaim};

    use super::*;

    fn parse<M: Message>(bytes: &[u8]) -> Result<M> {
        let header = bytes.get(..ITEM_HEADER).ok_or_else(|| invalid("short"))?.try_into().unwrap();
        let (tag, length) = parse_header::<M>(header)?;
        decode(tag, bytes.get(ITEM_HEADER..ITEM_HEADER + length).ok_or_else(|| invalid("short"))?)
    }

    #[test]
    fn largest_requests_fit_their_limits() {
        let blob = BlobRef { hash: ContentHash([255; 32]), len: u32::MAX };
        let collection = CollectionId::new();
        for request in [
            Request::Availability { collection, blobs: vec![blob; MAX_AVAILABILITY] },
            Request::Fetch { collection, blobs: vec![blob; MAX_FETCH_BLOBS] },
            Request::Sync(vec![1; MAX_SYNC_BYTES]),
            Request::Invite(vec![1; MAX_INVITATION_BYTES]),
        ] {
            assert_eq!(parse::<Request>(&encode(&request).unwrap()).unwrap(), request);
        }
        assert!(encode(&Request::Sync(vec![1; MAX_SYNC_BYTES + SLACK])).is_err());
    }

    #[test]
    fn rejects_wrong_tags_lengths_and_trailing_bytes() {
        let mut ping = encode(&Request::Ping).unwrap();
        ping[0] = 2;
        assert!(parse::<Request>(&ping).is_err());
        assert_eq!(parse_header::<Request>([8, 255, 255, 255, 255]).unwrap_err().kind(), ErrorKind::LimitExceeded);
        assert!(parse_header::<Request>([99, 0, 0, 0, 0]).is_err());
        let mut padded = encode(&Request::Ping).unwrap();
        padded.push(0);
        padded[1] += 1;
        assert!(parse::<Request>(&padded).is_err());
        let blobs = vec![BlobRef { hash: ContentHash([0; 32]), len: 20 << 20 }; 2];
        assert!(check_blobs(&blobs, true).is_err());
        assert!(check_blobs(&blobs, false).is_ok());
        assert!(check_blobs(&blobs[..1], true).is_ok());
        assert!(manifest_limit(MAX_MANIFEST_BYTES).is_ok());
        assert_eq!(manifest_limit(MAX_MANIFEST_BYTES + 1).unwrap_err().kind(), ErrorKind::LimitExceeded);
        assert_eq!(manifest_limit(u64::MAX).unwrap_err().kind(), ErrorKind::LimitExceeded);
    }

    #[test]
    fn items_must_fit_what_was_asked_for() {
        let blob = BlobRef { hash: ContentHash([0; 32]), len: 1000 };
        let parse = |encoding, length| parse_item(item_header(encoding, length), &blob);
        assert_eq!(parse(ITEM_RAW, 1000).unwrap(), (ITEM_RAW, 1000));
        assert_eq!(parse(ITEM_ZSTD, 10).unwrap(), (ITEM_ZSTD, 10));
        assert_eq!(parse(ITEM_MISSING, 0).unwrap(), (ITEM_MISSING, 0));
        for (encoding, length) in [(ITEM_RAW, 999), (ITEM_RAW, 1001), (ITEM_ZSTD, 1001), (ITEM_MISSING, 1), (3, 1000)] {
            assert_eq!(parse(encoding, length).unwrap_err().kind(), ErrorKind::Malformed);
        }
    }

    fn offer(build: u8, claims: usize, signed: usize) -> BuildOffer {
        let build = BuildId([build; 32]);
        let claim = VersionClaim {
            build,
            fact: VersionFact::Number("1.0".into()),
            source: MetadataSource::Person,
            confidence: Confidence::Official,
            contributor: None,
            recorded_unix: 0,
        };
        let release = SignedBytes { payload: vec![1; signed], signer: DeviceId([0; 32]), signature: vec![0; 64] };
        BuildOffer { build, total_size: 1, file_count: 1, claims: vec![claim; claims], release: Some(release) }
    }

    #[test]
    fn received_offers_are_checked_and_lose_their_authority() {
        let from = DeviceId([7; 32]);
        let accept = |builds| accept_offers(vec![CollectionOffer { collection: CollectionId::new(), builds }], from);
        let accepted = accept(vec![offer(1, 2, 100)]).unwrap();
        for claim in &accepted[0].builds[0].claims {
            assert_eq!((claim.confidence, claim.contributor), (Confidence::UserConfirmed, Some(from)));
        }
        let limit = |builds| accept(builds).unwrap_err().kind();
        assert_eq!(limit(vec![offer(1, MAX_OFFERED_CLAIMS + 1, 0)]), ErrorKind::LimitExceeded);
        assert_eq!(limit(vec![offer(1, 0, MAX_SIGNED_BYTES)]), ErrorKind::LimitExceeded);
        assert_eq!(limit(vec![offer(1, 0, 0); MAX_OFFERED_BUILDS + 1]), ErrorKind::LimitExceeded);
        let mut about_another = offer(1, 1, 0);
        about_another.claims[0].build = BuildId([2; 32]);
        assert_eq!(limit(vec![about_another]), ErrorKind::Malformed);
    }

    #[test]
    fn our_offers_are_cut_to_what_a_peer_accepts() {
        let collection = |builds| CollectionOffer { collection: CollectionId::new(), builds };
        let signed = MAX_SIGNED_BYTES - 64;
        let mut ours: Vec<_> = (0..3).map(|_| collection(vec![offer(1, 40, signed); 300])).collect();
        ours.extend((0..2000).map(|_| collection(Vec::new())));
        let fitted = fit_offers(ours).unwrap();
        assert_eq!(fitted.len(), MAX_OFFERED_COLLECTIONS);
        let kept: usize = fitted.iter().map(|o| o.builds.len()).sum();
        assert!(kept >= 60, "most of the room is used, {kept}");
        let message = encode(&Response::Offers(fitted)).unwrap();
        let Response::Offers(received) = parse(&message).unwrap() else { panic!() };
        accept_offers(received, DeviceId([7; 32])).unwrap();
        // One that nobody would accept does not spoil the others.
        let fitted = fit_offers(vec![collection(vec![offer(1, 1, signed + 1), offer(2, 1, 10)])]).unwrap();
        assert_eq!(fitted[0].builds, [offer(2, 1, 10)]);
    }

    proptest! {
        #[test]
        fn hostile_messages_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..600), tag in 0u8..80) {
            let _ = parse::<Request>(&bytes);
            let _ = parse::<Response>(&bytes);
            let _ = decode::<Request>(tag, &bytes);
            let _ = decode::<Response>(tag, &bytes);
        }
    }
}
