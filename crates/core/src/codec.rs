//! Canonical, versioned, checksummed framing for persisted and exchanged
//! records: `magic (8) | version (u16 LE) | postcard body | BLAKE3-256`.

use serde::Serialize;
use serde::de::DeserializeOwned;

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
pub fn decode_framed<T: DeserializeOwned>(magic: [u8; 8], version: u16, bytes: &[u8], what: &str) -> Result<T> {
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
    let (value, rest) = postcard::take_from_bytes(&content[HEADER..])
        .map_err(|e| Error::malformed(format!("{what} could not be read: {e}")))?;
    if rest.is_empty() { Ok(value) } else { Err(Error::malformed(format!("{what} has unexpected extra data"))) }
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
