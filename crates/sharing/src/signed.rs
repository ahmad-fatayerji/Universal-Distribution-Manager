//! Signing and strict verification of canonical, framed records.

use ed25519_dalek::{Signature, VerifyingKey};
use serde::Serialize;
use serde::de::DeserializeOwned;
use udm_core::codec::{decode_framed, encode_framed};
use udm_core::release::{SignedBytes, signing_message};
use udm_core::{Error, ErrorKind, Result};

use crate::Identity;

/// Checks `signed` against its own signer for the purpose named by `context`,
/// with strict verification (no small-order keys, no malleable signatures).
///
/// Success says who signed, not whether that device was allowed to.
pub fn verify_signature(context: &'static str, signed: &SignedBytes) -> Result<()> {
    let rejected = || Error::new(ErrorKind::Unauthorized, "the signature does not match");
    let key = VerifyingKey::from_bytes(&signed.signer.0).map_err(|_| rejected())?;
    let signature = Signature::from_slice(&signed.signature).map_err(|_| rejected())?;
    key.verify_strict(&signing_message(context, &signed.payload), &signature).map_err(|_| rejected())
}

/// How many seconds another device's clock may be ahead before a time it gives
/// is implausible.
pub(crate) const CLOCK_SLACK: i64 = 2 * 86_400;

/// The format of one kind of signed record.
#[derive(Clone, Copy)]
pub(crate) struct RecordType {
    pub magic: [u8; 8],
    /// Distinct for every record type, so a signature cannot change meaning.
    pub context: &'static str,
    /// Largest accepted payload.
    pub max_bytes: usize,
    pub what: &'static str,
}

impl RecordType {
    const VERSION: u16 = 1;

    pub fn encode<T: Serialize>(&self, value: &T) -> Result<Vec<u8>> {
        let bytes = encode_framed(self.magic, Self::VERSION, value)?;
        if bytes.len() > self.max_bytes {
            return Err(Error::new(ErrorKind::LimitExceeded, format!("{} is too large", self.what)));
        }
        Ok(bytes)
    }

    pub fn sign<T: Serialize>(&self, identity: &Identity, value: &T) -> Result<SignedBytes> {
        Ok(identity.sign(self.context, self.encode(value)?))
    }

    /// Bounded, verified, canonical: the payload of an accepted record is the
    /// one and only encoding of the returned value. The caller still has to
    /// check that `signed.signer` is who the value says, and the value itself.
    pub fn open<T: Serialize + DeserializeOwned>(&self, signed: &SignedBytes) -> Result<T> {
        if signed.payload.len() > self.max_bytes {
            return Err(Error::new(ErrorKind::LimitExceeded, format!("{} is too large", self.what)));
        }
        verify_signature(self.context, signed)?;
        self.decode(&signed.payload)
    }

    /// Canonical decoding without a signature.
    pub fn decode<T: Serialize + DeserializeOwned>(&self, bytes: &[u8]) -> Result<T> {
        if bytes.len() > self.max_bytes {
            return Err(Error::new(ErrorKind::LimitExceeded, format!("{} is too large", self.what)));
        }
        let value: T = decode_framed(self.magic, Self::VERSION, bytes, self.what)?;
        if encode_framed(self.magic, Self::VERSION, &value)? != bytes {
            return Err(Error::malformed(format!("{} is not in its standard form", self.what)));
        }
        Ok(value)
    }
}

/// Fails unless the signer is the device the record names as its author.
pub(crate) fn require_signer(signed: &SignedBytes, named: udm_core::DeviceId, what: &str) -> Result<()> {
    if signed.signer == named {
        Ok(())
    } else {
        Err(Error::new(ErrorKind::Unauthorized, format!("{what} was not signed by the device it names")))
    }
}
