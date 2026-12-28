//! Zstandard for blobs, blocks and metadata, with bounded decompression.

use std::cell::RefCell;

use serde::{Deserialize, Serialize};
use udm_core::{Error, ErrorKind, Result};
use zstd::bulk::{Compressor, Decompressor};
use zstd::zstd_safe::CParameter;

/// How hard to try to save bandwidth.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Effort {
    Fast,
    #[default]
    Balanced,
    /// High compression with long-distance matching. Many times slower.
    Maximum,
}

impl Effort {
    pub(crate) fn level(self) -> i32 {
        match self {
            Self::Fast => 1,
            // Level 5 saves 3 % more on programs, at a third of the speed.
            Self::Balanced => 3,
            Self::Maximum => 19,
        }
    }

    /// Threads that should compress at the same time. The tables of the highest
    /// level are large, so it gets fewer.
    pub fn threads(self) -> usize {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        if self == Self::Maximum { cores.min(8) } else { cores }
    }
}

/// Window log of [`Effort::Maximum`] for inputs larger than the level's own.
const LONG_WINDOW_LOG: u32 = 27;
const LONG_DISTANCE_FROM: usize = 8 * 1024 * 1024;
const SAMPLES: usize = 8;
const SAMPLE_BYTES: usize = 4 * 1024;

thread_local! {
    /// Reused for the cheap levels only: a high level context is large.
    static COMPRESSORS: RefCell<[Option<Compressor<'static>>; 2]> = const { RefCell::new([None, None]) };
    static DECOMPRESSOR: RefCell<Option<Decompressor<'static>>> = const { RefCell::new(None) };
}

fn unavailable(error: std::io::Error) -> Error {
    Error::internal(format!("compression is not available: {error}"))
}

/// Compresses `bytes` into one Zstandard frame, or returns `None` when that
/// would not save at least 1/32 of their size. Data that samples as
/// incompressible is not compressed at all, except with [`Effort::Maximum`].
pub fn compress(bytes: &[u8], effort: Effort) -> Result<Option<Vec<u8>>> {
    let sample = effort != Effort::Maximum && bytes.len() > 2 * SAMPLES * SAMPLE_BYTES;
    if bytes.len() < 64 || (sample && looks_incompressible(bytes)?) {
        return Ok(None);
    }
    let mut out = Vec::new();
    // The capacity is the largest result worth keeping.
    out.try_reserve_exact(bytes.len() - bytes.len() / 32)
        .map_err(|_| Error::new(ErrorKind::LimitExceeded, "not enough memory to compress"))?;
    let fits = match effort {
        Effort::Fast => with_reused(0, effort, |c| c.compress_to_buffer(bytes, &mut out).is_ok())?,
        Effort::Balanced => with_reused(1, effort, |c| c.compress_to_buffer(bytes, &mut out).is_ok())?,
        Effort::Maximum => {
            let mut compressor = Compressor::new(effort.level()).map_err(unavailable)?;
            if bytes.len() > LONG_DISTANCE_FROM {
                compressor.set_parameter(CParameter::EnableLongDistanceMatching(true)).map_err(unavailable)?;
                compressor.set_parameter(CParameter::WindowLog(LONG_WINDOW_LOG)).map_err(unavailable)?;
            }
            compressor.compress_to_buffer(bytes, &mut out).is_ok()
        }
    };
    Ok(fits.then_some(out))
}

fn with_reused<T>(slot: usize, effort: Effort, run: impl FnOnce(&mut Compressor<'static>) -> T) -> Result<T> {
    COMPRESSORS.with_borrow_mut(|compressors| {
        let compressor = match &mut compressors[slot] {
            Some(compressor) => compressor,
            empty => empty.insert(Compressor::new(effort.level()).map_err(unavailable)?),
        };
        Ok(run(compressor))
    })
}

/// Compresses a few spread samples quickly; media and archives give up here
/// without costing a full pass.
fn looks_incompressible(bytes: &[u8]) -> Result<bool> {
    let step = (bytes.len() - SAMPLE_BYTES) / (SAMPLES - 1);
    let mut sample = Vec::with_capacity(SAMPLES * SAMPLE_BYTES);
    for i in 0..SAMPLES {
        sample.extend_from_slice(&bytes[i * step..i * step + SAMPLE_BYTES]);
    }
    let mut out = Vec::with_capacity(sample.len() - sample.len() / 32);
    Ok(!with_reused(0, Effort::Fast, |c| c.compress_to_buffer(&sample, &mut out).is_ok())?)
}

/// Expands a frame made by [`compress`] to exactly `exact_len` bytes. Never
/// allocates or produces more than that, whatever the input claims.
pub fn decompress(bytes: &[u8], exact_len: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(exact_len)
        .map_err(|_| Error::new(ErrorKind::LimitExceeded, "not enough memory to unpack the data"))?;
    let written = DECOMPRESSOR.with_borrow_mut(|slot| {
        let decompressor = match slot {
            Some(decompressor) => decompressor,
            empty => empty.insert(Decompressor::new().map_err(unavailable)?),
        };
        decompressor
            .decompress_to_buffer(bytes, &mut out)
            .map_err(|e| Error::malformed(format!("packed data could not be unpacked: {e}")))
    })?;
    if written == exact_len { Ok(out) } else { Err(Error::malformed("packed data has the wrong length")) }
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::random_bytes;

    use super::*;

    #[test]
    fn round_trips_and_skips_what_does_not_shrink() {
        let text = b"a line of configuration that repeats\n".repeat(5000);
        for effort in [Effort::Fast, Effort::Balanced, Effort::Maximum] {
            let packed = compress(&text, effort).unwrap().unwrap();
            assert!(packed.len() < text.len() / 10);
            assert_eq!(decompress(&packed, text.len()).unwrap(), text);
            assert_eq!(compress(&random_bytes(1, 300_000), effort).unwrap(), None);
            assert_eq!(compress(b"tiny", effort).unwrap(), None);
        }
    }

    #[test]
    fn maximum_finds_repeats_that_samples_cannot_show() {
        let mut data = random_bytes(2, LONG_DISTANCE_FROM + 4096);
        data.extend_from_within(..);
        assert_eq!(compress(&data, Effort::Balanced).unwrap(), None);
        let packed = compress(&data, Effort::Maximum).unwrap().unwrap();
        assert!(packed.len() < data.len() * 6 / 10, "{}", packed.len());
        assert_eq!(decompress(&packed, data.len()).unwrap(), data);
    }

    #[test]
    fn decompression_is_bounded_and_strict() {
        let zeros = vec![0u8; 4 << 20];
        let bomb = compress(&zeros, Effort::Balanced).unwrap().unwrap();
        assert!(bomb.len() < 1000);
        for wrong in [0, 10, zeros.len() - 1, zeros.len() + 1] {
            assert_eq!(decompress(&bomb, wrong).unwrap_err().kind(), ErrorKind::Malformed, "{wrong}");
        }
        assert_eq!(decompress(&bomb[..bomb.len() - 1], zeros.len()).unwrap_err().kind(), ErrorKind::Malformed);
        assert_eq!(decompress(b"not a frame", 5).unwrap_err().kind(), ErrorKind::Malformed);
        assert_eq!(decompress(&bomb, usize::MAX).unwrap_err().kind(), ErrorKind::LimitExceeded);
    }
}
