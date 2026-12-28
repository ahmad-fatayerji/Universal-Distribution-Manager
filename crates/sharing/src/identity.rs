//! This device's identity: one Ed25519 key, generated on first use.
//!
//! The secret half lives in the operating system's credential store. It is
//! wiped from memory when an [`Identity`] is dropped, is never part of `Debug`
//! output or error messages, and leaves this crate only through
//! [`Identity::secret_bytes_for_network_endpoint`] and the passphrase-protected
//! [`crate::backup`].

use std::collections::HashMap;
use std::fmt;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use ed25519_dalek::{Signer, SigningKey};
use parking_lot::Mutex;
use udm_core::release::{SignedBytes, signing_message};
use udm_core::{DeviceId, Error, ErrorKind, Hasher, Result};
use zeroize::Zeroizing;

const NONCE: usize = 12;

/// Where the 32 secret bytes are kept between runs.
pub trait KeyStore: Send + Sync {
    /// `None` when no key was ever saved. A stored value that is not a key is
    /// an error, never "no key": overwriting it would destroy the identity.
    fn load(&self) -> Result<Option<Zeroizing<[u8; 32]>>>;
    fn save(&self, secret: &[u8; 32]) -> Result<()>;
}

/// For tests and demo mode. Forgets everything when dropped.
#[derive(Default)]
pub struct MemoryKeyStore(Mutex<Option<Zeroizing<[u8; 32]>>>);

impl KeyStore for MemoryKeyStore {
    fn load(&self) -> Result<Option<Zeroizing<[u8; 32]>>> {
        Ok(self.0.lock().clone())
    }
    fn save(&self, secret: &[u8; 32]) -> Result<()> {
        *self.0.lock() = Some(Zeroizing::new(*secret));
        Ok(())
    }
}

/// The Windows Credential Manager, through `keyring`.
pub struct CredentialStore {
    service: String,
    account: String,
}

impl CredentialStore {
    /// One credential per `(service, account)` pair and Windows user.
    pub fn new(service: impl Into<String>, account: impl Into<String>) -> Self {
        Self { service: service.into(), account: account.into() }
    }

    fn entry(&self) -> Result<keyring_core::Entry> {
        if keyring::Entry::store_status().is_err() {
            return Err(store_error(keyring::Error::NoDefaultStore));
        }
        // "Local" keeps the key on this computer. By default Windows copies
        // credentials to every computer a roaming user signs in to, and two
        // devices would then act under one identity.
        let modifiers = HashMap::from([("persistence", "local")]);
        keyring_core::Entry::new_with_modifiers(&self.service, &self.account, &modifiers).map_err(store_error)
    }

    /// Removes the stored key. Succeeds if there was none.
    pub fn delete(&self) -> Result<()> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(store_error(e)),
        }
    }
}

impl KeyStore for CredentialStore {
    fn load(&self) -> Result<Option<Zeroizing<[u8; 32]>>> {
        let bytes = match self.entry()?.get_secret() {
            Ok(bytes) => Zeroizing::new(bytes),
            Err(keyring::Error::NoEntry) => return Ok(None),
            Err(e) => return Err(store_error(e)),
        };
        let secret = <[u8; 32]>::try_from(bytes.as_slice())
            .map_err(|_| Error::new(ErrorKind::Corrupted, "the stored device key is damaged"))?;
        Ok(Some(Zeroizing::new(secret)))
    }

    fn save(&self, secret: &[u8; 32]) -> Result<()> {
        self.entry()?.set_secret(secret).map_err(store_error)
    }
}

/// `keyring::Error` can carry the stored bytes, so only a fixed text and the
/// platform's own description are passed on.
fn store_error(error: keyring::Error) -> Error {
    let detail = match &error {
        keyring::Error::PlatformFailure(e) | keyring::Error::NoStorageAccess(e) => format!(": {e}"),
        _ => String::new(),
    };
    Error::new(ErrorKind::PermissionDenied, format!("Windows could not access the saved device key{detail}"))
}

/// This device's signing key.
pub struct Identity {
    key: SigningKey,
}

impl Identity {
    /// A new random identity that is not stored anywhere yet.
    pub fn generate() -> Self {
        Self::from_secret(&Zeroizing::new(rand::random()))
    }

    pub(crate) fn from_secret(secret: &[u8; 32]) -> Self {
        Self { key: SigningKey::from_bytes(secret) }
    }

    /// The stored identity, or a new one that is saved before it is returned.
    ///
    /// Two processes that both find no key could each save one, and only the
    /// last would remain. Call this only while holding the application's
    /// single-instance lock.
    pub fn load_or_create(store: &dyn KeyStore) -> Result<Self> {
        if let Some(secret) = store.load()? {
            return Ok(Self::from_secret(&secret));
        }
        Self::generate().save(store)?;
        // Read back what was stored rather than trusting that it was.
        let secret = store.load()?.ok_or_else(|| Error::new(ErrorKind::Io, "the device key could not be saved"))?;
        Ok(Self::from_secret(&secret))
    }

    /// Makes this the stored identity, replacing any other. Used after
    /// [`crate::import_identity`].
    pub fn save(&self, store: &dyn KeyStore) -> Result<()> {
        store.save(&Zeroizing::new(self.key.to_bytes()))
    }

    /// The public key, by which other devices know this one.
    pub fn device_id(&self) -> DeviceId {
        DeviceId(self.key.verifying_key().to_bytes())
    }

    /// Encrypts a secret that has to be kept on disk, so that it is protected
    /// like this key itself: only who has the key opens it. `purpose` and
    /// `bound_to` say what it is, and it opens as nothing else.
    pub fn seal(&self, purpose: &'static str, bound_to: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
        let nonce: [u8; NONCE] = rand::random();
        let sealed = self
            .cipher(purpose)
            .encrypt(&Nonce::from(nonce), Payload { msg: plain, aad: bound_to })
            .map_err(|_| Error::internal("could not protect what has to be kept"))?;
        Ok([&nonce[..], &sealed].concat())
    }

    /// Opens what [`Identity::seal`] made.
    pub fn unseal(&self, purpose: &'static str, bound_to: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let damaged = || Error::new(ErrorKind::Corrupted, "what was kept cannot be opened any more");
        let (nonce, sealed) = sealed.split_at_checked(NONCE).ok_or_else(damaged)?;
        let nonce: [u8; NONCE] = nonce.try_into().map_err(|_| damaged())?;
        let plain = self.cipher(purpose).decrypt(&Nonce::from(nonce), Payload { msg: sealed, aad: bound_to });
        plain.map(Zeroizing::new).map_err(|_| damaged())
    }

    fn cipher(&self, purpose: &'static str) -> Aes256Gcm {
        let secret = Zeroizing::new(self.key.to_bytes());
        let key = Zeroizing::new(Hasher::with_domain(purpose).update(secret.as_slice()).finish().0);
        Aes256Gcm::new(&(*key).into())
    }

    /// The secret key itself, for the network endpoint, which must prove the
    /// same identity when it connects. Nothing else may call this; the result
    /// is wiped when dropped.
    pub fn secret_bytes_for_network_endpoint(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.key.to_bytes())
    }

    /// Signs `payload` for the purpose named by `context`. The signature does
    /// not verify under any other context.
    pub fn sign(&self, context: &'static str, payload: Vec<u8>) -> SignedBytes {
        let signature = self.key.sign(&signing_message(context, &payload)).to_bytes().to_vec();
        SignedBytes { payload, signer: self.device_id(), signature }
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity").field("device", &self.device_id()).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_created_once_and_reused() {
        let store = MemoryKeyStore::default();
        let first = Identity::load_or_create(&store).unwrap();
        let second = Identity::load_or_create(&store).unwrap();
        assert_eq!(first.device_id(), second.device_id());
        assert_ne!(Identity::generate().device_id(), first.device_id());
    }

    #[test]
    fn debug_output_never_shows_the_secret() {
        let identity = Identity::from_secret(&[0xAB; 32]);
        let text = format!("{identity:?}");
        assert!(!text.to_lowercase().contains("abababab") && !text.contains("171, 171"), "{text}");
    }

    #[test]
    fn a_store_that_fails_is_reported_and_nothing_is_invented() {
        struct Broken;
        impl KeyStore for Broken {
            fn load(&self) -> Result<Option<Zeroizing<[u8; 32]>>> {
                Err(Error::new(ErrorKind::Corrupted, "damaged"))
            }
            fn save(&self, _: &[u8; 32]) -> Result<()> {
                panic!("a damaged key must not be overwritten")
            }
        }
        assert_eq!(Identity::load_or_create(&Broken).unwrap_err().kind(), ErrorKind::Corrupted);
    }

    #[test]
    fn what_is_sealed_opens_only_with_the_same_key_for_the_same_thing() {
        let (mine, theirs) = (Identity::generate(), Identity::generate());
        let sealed = mine.seal("a note", b"one", b"the words").unwrap();
        assert!(!sealed.windows(5).any(|part| part == b"words"));
        assert_eq!(mine.unseal("a note", b"one", &sealed).unwrap().as_slice(), b"the words");
        let refused = [
            theirs.unseal("a note", b"one", &sealed),
            mine.unseal("a letter", b"one", &sealed),
            mine.unseal("a note", b"two", &sealed),
            mine.unseal("a note", b"one", &sealed[..sealed.len() - 1]),
            mine.unseal("a note", b"one", &[]),
        ];
        assert!(refused.iter().all(Result::is_err));
    }

    #[test]
    #[ignore = "writes to and then removes a test entry in the real Windows Credential Manager"]
    fn credential_manager_round_trip() {
        let store = CredentialStore::new("udm-test", format!("round-trip-{}", std::process::id()));
        store.delete().unwrap();
        let first = Identity::load_or_create(&store).unwrap();
        let again = Identity::load_or_create(&store).unwrap();
        let attributes = store.entry().unwrap().get_attributes().unwrap();
        // Something that is not a key is reported, and left alone.
        store.entry().unwrap().set_secret(&[1, 2, 3]).unwrap();
        let damaged = Identity::load_or_create(&store).map(|_| ()).unwrap_err();
        let kept = store.entry().unwrap().get_secret().unwrap();
        store.delete().unwrap();
        assert_eq!(first.device_id(), again.device_id());
        assert_eq!(attributes["persistence"], "Local", "the key must not roam to other computers");
        assert_eq!((damaged.kind(), kept), (ErrorKind::Corrupted, vec![1, 2, 3]));
        assert!(store.load().unwrap().is_none());
    }
}
