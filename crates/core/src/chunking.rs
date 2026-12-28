//! Content-defined chunking shared by every producer and consumer of chunks, so
//! that identical bytes always yield identical chunk hashes.

use std::io::Read;

use fastcdc::v2020::{Normalization, StreamCDC};
use serde::{Deserialize, Serialize};

use crate::limits::{MAX_CHUNK_AVG, MAX_CHUNK_BYTES, MIN_CHUNK_AVG};
use crate::{ChunkRef, ContentHash, Error, ErrorKind, Result};

/// FastCDC (2020) parameters. Chunks are only comparable between manifests that
/// use equal parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChunkingParams {
    pub min: u32,
    pub avg: u32,
    pub max: u32,
}

impl ChunkingParams {
    /// 64 KiB average. Provisional; tuned by `benchmarks/`.
    pub const DEFAULT: Self = Self::with_average(64 * 1024);

    /// `avg` must be a power of two; min is a quarter and max four times it.
    pub const fn with_average(avg: u32) -> Self {
        Self { min: avg / 4, avg, max: avg * 4 }
    }

    /// Must be called on parameters that came from outside the process.
    pub fn validate(&self) -> Result<()> {
        let ok = self.avg.is_power_of_two()
            && (MIN_CHUNK_AVG..=MAX_CHUNK_AVG).contains(&self.avg)
            && self.min >= 1024
            && self.min < self.avg
            && self.avg < self.max
            && self.max <= MAX_CHUNK_BYTES
            && self.min.is_multiple_of(2)
            && self.max.is_multiple_of(2);
        if ok { Ok(()) } else { Err(Error::new(ErrorKind::Unsupported, "unsupported chunk sizes")) }
    }
}

impl Default for ChunkingParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Splits a stream into chunks, calling `visit` with each reference and its
/// bytes, in order. Memory use is bounded by a few multiples of `params.max`.
///
/// `map_io` turns a read error into an [`Error`] with the right path attached.
pub fn chunk_reader<R: Read>(
    reader: R,
    params: ChunkingParams,
    map_io: impl FnOnce(std::io::Error) -> Error,
    mut visit: impl FnMut(ChunkRef, &[u8]) -> Result<()>,
) -> Result<()> {
    let chunks = StreamCDC::with_level(
        reader,
        params.min as usize,
        params.avg as usize,
        params.max as usize,
        Normalization::Level1,
    );
    for chunk in chunks {
        match chunk {
            Ok(chunk) => {
                let reference = ChunkRef { hash: ContentHash::of(&chunk.data), len: chunk.length as u32 };
                visit(reference, &chunk.data)?;
            }
            Err(error) => return Err(map_io(error.into())),
        }
    }
    Ok(())
}
