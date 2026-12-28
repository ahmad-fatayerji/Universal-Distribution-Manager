//! The signed release manifest and the keys that may sign it.

use std::io::{self, Read};

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use udm_core::release::signing_message;
use udm_core::{Error, ErrorKind, Hasher, Result};

/// Binds release signatures to this purpose.
const APP_RELEASE_CONTEXT: &str = "udm application release v1";
const FORMAT: u32 = 1;
const PRODUCT: &str = "udm";
pub(crate) const PLATFORM: &str = "windows-x64";
pub(crate) const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
pub(crate) const MAX_SIGNATURE_BYTES: u64 = 1024;
pub(crate) const MAX_RELEASE_BYTES: u64 = MAX_SIGNATURE_BYTES + 1 + MAX_MANIFEST_BYTES;
pub(crate) const MAX_ARTIFACT_BYTES: u64 = 1024 * 1024 * 1024;

/// Which stream of releases a release belongs to. The signed manifest names it,
/// so that an early version can never pass for a finished one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// Finished versions.
    #[default]
    Stable,
    /// Early versions, for trying out. Who follows them is offered finished
    /// versions too.
    Beta,
}

impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }

    /// Name of the signed description among the files of a release
    /// ([`seal_release`]).
    pub fn file_name(self) -> String {
        format!("udm-{}.release", self.name())
    }
}

/// The downloadable file of a release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    /// A plain file name, next to the manifest.
    pub name: String,
    pub size: u64,
    pub blake3: String,
    pub sha256: String,
}

/// What a release key signs, as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub format: u32,
    pub product: String,
    pub platform: String,
    pub version: Version,
    pub channel: Channel,
    pub notes: String,
    /// Oldest version that can update to this one directly.
    pub minimum_version: Option<Version>,
    pub artifact: Artifact,
}

impl ReleaseManifest {
    /// A manifest for this product and platform.
    pub fn new(version: Version, channel: Channel, notes: String, artifact: Artifact) -> Self {
        Self {
            format: FORMAT,
            product: PRODUCT.into(),
            platform: PLATFORM.into(),
            version,
            channel,
            notes,
            minimum_version: None,
            artifact,
        }
    }

    /// Refuses installations that are too old to be updated to this release.
    pub(crate) fn check_minimum(&self, current: &Version) -> Result<()> {
        if self.minimum_version.as_ref().is_some_and(|minimum| minimum.cmp_precedence(current).is_gt()) {
            return Err(Error::new(
                ErrorKind::IncompatibleBase,
                "this version is too old to update itself; please run the newest installer",
            ));
        }
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        if self.format != FORMAT {
            return Err(Error::new(ErrorKind::Unsupported, "this release needs a newer version of the updater"));
        }
        if self.product != PRODUCT || self.platform != PLATFORM {
            return Err(Error::malformed("this release is for a different program or computer"));
        }
        let artifact = &self.artifact;
        let plain = !artifact.name.is_empty()
            && artifact.name.len() <= 128
            && !artifact.name.starts_with('.')
            && !artifact.name.ends_with('.')
            && artifact.name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'));
        let hex = |text: &str| text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !plain || !hex(&artifact.blake3) || !hex(&artifact.sha256) || artifact.size == 0 {
            return Err(Error::malformed("the release describes its download incorrectly"));
        }
        if artifact.size > MAX_ARTIFACT_BYTES || self.notes.len() as u64 > MAX_MANIFEST_BYTES / 2 {
            return Err(Error::new(ErrorKind::LimitExceeded, "the release is unreasonably large"));
        }
        Ok(())
    }
}

/// The release keys this build trusts. Several allow rotation.
#[derive(Debug, Clone, Default)]
pub struct ReleaseKeys(Vec<VerifyingKey>);

impl ReleaseKeys {
    /// Keys compiled in through `UDM_RELEASE_PUBLIC_KEY` (hex, comma
    /// separated). Empty, and therefore "not configured", when the build had
    /// none or an invalid one.
    pub fn embedded() -> Self {
        option_env!("UDM_RELEASE_PUBLIC_KEY").and_then(|text| Self::parse(text).ok()).unwrap_or_default()
    }

    /// Parses comma separated 64-digit public keys. Empty text gives no keys.
    pub fn parse(text: &str) -> Result<Self> {
        text.split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(|part| {
                VerifyingKey::from_bytes(&from_hex(part)?).map_err(|_| Error::malformed("that is not a release key"))
            })
            .collect::<Result<_>>()
            .map(Self)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether a release signed with `key` is accepted.
    pub fn trusts(&self, key: &SigningKey) -> bool {
        self.0.contains(&key.verifying_key())
    }
}

pub(crate) fn from_hex<const N: usize>(text: &str) -> Result<[u8; N]> {
    let bytes = text.trim().as_bytes();
    let mut out = [0u8; N];
    let digit = |c: u8| char::from(c).to_digit(16);
    let valid = bytes.len() == N * 2
        && out.iter_mut().zip(bytes.as_chunks::<2>().0).all(|(slot, pair)| match (digit(pair[0]), digit(pair[1])) {
            (Some(high), Some(low)) => {
                *slot = (high * 16 + low) as u8;
                true
            }
            _ => false,
        });
    if valid { Ok(out) } else { Err(Error::malformed("expected hexadecimal digits")) }
}

pub(crate) fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Returns the manifest's exact bytes and the signature file to publish.
pub fn sign_manifest(manifest: &ReleaseManifest, key: &SigningKey) -> Result<(Vec<u8>, String)> {
    manifest.validate()?;
    let bytes = serde_json::to_vec_pretty(manifest).map_err(|e| Error::internal(e.to_string()))?;
    let signature = key.sign(&signing_message(APP_RELEASE_CONTEXT, &bytes));
    Ok((bytes, to_hex(&signature.to_bytes())))
}

/// Checks the signature over the exact bytes first, then parses and validates.
pub fn verify_manifest(keys: &ReleaseKeys, bytes: &[u8], signature: &[u8]) -> Result<ReleaseManifest> {
    let unauthorized = || Error::new(ErrorKind::Unauthorized, "the release is not signed by a trusted release key");
    if bytes.len() as u64 > MAX_MANIFEST_BYTES || signature.len() as u64 > MAX_SIGNATURE_BYTES {
        return Err(Error::new(ErrorKind::LimitExceeded, "the release description is too large"));
    }
    let signature =
        std::str::from_utf8(signature).ok().and_then(|s| from_hex::<64>(s).ok()).ok_or_else(unauthorized)?;
    let signature = Signature::from_bytes(&signature);
    let message = signing_message(APP_RELEASE_CONTEXT, bytes);
    if !keys.0.iter().any(|key| key.verify_strict(&message, &signature).is_ok()) {
        return Err(unauthorized());
    }
    let manifest: ReleaseManifest = serde_json::from_slice(bytes)
        .map_err(|e| Error::malformed(format!("the release description could not be read: {e}")))?;
    manifest.validate()?;
    Ok(manifest)
}

/// The one file that is published to describe a release: the signature in hex,
/// a line break, then the manifest's exact bytes. One file, so that whoever
/// reads it while it is being replaced never gets the signature of one release
/// with the description of another, which would look like damage.
pub fn seal_release(manifest: &ReleaseManifest, key: &SigningKey) -> Result<Vec<u8>> {
    let (bytes, signature) = sign_manifest(manifest, key)?;
    Ok([signature.as_bytes(), b"\n", &bytes].concat())
}

/// A published description whose signature holds, and its two parts as the
/// updater keeps them.
pub struct SealedRelease<'a> {
    pub manifest: ReleaseManifest,
    pub bytes: &'a [u8],
    pub signature: &'a [u8],
}

/// Reads and verifies the file that [`seal_release`] writes.
pub fn open_release<'a>(keys: &ReleaseKeys, file: &'a [u8]) -> Result<SealedRelease<'a>> {
    let end = file.iter().position(|&b| b == b'\n').unwrap_or(file.len());
    let (signature, rest) = file.split_at(end);
    let bytes = rest.get(1..).unwrap_or_default();
    Ok(SealedRelease { manifest: verify_manifest(keys, bytes, signature)?, bytes, signature })
}

/// Both hashes and the length of a stream, computed in one pass.
#[derive(Default)]
pub(crate) struct Digests {
    blake3: Hasher,
    sha256: Sha256,
    pub(crate) len: u64,
}

impl Digests {
    pub(crate) fn update(&mut self, bytes: &[u8]) {
        self.blake3.update(bytes);
        self.sha256.update(bytes);
        self.len += bytes.len() as u64;
    }

    /// Feeds a whole reader, calling `check` once per block.
    pub(crate) fn read(&mut self, mut reader: impl Read, check: impl Fn() -> Result<()>) -> Result<()> {
        let mut buffer = vec![0u8; 256 * 1024];
        loop {
            check()?;
            match reader.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(read) => self.update(&buffer[..read]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(Error::io("could not read", "the downloaded update")(e)),
            }
        }
    }

    pub(crate) fn artifact(&self, name: String) -> Artifact {
        Artifact {
            name,
            size: self.len,
            blake3: self.blake3.finish().to_string(),
            sha256: to_hex(&self.sha256.clone().finalize()),
        }
    }

    pub(crate) fn matches(&self, artifact: &Artifact) -> bool {
        self.artifact(artifact.name.clone()) == *artifact
    }
}

/// Describes a file for a manifest. Used when publishing.
pub fn digest_file(path: &std::path::Path) -> Result<Artifact> {
    let file = std::fs::File::open(path).map_err(Error::io("could not open", path))?;
    let mut digests = Digests::default();
    digests.read(file, || Ok(()))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(digests.artifact(name))
}
