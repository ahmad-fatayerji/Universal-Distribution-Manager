//! The `.udmlist` file: a folder's file list, for exchange by hand (spec 5.3).
//!
//! `magic | version | header length | header | header hash | section data`.
//! The header names each section with its sizes and hash; each section is one
//! zstd frame. Every size is bounded before memory is reserved for it.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use udm_core::codec::{decode_manifest, encode_manifest};
use udm_core::limits::MAX_MANIFEST_BYTES;
use udm_core::version::VersionClaim;
use udm_core::{ContentHash, Error, ErrorKind, Manifest, Result};

const MAGIC: [u8; 8] = *b"UDMLIST\0";
const VERSION: u16 = 1;
const MANIFEST: &str = "manifest";
const CLAIMS: &str = "claims";

const MAX_HEADER: u32 = 16 * 1024;
const MAX_SECTIONS: usize = 16;
const MAX_ID: usize = 32;
const MAX_CLAIMS: usize = 1000;
const MAX_CLAIM_BYTES: u64 = 32 * 1024 * 1024;
/// Largest total size of the sections that other components embed.
pub const MAX_SECTIONS_BYTES: u64 = 1024 * 1024 * 1024;
/// Entries listed by name in [`summary_json`].
const SUMMARY_FILES: usize = 1000;

#[derive(Serialize, Deserialize)]
struct Section {
    id: String,
    raw_len: u64,
    stored_len: u64,
    hash: ContentHash,
}

/// What a `.udmlist` file holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileList {
    pub manifest: Manifest,
    /// Statements about this build. They come from a file, so none is ranked
    /// above "confirmed by a person".
    pub claims: Vec<VersionClaim>,
    /// Extra data by short id, not interpreted here.
    pub sections: BTreeMap<String, Vec<u8>>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Bounds what a list takes in memory, given the size of each section.
fn check_sizes<'a>(sections: impl Iterator<Item = (&'a str, u64)>) -> Result<()> {
    let mut embedded = 0u64;
    for (id, len) in sections {
        let fits = match id {
            MANIFEST => len <= MAX_MANIFEST_BYTES,
            CLAIMS => len <= MAX_CLAIM_BYTES,
            _ => {
                embedded = embedded.saturating_add(len);
                embedded <= MAX_SECTIONS_BYTES
            }
        };
        if !fits {
            return Err(Error::new(ErrorKind::LimitExceeded, "the file list is too large"));
        }
    }
    Ok(())
}

fn encode_error(error: postcard::Error) -> Error {
    Error::internal(format!("could not encode the file list: {error}"))
}

fn check_claims(claims: &[VersionClaim], manifest: &Manifest) -> Result<()> {
    if claims.len() > MAX_CLAIMS {
        return Err(Error::new(ErrorKind::LimitExceeded, "too many version statements"));
    }
    let build = manifest.build_id();
    for claim in claims {
        claim.fact.validate()?;
        if claim.build != build {
            return Err(Error::malformed("version information is about a different version"));
        }
    }
    Ok(())
}

/// Writes the list to a temporary file next to `path`, then renames it into
/// place. `claims` must be about this manifest's build. Section ids are up to
/// 32 lower-case letters, digits or `-`; `manifest` and `claims` are taken.
/// Together they may hold [`MAX_SECTIONS_BYTES`].
pub fn write(
    path: &Path,
    manifest: &Manifest,
    claims: &[VersionClaim],
    sections: &BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    check_claims(claims, manifest)?;
    if sections.len() + 2 > MAX_SECTIONS {
        return Err(Error::new(ErrorKind::LimitExceeded, "too many sections"));
    }
    if let Some(id) = sections.keys().find(|id| !valid_id(id) || *id == MANIFEST || *id == CLAIMS) {
        return Err(Error::malformed(format!("{id:?} cannot name a section")));
    }
    let encoded = encode_manifest(manifest)?;
    let claims = postcard::to_stdvec(claims).map_err(encode_error)?;
    let parts = [(MANIFEST, encoded.as_slice()), (CLAIMS, claims.as_slice())];
    let parts = || parts.into_iter().chain(sections.iter().map(|(id, data)| (id.as_str(), data.as_slice())));
    check_sizes(parts().map(|(id, raw)| (id, raw.len() as u64)))?;

    let mut table = Vec::new();
    let mut stored = Vec::new();
    for (id, raw) in parts() {
        let packed = compress(raw).map_err(Error::io("could not compress", path))?;
        table.push(Section {
            id: id.into(),
            raw_len: raw.len() as u64,
            stored_len: packed.len() as u64,
            hash: ContentHash::of(raw),
        });
        stored.push(packed);
    }
    let header = postcard::to_stdvec(&table).map_err(encode_error)?;

    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}-{serial}.partial", std::process::id()));
    let temporary = Path::new(&name);
    let written = (|| {
        let mut file = File::create_new(temporary)?;
        file.write_all(&MAGIC)?;
        file.write_all(&VERSION.to_le_bytes())?;
        file.write_all(&(header.len() as u32).to_le_bytes())?;
        file.write_all(&header)?;
        file.write_all(ContentHash::of(&header).as_bytes())?;
        for part in &stored {
            file.write_all(part)?;
        }
        file.sync_all()
    })()
    .map_err(Error::io("could not write", temporary))
    .and_then(|()| udm_platform::replace_file(temporary, path));
    if written.is_err() {
        // The failure that matters is the one already in hand.
        let _ = fs::remove_file(temporary);
    }
    written
}

/// The fastest level: a list is mostly hashes, which no level makes smaller.
const COMPRESSION_LEVEL: i32 = 1;

fn compress(raw: &[u8]) -> io::Result<Vec<u8>> {
    let mut encoder = zstd::Encoder::new(Vec::new(), COMPRESSION_LEVEL)?;
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    encoder.multithread(threads as u32)?;
    encoder.set_pledged_src_size(Some(raw.len() as u64))?;
    encoder.write_all(raw)?;
    encoder.finish()
}

fn damaged(what: &str) -> Error {
    Error::malformed(format!("the file list is damaged: {what}"))
}

fn exact(file: &mut impl Read, buffer: &mut [u8]) -> Result<()> {
    file.read_exact(buffer).map_err(|_| damaged("it ends too soon"))
}

/// Reads and fully validates a `.udmlist` file from any source.
pub fn read(path: &Path) -> Result<FileList> {
    let mut file = File::open(path).map_err(Error::io("could not open", path))?;
    let size = file.metadata().map_err(Error::io("could not inspect", path))?.len();
    let mut start = [0u8; 14];
    exact(&mut file, &mut start)?;
    if start[..8] != MAGIC {
        return Err(Error::malformed("this is not a file list"));
    }
    if u16::from_le_bytes([start[8], start[9]]) != VERSION {
        return Err(Error::new(ErrorKind::Unsupported, "this file list needs a newer version of the app"));
    }
    let header_len = u32::from_le_bytes(start[10..].try_into().expect("four bytes"));
    if header_len > MAX_HEADER {
        return Err(Error::new(ErrorKind::LimitExceeded, "the file list header is too large"));
    }
    let mut header = vec![0u8; header_len as usize];
    exact(&mut file, &mut header)?;
    let mut hash = [0u8; 32];
    exact(&mut file, &mut hash)?;
    if ContentHash::of(&header).0 != hash {
        return Err(damaged("the header does not match its checksum"));
    }
    let (table, rest): (Vec<Section>, _) =
        postcard::take_from_bytes(&header).map_err(|_| damaged("the header cannot be read"))?;
    let ids: HashSet<&str> = table.iter().map(|s| s.id.as_str()).collect();
    if !rest.is_empty() || table.len() > MAX_SECTIONS || ids.len() != table.len() || !ids.into_iter().all(valid_id) {
        return Err(damaged("the header is not valid"));
    }
    check_sizes(table.iter().map(|s| (s.id.as_str(), s.raw_len)))?;
    // Checked: another program may be writing the file while it is read.
    let consumed = (start.len() + header.len() + hash.len()) as u64;
    let mut remaining = size.checked_sub(consumed).ok_or_else(|| damaged("it ends too soon"))?;
    for section in &table {
        remaining = remaining.checked_sub(section.stored_len).ok_or_else(|| damaged("it ends too soon"))?;
    }
    if remaining != 0 {
        return Err(damaged("there is extra data at the end"));
    }

    let mut sections = BTreeMap::new();
    for section in table {
        let data = unpack(&mut file, &section).map_err(|_| damaged("a part cannot be unpacked"))?;
        if data.len() as u64 != section.raw_len || ContentHash::of(&data) != section.hash {
            return Err(damaged("a part does not match its description"));
        }
        sections.insert(section.id, data);
    }
    let manifest = decode_manifest(&sections.remove(MANIFEST).ok_or_else(|| damaged("the list is missing"))?)?;
    let claims = sections.remove(CLAIMS).ok_or_else(|| damaged("the version information is missing"))?;
    let (mut claims, rest): (Vec<VersionClaim>, _) =
        postcard::take_from_bytes(&claims).map_err(|_| damaged("the version information cannot be read"))?;
    if !rest.is_empty() {
        return Err(damaged("the version information has extra data"));
    }
    check_claims(&claims, &manifest)?;
    for claim in &mut claims {
        claim.confidence = claim.confidence.min(udm_core::Confidence::UserConfirmed);
    }
    Ok(FileList { manifest, claims, sections })
}

/// Unpacks one section, stopping one byte past its declared size, so that a
/// small file cannot expand without bound.
fn unpack(file: &mut File, section: &Section) -> io::Result<Vec<u8>> {
    let mut decoder = zstd::Decoder::new(file.take(section.stored_len))?.single_frame();
    // Reserved only up to a modest amount on the word of the header.
    let mut data = Vec::with_capacity(section.raw_len.min(64 * 1024 * 1024) as usize);
    (&mut decoder).take(section.raw_len + 1).read_to_end(&mut data)?;
    // Leave the file at the start of the next section.
    io::copy(&mut decoder.finish(), &mut io::sink())?;
    Ok(data)
}

#[derive(Serialize)]
struct Summary<'a> {
    build_id: String,
    files: usize,
    total_bytes: u64,
    chunks: usize,
    average_chunk_bytes: u32,
    empty_folders: usize,
    entries: Vec<SummaryEntry<'a>>,
    entries_not_listed: usize,
}

#[derive(Serialize)]
struct SummaryEntry<'a> {
    path: &'a str,
    size: u64,
    hash: ContentHash,
}

/// A readable overview: totals and the first thousand files.
pub fn summary_json(manifest: &Manifest) -> String {
    let entries: Vec<_> = manifest
        .files
        .iter()
        .take(SUMMARY_FILES)
        .map(|f| SummaryEntry { path: f.path.as_str(), size: f.size, hash: f.hash })
        .collect();
    let summary = Summary {
        build_id: manifest.build_id().to_string(),
        files: manifest.files.len(),
        total_bytes: manifest.total_size(),
        chunks: manifest.chunk_count(),
        average_chunk_bytes: manifest.chunking.avg,
        empty_folders: manifest.empty_dirs.len(),
        entries_not_listed: manifest.files.len() - entries.len(),
        entries,
    };
    serde_json::to_string_pretty(&summary).expect("strings and numbers always serialise")
}
