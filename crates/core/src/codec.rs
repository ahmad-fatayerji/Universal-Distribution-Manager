//! Canonical, versioned, checksummed framing for persisted and exchanged
//! records: `magic (8) | version (u16 LE) | postcard body | BLAKE3-256`.

use std::fmt;
use std::marker::PhantomData;

use serde::Serialize;
use serde::de::{Deserialize, DeserializeOwned, Deserializer, Error as _, SeqAccess, Visitor};

use crate::limits::MAX_MANIFEST_BYTES;
use crate::{ContentHash, Error, ErrorKind, Hasher, Manifest, Result};

const HEADER: usize = 10;
const TRAILER: usize = 32;

pub const MANIFEST_MAGIC: [u8; 8] = *b"UDMMANIF";
pub const MANIFEST_VERSION: u16 = 1;

/// Frames any record. Equal values always give equal bytes.
pub fn encode_framed<T: Serialize>(magic: [u8; 8], version: u16, value: &T) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(4096);
    out.extend_from_slice(&magic);
    out.extend_from_slice(&version.to_le_bytes());
    let mut out = postcard::to_extend(value, out).map_err(|e| Error::internal(format!("could not encode: {e}")))?;
    let checksum = Hasher::new().update(&out).finish();
    out.extend_from_slice(checksum.as_bytes());
    Ok(out)
}

/// Rejects a wrong magic, an unknown version, a bad checksum and trailing
/// bytes. The caller must bound `bytes.len()` first and validate the value.
///
/// Lists of small items take far more memory than bytes. Where that matters,
/// the type limits them itself (`at_most`) or is read with [`Fields`].
pub fn decode_framed<T: DeserializeOwned>(magic: [u8; 8], version: u16, bytes: &[u8], what: &str) -> Result<T> {
    let mut fields = Fields::open(magic, version, bytes, what)?;
    let value = fields.next()?;
    fields.finish()?;
    Ok(value)
}

/// Reads a framed record field by field, so that what comes first can limit
/// what follows before any memory is taken for it.
pub struct Fields<'a> {
    rest: &'a [u8],
    what: &'a str,
}

impl<'a> Fields<'a> {
    /// Checks the frame like [`decode_framed`].
    pub fn open(magic: [u8; 8], version: u16, bytes: &'a [u8], what: &'a str) -> Result<Self> {
        Ok(Self { rest: body(magic, version, bytes, what)?, what })
    }

    /// The next field, or several as a tuple.
    #[allow(clippy::should_implement_trait, reason = "the type differs from field to field")]
    pub fn next<T: Deserialize<'a>>(&mut self) -> Result<T> {
        let (value, rest) = postcard::take_from_bytes(self.rest)
            .map_err(|e| Error::malformed(format!("{} could not be read: {e}", self.what)))?;
        self.rest = rest;
        Ok(value)
    }

    /// The length of a list, whose items follow one by one.
    pub fn count(&mut self, max: usize) -> Result<usize> {
        let count: usize = self.next()?;
        if count <= max { Ok(count) } else { Err(Error::malformed(format!("{} lists more than it can", self.what))) }
    }

    /// Everything must have been read.
    pub fn finish(self) -> Result<()> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(Error::malformed(format!("{} has unexpected extra data", self.what)))
        }
    }
}

/// For `#[serde(deserialize_with = "…")]`: a list that is refused by its length,
/// before its items are read.
pub(crate) fn at_most<'de, const MAX: usize, T, D>(deserializer: D) -> std::result::Result<Vec<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    struct List<T, const MAX: usize>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const MAX: usize> Visitor<'de> for List<T, MAX> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "a list of at most {MAX} items")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> std::result::Result<Vec<T>, A::Error> {
            let claimed = items.size_hint().unwrap_or(0);
            if claimed > MAX {
                return Err(A::Error::invalid_length(claimed, &self));
            }
            // The length is only a claim until the items have been read.
            let mut list = Vec::with_capacity(claimed.min((1 << 20) / size_of::<T>().max(1)));
            while let Some(item) = items.next_element()? {
                if list.len() == MAX {
                    return Err(A::Error::invalid_length(MAX + 1, &self));
                }
                list.push(item);
            }
            Ok(list)
        }
    }
    deserializer.deserialize_seq(List::<T, MAX>(PhantomData))
}

fn body<'a>(magic: [u8; 8], version: u16, bytes: &'a [u8], what: &str) -> Result<&'a [u8]> {
    if bytes.len() < HEADER + TRAILER || bytes[..8] != magic {
        return Err(Error::malformed(format!("this is not {what}")));
    }
    let found = u16::from_le_bytes([bytes[8], bytes[9]]);
    if found != version {
        return Err(Error::new(
            ErrorKind::Unsupported,
            format!("{what} uses format version {found}, which this app cannot read"),
        ));
    }
    let (content, checksum) = bytes.split_at(bytes.len() - TRAILER);
    let actual = ContentHash::of(content);
    if actual.as_bytes() != checksum {
        let expected = ContentHash(checksum.try_into().expect("split at 32 bytes"));
        return Err(Error::HashMismatch { what: what.into(), expected, actual });
    }
    Ok(&content[HEADER..])
}

pub fn encode_manifest(manifest: &Manifest) -> Result<Vec<u8>> {
    manifest.validate()?;
    encode_framed(MANIFEST_MAGIC, MANIFEST_VERSION, manifest)
}

/// The only way an untrusted manifest enters the program: bounded and validated.
pub fn decode_manifest(bytes: &[u8]) -> Result<Manifest> {
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(Error::new(ErrorKind::LimitExceeded, "the version information is too large"));
    }
    let manifest: Manifest = decode_framed(MANIFEST_MAGIC, MANIFEST_VERSION, bytes, "version information")?;
    manifest.validate()?;
    Ok(manifest)
}
