//! Finding reusable data and choosing how to rebuild each file.

use std::io::{Read, Seek, Write};

use udm_core::plan::DeltaCodec;
use udm_core::{Error, ErrorKind, Result};

/// Rebuilds a file from its verified base and a delta.
pub fn decode(
    _codec: DeltaCodec,
    _source: &mut (impl Read + Seek),
    _delta: &[u8],
    _expected_len: u64,
    _out: &mut impl Write,
) -> Result<()> {
    Err(Error::new(ErrorKind::Unsupported, "deltas are not implemented yet"))
}
