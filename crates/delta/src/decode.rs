//! Rebuilding a file from its base and a delta, both codecs.

use std::io::{Read, Seek, SeekFrom, Write};

use udm_core::plan::DeltaCodec;
use udm_core::{Error, ErrorKind, Result};
use zstd::zstd_safe::{DCtx, find_frame_compressed_size, get_error_name};

use crate::{instructions, read_failed, write_failed};

/// Largest base file, and largest target file, of a [`DeltaCodec::ZstdPrefix`]
/// delta. Decoding holds both in memory.
pub const PREFIX_LIMIT: u64 = 32 * 1024 * 1024;

/// Rebuilds a file from its verified base and a delta, writing it to `out`.
///
/// Exactly `expected_len` bytes are produced or an error is returned; never
/// more are written, whatever the delta claims. A [`DeltaCodec::Rolling`] delta
/// needs a few MiB of memory whatever the size of the files; a
/// [`DeltaCodec::ZstdPrefix`] delta needs both files, which are refused above
/// [`PREFIX_LIMIT`]. The caller must verify the hash of the result, since a
/// wrong base can decode to wrong bytes.
///
/// To make a long decode cancellable, let `out` fail with
/// `std::io::Error::other(udm_core::Error::Cancelled)`: an engine error inside
/// an I/O error of `out` or `source` is returned as it is.
pub fn decode(
    codec: DeltaCodec,
    source: &mut (impl Read + Seek),
    delta: &[u8],
    expected_len: u64,
    out: &mut impl Write,
) -> Result<()> {
    let source_len = source.seek(SeekFrom::End(0)).map_err(read_failed)?;
    source.rewind().map_err(read_failed)?;
    match codec {
        DeltaCodec::ZstdPrefix => decode_prefix(source, source_len, delta, expected_len, out),
        DeltaCodec::Rolling => instructions::apply(source, source_len, delta, expected_len, out),
    }
}

pub(crate) fn wrong_length() -> Error {
    Error::malformed("a delta does not produce a file of the expected size")
}

fn decode_prefix(
    source: &mut impl Read,
    source_len: u64,
    delta: &[u8],
    expected_len: u64,
    out: &mut impl Write,
) -> Result<()> {
    if source_len > PREFIX_LIMIT || expected_len > PREFIX_LIMIT {
        return Err(Error::new(ErrorKind::LimitExceeded, "the file is too large for this kind of delta"));
    }
    let no_memory = |_| Error::new(ErrorKind::LimitExceeded, "not enough memory to rebuild a file");
    let damaged = |code| Error::malformed(format!("a delta is damaged: {}", get_error_name(code)));
    if find_frame_compressed_size(delta).map_err(damaged)? != delta.len() {
        return Err(wrong_length());
    }
    let mut old = Vec::new();
    old.try_reserve_exact(source_len as usize).map_err(no_memory)?;
    source.take(source_len).read_to_end(&mut old).map_err(read_failed)?;
    let mut new = Vec::new();
    new.try_reserve_exact(expected_len as usize).map_err(no_memory)?;

    let mut decoder = DCtx::try_create().ok_or_else(|| Error::internal("decompression is not available"))?;
    decoder.ref_prefix(&old).map_err(damaged)?;
    // Writes into the reserved capacity only.
    decoder.decompress(&mut new, delta).map_err(damaged)?;
    if new.len() as u64 != expected_len {
        return Err(wrong_length());
    }
    out.write_all(&new).map_err(write_failed)
}

#[cfg(test)]
mod tests {
    use std::io::{self, Cursor};

    use udm_core::testkit::random_bytes;
    use zstd::bulk::Compressor;
    use zstd::zstd_safe::CParameter;

    use super::*;

    fn prefix_delta(old: &[u8], new: &[u8]) -> Vec<u8> {
        let mut compressor = Compressor::new(5).unwrap();
        compressor.set_parameter(CParameter::EnableLongDistanceMatching(true)).unwrap();
        compressor.set_parameter(CParameter::WindowLog(24)).unwrap();
        compressor.compress_with_prefix(new, old).unwrap()
    }

    fn rebuilt(old: &[u8], delta: &[u8], len: u64) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let result = decode(DeltaCodec::ZstdPrefix, &mut Cursor::new(old), delta, len, &mut out);
        assert!(out.len() as u64 <= len);
        result.map(|()| out)
    }

    #[test]
    fn prefix_deltas_round_trip_and_are_strict() {
        let old = random_bytes(1, 3 << 20);
        let mut new = old.clone();
        new.splice(1000..1000, *b"inserted");
        let delta = prefix_delta(&old, &new);
        assert!(delta.len() < 1000, "{}", delta.len());
        assert!(rebuilt(&old, &delta, new.len() as u64).unwrap() == new);
        for wrong in [0, new.len() as u64 - 1, new.len() as u64 + 1] {
            assert_eq!(rebuilt(&old, &delta, wrong).unwrap_err().kind(), ErrorKind::Malformed);
        }
        let len = new.len() as u64;
        assert!(rebuilt(&old, &delta[..delta.len() - 1], len).is_err());
        assert!(rebuilt(&old, &[&delta[..], &[0]].concat(), len).is_err());
        assert!(rebuilt(&old, b"garbage", len).is_err());
        assert_eq!(rebuilt(&old, &delta, PREFIX_LIMIT + 1).unwrap_err().kind(), ErrorKind::LimitExceeded);
        for i in 0..delta.len().min(200) {
            let mut bad = delta.clone();
            bad[i] ^= 0x80;
            let _ = rebuilt(&old, &bad, len);
        }
    }

    #[test]
    fn a_bomb_is_stopped_at_the_expected_length() {
        let bomb = zstd::bulk::compress(&vec![0u8; 8 << 20], 3).unwrap();
        assert_eq!(rebuilt(&[], &bomb, 100).unwrap_err().kind(), ErrorKind::Malformed);
    }

    #[test]
    fn the_writer_can_cancel() {
        struct Cancelling;
        impl Write for Cancelling {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::other(Error::Cancelled))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let new = random_bytes(1, 1000);
        let mut writer = instructions::DeltaWriter::new(crate::Effort::Fast);
        writer.insert(&new).unwrap();
        for (codec, delta) in
            [(DeltaCodec::Rolling, writer.finish().unwrap()), (DeltaCodec::ZstdPrefix, prefix_delta(&[], &new))]
        {
            let error = decode(codec, &mut Cursor::new([]), &delta, 1000, &mut Cancelling).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Cancelled, "{codec:?}");
        }
    }
}
