//! Rolling-checksum signatures of base files.

use std::collections::BTreeMap;
use std::io::Read;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use udm_core::limits::{MAX_FILE_BYTES, MAX_FILES};
use udm_core::{ContentHash, Error, ErrorKind, Hasher, OpContext, RelPath, Result};

use crate::read_failed;

const MIN_BLOCK: u32 = 2 * 1024;
const MAX_BLOCK: u32 = 64 * 1024;
/// Bounds the memory a single signature from outside may claim.
const MAX_BLOCKS: usize = 32 << 20;
const READ_BYTES: usize = 8 << 20;

/// Odd multiplier of the polynomial rolling checksum (from PCG).
const MULTIPLIER: u64 = 0x5851_f42d_4c95_7f2d;

/// `MULTIPLIER^8 .. MULTIPLIER^0`
const POWERS: [u64; 9] = {
    let mut powers = [1u64; 9];
    let mut at = 8;
    while at > 0 {
        powers[at - 1] = powers[at].wrapping_mul(MULTIPLIER);
        at -= 1;
    }
    powers
};

/// Sum of `byte * MULTIPLIER^(distance from the end)`; rolls in constant time.
pub(crate) fn rolling_sum(window: &[u8]) -> u64 {
    let (groups, rest) = window.as_chunks::<8>();
    // Eight independent products per step instead of a chain of eight.
    let sum = groups.iter().fold(0u64, |sum, group| {
        let products = group.iter().zip(&POWERS[1..]).map(|(&byte, power)| u64::from(byte).wrapping_mul(*power));
        products.fold(sum.wrapping_mul(POWERS[0]), u64::wrapping_add)
    });
    rest.iter().fold(sum, |sum, &byte| sum.wrapping_mul(MULTIPLIER).wrapping_add(u64::from(byte)))
}

/// Removes the leading byte of a window and appends one.
#[derive(Clone, Copy)]
pub(crate) struct Roller(u64);

impl Roller {
    pub(crate) fn new(window: usize) -> Self {
        Self(MULTIPLIER.wrapping_pow(window as u32))
    }

    #[inline]
    pub(crate) fn roll(self, sum: u64, leaving: u8, entering: u8) -> u64 {
        sum.wrapping_mul(MULTIPLIER)
            .wrapping_add(u64::from(entering))
            .wrapping_sub(self.0.wrapping_mul(u64::from(leaving)))
    }
}

/// The short form of a rolling sum that signatures store.
#[inline]
pub(crate) fn weak_of(sum: u64) -> u32 {
    (sum >> 32) as u32
}

pub(crate) fn strong_of(block: &[u8]) -> [u8; 16] {
    let hash = ContentHash::of(block);
    hash.0[..16].try_into().expect("a hash is 32 bytes")
}

/// Checksums of one block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockSignature {
    pub weak: u32,
    /// The first 16 bytes of the block's BLAKE3 hash.
    pub strong: [u8; 16],
}

/// Checksums of every block of one file, enough to find its content again in a
/// new version without having its bytes. Always internally consistent: it can
/// only be built by [`FileSignature::compute`] or by deserialising, which
/// validates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Unchecked")]
pub struct FileSignature {
    size: u64,
    hash: ContentHash,
    block_size: u32,
    /// The last block may be shorter than `block_size`.
    blocks: Vec<BlockSignature>,
}

#[derive(Deserialize)]
struct Unchecked {
    size: u64,
    hash: ContentHash,
    block_size: u32,
    blocks: Vec<BlockSignature>,
}

impl TryFrom<Unchecked> for FileSignature {
    type Error = Error;

    fn try_from(raw: Unchecked) -> Result<Self> {
        let Unchecked { size, hash, block_size, blocks } = raw;
        let consistent = size <= MAX_FILE_BYTES
            && block_size.is_power_of_two()
            && (MIN_BLOCK..=MAX_BLOCK).contains(&block_size)
            && blocks.len() <= MAX_BLOCKS
            && blocks.len() as u64 == size.div_ceil(u64::from(block_size));
        if consistent {
            Ok(Self { size, hash, block_size, blocks })
        } else {
            Err(Error::malformed("a file signature is inconsistent"))
        }
    }
}

/// About the square root of the size, which balances the size of the signature
/// against the bytes lost around each edit.
fn block_size_for(size: u64) -> u32 {
    let root = size.isqrt().min(u64::from(MAX_BLOCK)) as u32;
    root.next_power_of_two().clamp(MIN_BLOCK, MAX_BLOCK)
}

impl FileSignature {
    /// Reads `size` bytes once, hashing on all cores while the next part is
    /// being read. A stream that is longer or shorter than `size` is
    /// [`ErrorKind::SourceChanged`].
    pub fn compute(mut reader: impl Read + Send, size: u64, ctx: &OpContext) -> Result<Self> {
        let block_size = block_size_for(size);
        let count = size.div_ceil(u64::from(block_size));
        if size > MAX_FILE_BYTES || count > MAX_BLOCKS as u64 {
            return Err(Error::new(ErrorKind::LimitExceeded, "a file is too large for a signature"));
        }
        let changed = || Error::new(ErrorKind::SourceChanged, "a file changed while it was being read");
        let mut blocks = Vec::with_capacity(count as usize);
        let mut hasher = Hasher::new();
        let mut left = size;
        // Parts are a multiple of every block size, so only the last block is short.
        let mut read = |part: &mut Vec<u8>| {
            ctx.check()?;
            part.resize(left.min(READ_BYTES as u64) as usize, 0);
            left -= part.len() as u64;
            reader.read_exact(part).map_err(|e| match e.kind() {
                std::io::ErrorKind::UnexpectedEof => changed(),
                _ => read_failed(e),
            })
        };
        let (mut part, mut next) = (Vec::new(), Vec::new());
        read(&mut part)?;
        while !part.is_empty() {
            let (loaded, (found, ())) = rayon::join(
                || read(&mut next),
                || {
                    let sign =
                        |block: &[u8]| BlockSignature { weak: weak_of(rolling_sum(block)), strong: strong_of(block) };
                    rayon::join(
                        || part.par_chunks(block_size as usize).map(sign).collect::<Vec<_>>(),
                        || {
                            hasher.update(&part);
                        },
                    )
                },
            );
            loaded?;
            blocks.extend(found);
            std::mem::swap(&mut part, &mut next);
        }
        if reader.read(&mut [0u8]).map_err(read_failed)? != 0 {
            return Err(changed());
        }
        Ok(Self { size, hash: hasher.finish(), block_size, blocks })
    }

    /// Size of the signed file.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Content hash of the signed file.
    pub fn hash(&self) -> ContentHash {
        self.hash
    }

    pub fn block_size(&self) -> u32 {
        self.block_size
    }

    pub fn blocks(&self) -> &[BlockSignature] {
        &self.blocks
    }
}

/// Signatures of the files of a base version, by path.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignatureSet {
    files: BTreeMap<RelPath, FileSignature>,
}

impl SignatureSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, path: RelPath, signature: FileSignature) {
        self.files.insert(path, signature);
    }

    pub fn get(&self, path: &RelPath) -> Option<&FileSignature> {
        self.files.get(path)
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Bounds on the whole set, for one that came from outside. Each signature
    /// was already checked when it was deserialised.
    pub fn validate(&self) -> Result<()> {
        let blocks: usize = self.files.values().map(|f| f.blocks.len()).sum();
        if self.files.len() > MAX_FILES || blocks > MAX_BLOCKS {
            return Err(Error::new(ErrorKind::LimitExceeded, "too many file signatures"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use udm_core::codec::{decode_framed, encode_framed};
    use udm_core::testkit::random_bytes;

    use super::*;

    #[test]
    fn rolling_equals_recomputing() {
        let data = random_bytes(3, 5000);
        for len in 0..40 {
            let plain = data[..len].iter().fold(0u64, |sum, &b| sum.wrapping_mul(MULTIPLIER).wrapping_add(b.into()));
            assert_eq!(rolling_sum(&data[..len]), plain, "{len}");
        }
        let window = 2048;
        let roller = Roller::new(window);
        let mut sum = rolling_sum(&data[..window]);
        for at in 1..data.len() - window {
            sum = roller.roll(sum, data[at - 1], data[at + window - 1]);
            assert_eq!(sum, rolling_sum(&data[at..at + window]), "{at}");
        }
    }

    #[test]
    fn signatures_cover_the_file_and_validate_on_the_way_in() {
        let data = random_bytes(4, 20 * 1024 * 1024 + 17);
        let ctx = OpContext::detached();
        let signature = FileSignature::compute(&data[..], data.len() as u64, &ctx).unwrap();
        assert_eq!(signature.hash(), ContentHash::of(&data));
        assert_eq!(signature.block_size(), 8192);
        assert_eq!(signature.blocks().len(), data.len().div_ceil(8192));
        assert_eq!(signature.blocks().last().unwrap().strong, strong_of(&data[data.len() - 17..]));

        for wrong in [data.len() - 1, data.len() + 1] {
            let error = FileSignature::compute(&data[..], wrong as u64, &ctx).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::SourceChanged);
        }

        let magic = *b"TESTSIGS";
        let mut set = SignatureSet::new();
        set.insert(RelPath::parse("a").unwrap(), signature.clone());
        let bytes = encode_framed(magic, 1, &set).unwrap();
        assert_eq!(decode_framed::<SignatureSet>(magic, 1, &bytes, "signatures").unwrap(), set);

        let mut broken = signature;
        broken.blocks.pop();
        set.insert(RelPath::parse("a").unwrap(), broken);
        let bytes = encode_framed(magic, 1, &set).unwrap();
        assert!(decode_framed::<SignatureSet>(magic, 1, &bytes, "signatures").is_err());
    }
}
