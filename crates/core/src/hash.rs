//! Strong content hashing.

use std::fmt;
use std::io::{self, Read};
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A BLAKE3-256 hash of some bytes. It identifies content; it is never an
/// access token.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentHash(pub [u8; 32]);

impl ContentHash {
    pub fn of(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    /// Hashes a stream to its end, returning the hash and the byte count.
    pub fn of_reader(mut reader: impl Read) -> io::Result<(Self, u64)> {
        let mut hasher = Hasher::new();
        let mut buffer = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            let read = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            hasher.update(&buffer[..read]);
            total += read as u64;
        }
        Ok((hasher.finish(), total))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// First 12 hex digits, for logs and diagnostics.
    pub fn short(&self) -> String {
        self.to_string()[..12].to_owned()
    }
}

/// Incremental counterpart of [`ContentHash::of`].
#[derive(Clone, Default)]
pub struct Hasher(blake3::Hasher);

impl Hasher {
    pub fn new() -> Self {
        Self::default()
    }

    /// A hasher whose output can never collide with plain content hashes.
    pub fn with_domain(domain: &'static str) -> Self {
        Self(blake3::Hasher::new_derive_key(domain))
    }

    pub fn update(&mut self, bytes: &[u8]) -> &mut Self {
        self.0.update(bytes);
        self
    }

    /// [`Self::update`] spread over all cores, with the same result. Worthwhile
    /// for blocks of a few hundred KiB and more.
    pub fn update_parallel(&mut self, bytes: &[u8]) -> &mut Self {
        self.0.update_rayon(bytes);
        self
    }

    pub fn finish(&self) -> ContentHash {
        ContentHash(*self.0.finalize().as_bytes())
    }
}

impl io::Write for Hasher {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("expected 64 hexadecimal digits")]
pub struct ParseHexError;

pub(crate) fn write_hex(bytes: &[u8], f: &mut fmt::Formatter<'_>) -> fmt::Result {
    bytes.iter().try_for_each(|b| write!(f, "{b:02x}"))
}

pub(crate) fn parse_hex32(text: &str) -> Result<[u8; 32], ParseHexError> {
    let raw = text.as_bytes();
    if raw.len() != 64 {
        return Err(ParseHexError);
    }
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8).ok_or(ParseHexError);
    let mut out = [0u8; 32];
    for (slot, [high, low]) in out.iter_mut().zip(raw.as_chunks::<2>().0) {
        *slot = digit(*high)? << 4 | digit(*low)?;
    }
    Ok(out)
}

/// Hex in human-readable formats (JSON), raw bytes in binary ones.
pub(crate) fn serialize32<S: Serializer>(bytes: &[u8; 32], s: S) -> Result<S::Ok, S::Error> {
    if s.is_human_readable() {
        struct Hex<'a>(&'a [u8; 32]);
        impl fmt::Display for Hex<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write_hex(self.0, f)
            }
        }
        s.collect_str(&Hex(bytes))
    } else {
        bytes.serialize(s)
    }
}

pub(crate) fn deserialize32<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 32], D::Error> {
    if d.is_human_readable() {
        let text = String::deserialize(d)?;
        parse_hex32(&text).map_err(serde::de::Error::custom)
    } else {
        <[u8; 32]>::deserialize(d)
    }
}

macro_rules! bytes32_traits {
    ($name:ident) => {
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                $crate::hash::write_hex(&self.0, f)
            }
        }
        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}({:.12})", stringify!($name), self.to_string())
            }
        }
        impl std::str::FromStr for $name {
            type Err = $crate::hash::ParseHexError;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                $crate::hash::parse_hex32(s).map(Self)
            }
        }
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                $crate::hash::serialize32(&self.0, s)
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                $crate::hash::deserialize32(d).map(Self)
            }
        }
    };
}
pub(crate) use bytes32_traits;

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_hex(&self.0, f)
    }
}
impl fmt::Debug for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentHash({:.12})", self.to_string())
    }
}
impl FromStr for ContentHash {
    type Err = ParseHexError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        parse_hex32(s).map(Self)
    }
}
impl Serialize for ContentHash {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serialize32(&self.0, s)
    }
}
impl<'de> Deserialize<'de> for ContentHash {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        deserialize32(d).map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_and_json_is_readable() {
        let hash = ContentHash::of(b"udm");
        assert_eq!(hash.to_string().parse::<ContentHash>().unwrap(), hash);
        let json = serde_json::to_string(&hash).unwrap();
        assert_eq!(json, format!("\"{hash}\""));
        assert_eq!(serde_json::from_str::<ContentHash>(&json).unwrap(), hash);
        assert_eq!(postcard::to_stdvec(&hash).unwrap().len(), 32);
        assert!("zz".repeat(32).parse::<ContentHash>().is_err());
        assert!("ab".parse::<ContentHash>().is_err());
    }

    #[test]
    fn reader_matches_slice() {
        let data = vec![7u8; 1_000_003];
        let (hash, len) = ContentHash::of_reader(&data[..]).unwrap();
        assert_eq!((hash, len), (ContentHash::of(&data), data.len() as u64));
        let mut hasher = Hasher::new();
        data.chunks(300_001).for_each(|part| _ = hasher.update_parallel(part));
        assert_eq!(hasher.finish(), hash);
    }
}
