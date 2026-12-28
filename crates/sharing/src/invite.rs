//! Invitations as one line of text, and the proof that accepts one.
//!
//! An invitation carries a random secret. Whoever holds the text can accept it
//! once, until it expires; whoever records it keeps only the secret's hash. An
//! acceptance is signed by the invitee's own key, so the device that gets in is
//! the one that answered. The invitee sends it over the authenticated
//! connection to the inviter, whose reply there completes the pairing on both
//! sides.

use std::fmt;

use serde::{Deserialize, Serialize};
use udm_core::release::SignedBytes;
use udm_core::{ContentHash, DeviceId, Error, ErrorKind, GroupId, Hasher, Result};

use crate::signed::{RecordType, require_signer};
use crate::{Identity, Role};

const PREFIX: &str = "udm1";
/// Longest invitation text accepted, ignoring white space.
pub const MAX_TEXT_CHARS: usize = 8 * 1024;
/// Longest pasted message that is searched for an invitation, in bytes.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
/// Places in a message where one may begin that are looked at.
const MAX_STARTS: usize = 8;
pub const MAX_HINTS: usize = 8;
pub const MAX_HINT_BYTES: usize = 256;
/// What stands before the payload: the signer and the signature.
const HEAD: usize = 32 + 64;
const CHECKSUM: usize = 4;

const INVITATION: RecordType =
    RecordType { magic: *b"UDMINVIT", context: "udm invitation v1", max_bytes: 4 * 1024, what: "an invitation" };
const JOIN: RecordType =
    RecordType { magic: *b"UDMJOINP", context: "udm invitation acceptance v1", max_bytes: 512, what: "an acceptance" };
const ACCEPTANCE: RecordType = RecordType { magic: *b"UDMACCPT", context: "", max_bytes: 1024, what: "an acceptance" };

/// What accepting an invitation gives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InviteScope {
    /// Pairs the two devices.
    Friend,
    /// Membership of a group. `genesis` pins which group of that identifier is
    /// meant; `name` is for showing to the person deciding.
    Group { group: GroupId, genesis: ContentHash, name: String, role: Role },
}

impl InviteScope {
    fn group(&self) -> Option<GroupId> {
        match self {
            Self::Friend => None,
            Self::Group { group, .. } => Some(*group),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Body {
    inviter: DeviceId,
    scope: InviteScope,
    secret: [u8; 32],
    expires_unix: i64,
    hints: Vec<Vec<u8>>,
}

/// A signed invitation. Contains its secret: treat the text like a password.
#[derive(Clone)]
pub struct Invitation {
    body_signed: SignedBytes,
    inviter: DeviceId,
    scope: InviteScope,
    secret: [u8; 32],
    expires_unix: i64,
    hints: Vec<Vec<u8>>,
}

impl fmt::Debug for Invitation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invitation")
            .field("inviter", &self.inviter)
            .field("scope", &self.scope)
            .field("expires_unix", &self.expires_unix)
            .finish_non_exhaustive()
    }
}

impl Invitation {
    /// A new invitation with a fresh secret. `hints` are opaque here: the
    /// network layer's way to say where the inviter can be reached.
    pub fn create(
        identity: &Identity,
        scope: InviteScope,
        expires_unix: i64,
        hints: Vec<Vec<u8>>,
        now_unix: i64,
    ) -> Result<Self> {
        if expires_unix <= now_unix {
            return Err(Error::malformed("an invitation must expire in the future"));
        }
        let body = Body { inviter: identity.device_id(), scope, secret: rand::random(), expires_unix, hints };
        check(&body)?;
        Ok(Self::assemble(INVITATION.sign(identity, &body)?, body))
    }

    fn assemble(body_signed: SignedBytes, body: Body) -> Self {
        let Body { inviter, scope, secret, expires_unix, hints } = body;
        Self { body_signed, inviter, scope, secret, expires_unix, hints }
    }

    /// The line to copy and send.
    pub fn to_text(&self) -> String {
        let signed = &self.body_signed;
        let mut bytes = Vec::with_capacity(HEAD + signed.payload.len() + CHECKSUM);
        bytes.extend_from_slice(&signed.signer.0);
        bytes.extend_from_slice(&signed.signature);
        bytes.extend_from_slice(&signed.payload);
        let checksum = checksum(&bytes);
        bytes.extend_from_slice(&checksum);
        let mut text = String::from(PREFIX);
        base32_encode(&bytes, &mut text);
        text
    }

    /// Reads pasted text. White space and letter case do not matter. Checks the
    /// typing checksum and the inviter's signature, but not the expiry, so that
    /// an old invitation can still be described.
    pub fn parse(text: &str) -> Result<Self> {
        let wrong = || Error::malformed("this is not a complete UDM invitation");
        if text.len() > 2 * MAX_TEXT_CHARS {
            return Err(Error::new(ErrorKind::LimitExceeded, "this text is too long to be an invitation"));
        }
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).map(|c| c.to_ascii_lowercase()).collect();
        let encoded = compact.strip_prefix(PREFIX).filter(|_| compact.len() <= MAX_TEXT_CHARS).ok_or_else(wrong)?;
        let bytes = base32_decode(encoded).ok_or_else(wrong)?;
        let content_len = bytes.len().checked_sub(CHECKSUM).filter(|&len| len > HEAD).ok_or_else(wrong)?;
        let (content, check_bytes) = bytes.split_at(content_len);
        if checksum(content) != check_bytes {
            return Err(wrong());
        }
        let signed = SignedBytes {
            signer: DeviceId(content[..32].try_into().map_err(|_| wrong())?),
            signature: content[32..HEAD].to_vec(),
            payload: content[HEAD..].to_vec(),
        };
        let body: Body = INVITATION.open(&signed)?;
        require_signer(&signed, body.inviter, INVITATION.what)?;
        check(&body)?;
        Ok(Self::assemble(signed, body))
    }

    /// The invitation in a pasted message: what stands before and after it
    /// does not matter, nor do line breaks within it. Of several the first.
    pub fn find(message: &str) -> Result<Self> {
        if message.len() > MAX_MESSAGE_BYTES {
            return Err(Error::new(ErrorKind::LimitExceeded, "this text is too long to hold an invitation"));
        }
        let lower = message.to_ascii_lowercase();
        let mut starts = lower.match_indices(PREFIX).take(MAX_STARTS).peekable();
        let none = match starts.peek() {
            Some(_) => "this is not a complete UDM invitation",
            None => "there is no invitation in this text",
        };
        starts.find_map(|(at, _)| Self::beginning(&lower[at + PREFIX.len()..])).ok_or_else(|| Error::malformed(none))
    }

    /// The invitation that `text` goes on with after the prefix. Its end is not
    /// marked, and words may stick to it where a field dropped a line break, so
    /// it ends where its checksum is. All of that is looked at once.
    fn beginning(text: &str) -> Option<Self> {
        let letters = text.chars().filter(|c| !c.is_whitespace()).take_while(|c| matches!(c, 'a'..='z' | '2'..='7'));
        let encoded: String = letters.take(MAX_TEXT_CHARS - PREFIX.len()).collect();
        let (bytes, _) = base32_bytes(&encoded)?;
        let mut hasher = Hasher::with_domain(CHECKSUM_DOMAIN);
        hasher.update(bytes.get(..HEAD)?);
        for (end, check_bytes) in bytes.windows(CHECKSUM).enumerate().skip(HEAD) {
            if hasher.finish().0.starts_with(check_bytes) {
                let letters = ((end + CHECKSUM) * 8).div_ceil(5);
                if let Ok(found) = Self::parse(&format!("{PREFIX}{}", &encoded[..letters])) {
                    return Some(found);
                }
            }
            hasher.update(&bytes[end..=end]);
        }
        None
    }

    pub fn inviter(&self) -> DeviceId {
        self.inviter
    }
    pub fn scope(&self) -> &InviteScope {
        &self.scope
    }
    pub fn expires_unix(&self) -> i64 {
        self.expires_unix
    }
    pub fn hints(&self) -> &[Vec<u8>] {
        &self.hints
    }

    /// The only form of the secret that is ever stored or logged.
    pub fn secret_hash(&self) -> ContentHash {
        secret_hash(&self.secret)
    }

    /// What the inviter remembers about a friend invitation.
    pub fn record(&self) -> IssuedInvite {
        IssuedInvite { secret_hash: self.secret_hash(), expires_unix: self.expires_unix, used_by: None }
    }

    /// The invitee's answer, to be sent only to the inviter (or, for a group,
    /// an admin) over an authenticated, encrypted connection.
    pub fn accept(&self, identity: &Identity, now_unix: i64) -> Result<Acceptance> {
        if now_unix > self.expires_unix {
            return Err(Error::new(ErrorKind::Unauthorized, "this invitation has expired"));
        }
        let member = identity.device_id();
        if member == self.inviter {
            return Err(Error::new(ErrorKind::Unauthorized, "you cannot accept your own invitation"));
        }
        let proof = JoinProof {
            group: self.scope.group(),
            inviter: self.inviter,
            invite: self.secret_hash(),
            member,
            accepted_unix: now_unix,
        };
        Ok(Acceptance { join: JOIN.sign(identity, &proof)?, secret: self.secret })
    }
}

fn check(body: &Body) -> Result<()> {
    if body.hints.len() > MAX_HINTS || body.hints.iter().any(|h| h.len() > MAX_HINT_BYTES) {
        return Err(Error::new(ErrorKind::LimitExceeded, "an invitation carries too many address hints"));
    }
    if let InviteScope::Group { name, role, .. } = &body.scope {
        udm_core::version::VersionFact::Name(name.clone()).validate()?;
        if *role == Role::Owner {
            return Err(Error::new(ErrorKind::Unauthorized, "ownership cannot be given by invitation"));
        }
    }
    Ok(())
}

/// The signed part of an acceptance, free of the secret, which a group log
/// keeps as evidence that the member asked to join.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct JoinProof {
    pub group: Option<GroupId>,
    pub inviter: DeviceId,
    pub invite: ContentHash,
    pub member: DeviceId,
    pub accepted_unix: i64,
}

pub(crate) fn join_record(signed: &SignedBytes, group: Option<GroupId>) -> Result<JoinProof> {
    let proof: JoinProof = JOIN.open(signed)?;
    require_signer(signed, proof.member, JOIN.what)?;
    if proof.group != group {
        return Err(Error::new(ErrorKind::Unauthorized, "this acceptance is for something else"));
    }
    Ok(proof)
}

/// An invitee's answer: their signed request and the invitation's secret.
#[derive(Clone, Serialize, Deserialize)]
pub struct Acceptance {
    pub(crate) join: SignedBytes,
    secret: [u8; 32],
}

impl fmt::Debug for Acceptance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Acceptance").field("member", &self.join.signer).finish_non_exhaustive()
    }
}

impl Acceptance {
    /// The device asking to be let in, proven by its signature.
    pub fn device(&self) -> Result<DeviceId> {
        Ok(self.verify()?.member)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        ACCEPTANCE.encode(self)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let acceptance: Self = ACCEPTANCE.decode(bytes)?;
        acceptance.verify()?;
        Ok(acceptance)
    }

    /// Signature, and that the enclosed secret is the one signed for.
    pub(crate) fn verify(&self) -> Result<JoinProof> {
        let proof: JoinProof = JOIN.open(&self.join)?;
        require_signer(&self.join, proof.member, JOIN.what)?;
        if secret_hash(&self.secret) != proof.invite {
            return Err(Error::new(ErrorKind::Unauthorized, "the invitation secret does not match"));
        }
        Ok(proof)
    }
}

/// The inviter's memory of one friend invitation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuedInvite {
    pub secret_hash: ContentHash,
    pub expires_unix: i64,
    /// Set by the first successful redemption.
    pub used_by: Option<DeviceId>,
}

/// The result of a valid answer to a friend invitation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pairing {
    /// Make this device a friend, store the invitation as used, then reply.
    New(DeviceId),
    /// This device used the invitation before and asks again, because the reply
    /// was lost or because this side did not get to making it a friend. Do that
    /// now and reply. Whoever removes a friend has to forget the invitations
    /// that friend used, or they could return at any time.
    Repeated(DeviceId),
}

impl IssuedInvite {
    /// Checks the answer to a friend invitation made by `me`. An invitation
    /// makes one device a friend, once.
    pub fn redeem(&mut self, acceptance: &Acceptance, me: DeviceId, now_unix: i64) -> Result<Pairing> {
        let proof = acceptance.verify()?;
        let denied = |message: &str| Err(Error::new(ErrorKind::Unauthorized, message));
        if proof.group.is_some() || proof.inviter != me || proof.invite != self.secret_hash {
            return denied("this invitation is for something else");
        }
        match self.used_by {
            Some(device) if device == proof.member => return Ok(Pairing::Repeated(device)),
            Some(_) => return denied("this invitation was already used"),
            None => {}
        }
        if now_unix > self.expires_unix || proof.accepted_unix > self.expires_unix {
            return denied("this invitation has expired");
        }
        self.used_by = Some(proof.member);
        Ok(Pairing::New(proof.member))
    }
}

fn secret_hash(secret: &[u8; 32]) -> ContentHash {
    Hasher::with_domain("udm invitation secret v1").update(secret).finish()
}

const CHECKSUM_DOMAIN: &str = "udm invitation checksum v1";

fn checksum(bytes: &[u8]) -> [u8; CHECKSUM] {
    let hash = Hasher::with_domain(CHECKSUM_DOMAIN).update(bytes).finish();
    hash.0[..CHECKSUM].try_into().expect("a hash is longer than the checksum")
}

/// RFC 4648 base32 in lower case without padding: survives chat programs that
/// change letter case or add line breaks.
const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

fn base32_encode(bytes: &[u8], out: &mut String) {
    let (mut pending, mut bits) = (0u32, 0);
    for &byte in bytes {
        pending = (pending << 8 | u32::from(byte)) & 0xFFF;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[(pending >> bits) as usize & 31].into());
        }
    }
    if bits > 0 {
        out.push(ALPHABET[(pending << (5 - bits)) as usize & 31].into());
    }
}

/// `None` for foreign characters and for any text that `base32_encode` would
/// not have produced.
fn base32_decode(text: &str) -> Option<Vec<u8>> {
    base32_bytes(text).and_then(|(bytes, exact)| exact.then_some(bytes))
}

/// The whole bytes that `text` holds, and whether nothing is left over.
fn base32_bytes(text: &str) -> Option<(Vec<u8>, bool)> {
    let mut out = Vec::with_capacity(text.len() * 5 / 8);
    let (mut pending, mut bits) = (0u32, 0);
    for c in text.bytes() {
        let value = match c {
            b'a'..=b'z' => c - b'a',
            b'2'..=b'7' => c - b'2' + 26,
            _ => return None,
        };
        pending = (pending << 5 | u32::from(value)) & 0xFFF;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((pending >> bits) as u8);
        }
    }
    Some((out, bits < 5 && pending & ((1 << bits) - 1) == 0))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        #[test]
        fn base32_round_trips(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
            let mut text = String::new();
            base32_encode(&bytes, &mut text);
            prop_assert_eq!(base32_decode(&text), Some(bytes));
        }

        #[test]
        fn any_text_parses_or_fails_without_panicking(text in "(udm1)?[a-z2-7 =0-9é\n]{0,400}") {
            let _ = Invitation::parse(&text);
            let _ = Invitation::find(&text);
        }
    }

    #[test]
    fn base32_refuses_non_canonical_endings() {
        assert_eq!(base32_decode("my"), Some(vec![b'f']));
        assert_eq!(base32_decode("mz"), None);
        assert_eq!(base32_decode("m"), None);
    }
}
