//! Moving an identity to another computer, protected by a passphrase.
//!
//! Format: `magic | rounds | salt | nonce | AES-256-GCM(secret key)`, with
//! everything before the ciphertext authenticated. The key is derived with
//! PBKDF2-HMAC-SHA256. PBKDF2 is not memory-hard, so the file is only as safe as
//! the passphrase is long; it should be treated like a password list.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use sha2::Sha256;
use udm_core::{Error, ErrorKind, Result};
use zeroize::Zeroizing;

use crate::Identity;

const MAGIC: &[u8; 8] = b"UDMKEY\x00\x01";
const SALT: usize = 16;
const NONCE: usize = 12;
const HEADER: usize = MAGIC.len() + 4 + SALT + NONCE;
const TOTAL: usize = HEADER + 32 + 16;
const ROUNDS: u32 = 600_000;
/// A damaged or hostile file must not keep the computer busy for hours.
const MAX_ROUNDS: u32 = 5_000_000;
/// Shortest passphrase accepted for a new backup, in characters.
pub const MIN_PASSPHRASE_CHARS: usize = 12;

/// The identity as a file that only the passphrase opens. Takes a noticeable
/// fraction of a second by design.
pub fn export_identity(identity: &Identity, passphrase: &str) -> Result<Vec<u8>> {
    export_with_rounds(identity, passphrase, ROUNDS)
}

fn export_with_rounds(identity: &Identity, passphrase: &str, rounds: u32) -> Result<Vec<u8>> {
    if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
        let text = format!("choose a passphrase of at least {MIN_PASSPHRASE_CHARS} characters");
        return Err(Error::malformed(text));
    }
    let salt: [u8; SALT] = rand::random();
    let nonce: [u8; NONCE] = rand::random();
    let mut out = Vec::with_capacity(TOTAL);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&rounds.to_le_bytes());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    let secret = identity.secret_bytes_for_network_endpoint();
    let sealed = cipher(passphrase, &salt, rounds)
        .encrypt(&Nonce::from(nonce), Payload { msg: secret.as_slice(), aad: &out })
        .map_err(|_| Error::internal("could not protect the identity"))?;
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Opens a file made by [`export_identity`]. Storing the result is the caller's
/// separate, explicit step ([`Identity::save`]).
pub fn import_identity(backup: &[u8], passphrase: &str) -> Result<Identity> {
    if backup.len() != TOTAL || !backup.starts_with(MAGIC) {
        return Err(Error::malformed("this is not an identity backup"));
    }
    let (header, sealed) = backup.split_at(HEADER);
    let rounds = u32::from_le_bytes(header[8..12].try_into().expect("four bytes"));
    if rounds == 0 || rounds > MAX_ROUNDS {
        return Err(Error::malformed("this identity backup is damaged"));
    }
    let salt = &header[12..12 + SALT];
    let nonce: [u8; NONCE] = header[12 + SALT..].try_into().expect("nonce length");
    let secret = cipher(passphrase, salt, rounds)
        .decrypt(&Nonce::from(nonce), Payload { msg: sealed, aad: header })
        .map(Zeroizing::new)
        .map_err(|_| Error::new(ErrorKind::Unauthorized, "wrong passphrase, or the backup is damaged"))?;
    let secret: Zeroizing<[u8; 32]> =
        Zeroizing::new(secret.as_slice().try_into().map_err(|_| Error::malformed("this identity backup is damaged"))?);
    Ok(Identity::from_secret(&secret))
}

fn cipher(passphrase: &str, salt: &[u8], rounds: u32) -> Aes256Gcm {
    let mut key = Zeroizing::new([0u8; 32]);
    pbkdf2::pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), salt, rounds, key.as_mut_slice());
    Aes256Gcm::new(&(*key).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASS: &str = "correct horse battery";

    #[test]
    fn round_trips_and_refuses_wrong_or_altered_input() {
        let identity = Identity::generate();
        let backup = export_with_rounds(&identity, PASS, 2).unwrap();
        assert_eq!(import_identity(&backup, PASS).unwrap().device_id(), identity.device_id());
        let secret = identity.secret_bytes_for_network_endpoint();
        assert!(!backup.windows(32).any(|w| w == secret.as_slice()));

        assert_eq!(import_identity(&backup, "something else!!").unwrap_err().kind(), ErrorKind::Unauthorized);
        for at in 0..backup.len() {
            let mut altered = backup.clone();
            // The low bit keeps an altered round count small.
            altered[at] ^= 1;
            assert!(import_identity(&altered, PASS).is_err(), "byte {at}");
        }
        assert!(import_identity(&backup[..backup.len() - 1], PASS).is_err());
        let mut huge = backup;
        huge[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(import_identity(&huge, PASS).unwrap_err().kind(), ErrorKind::Malformed);
    }

    #[test]
    fn short_passphrases_are_refused() {
        assert!(export_identity(&Identity::generate(), "short").is_err());
    }
}
