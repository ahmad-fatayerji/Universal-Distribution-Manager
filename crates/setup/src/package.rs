//! The setup file: `udm.exe`, and behind it a small header and the other
//! programs, compressed.
//!
//! ```text
//! the program | "UDMSETUP" | format u32 | body length u64 | BLAKE3 | body
//! body: count u32, then per file: name length u16, name, size u64,
//!       packed size u64, zstd data
//! ```
//!
//! The hash covers the program as well, so a damaged or cut download is told
//! apart before anything is written. The two places of a Windows program that
//! signing changes (the checksum and where the signature is) are left out, so
//! the finished setup file can be signed.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::{FileExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use udm_core::{Error, ErrorKind, OpContext, Result};

use crate::{APP, HELPERS};

const MAGIC: &[u8; 8] = b"UDMSETUP";
const FORMAT: u32 = 1;
const HEADER: u64 = 8 + 4 + 8 + 32;
/// How much of a file holds the headers of a Windows program.
const PE_HEADERS: u64 = 64 * 1024;
const MAX_SECTIONS: u16 = 96;
const MAX_PROGRAM: u64 = 512 * 1024 * 1024;
const MAX_BODY: u64 = 1024 * 1024 * 1024;
const MAX_FILES: u32 = 8;
const MAX_NAME: u16 = 64;
/// The largest window the decoder may allocate, as a power of two.
const WINDOW_LOG: u32 = 27;
const LEVEL: i32 = 19;
const CHUNK: usize = 256 * 1024;
/// Others may read, move and delete the file, but not write to it.
const SHARE_READ_AND_DELETE: u32 = 1 | 4;

/// Where a Windows program ends, and the parts of its headers that signing
/// changes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Program {
    /// Where the last section ends.
    end: u64,
    checksum_at: usize,
    /// The entry of the data directory that says where the signature is.
    signature_entry_at: Option<usize>,
    signature_at: u64,
}

impl Program {
    fn read(head: &[u8]) -> Option<Self> {
        let u16_at = |at: usize| Some(u16::from_le_bytes(head.get(at..at + 2)?.try_into().ok()?));
        let u32_at = |at: usize| Some(u32::from_le_bytes(head.get(at..at + 4)?.try_into().ok()?));
        if head.get(..2)? != b"MZ" {
            return None;
        }
        let pe = u32_at(0x3C)? as usize;
        if pe > head.len() || head.get(pe..pe + 4)? != b"PE\0\0" {
            return None;
        }
        let sections = u16_at(pe + 6)?;
        let optional = pe + 24;
        let table = optional + usize::from(u16_at(pe + 20)?);
        let directory = match u16_at(optional)? {
            0x20B => 112,
            0x10B => 96,
            _ => return None,
        };
        if sections == 0 || sections > MAX_SECTIONS {
            return None;
        }
        let mut end = u64::from(u32_at(optional + 60)?);
        for section in 0..usize::from(sections) {
            let at = table + section * 40;
            end = end.max(u64::from(u32_at(at + 16)?) + u64::from(u32_at(at + 20)?));
        }
        // The fifth entry of the directory, where there are that many.
        let entry = optional + directory + 4 * 8;
        let signature_entry_at = (u32_at(optional + directory - 4)? > 4 && entry + 8 <= table).then_some(entry);
        let signature_at = match signature_entry_at {
            Some(at) => u64::from(u32_at(at)?),
            None => 0,
        };
        Some(Self { end, checksum_at: optional + 64, signature_entry_at, signature_at })
    }

    /// Blanks what signing changes in the bytes that start at `offset`.
    fn mask(&self, bytes: &mut [u8], offset: u64) {
        let fields = [(self.checksum_at, 4)].into_iter().chain(self.signature_entry_at.map(|at| (at, 8)));
        for (at, length) in fields {
            for position in at..at + length {
                if let Some(byte) = (position as u64).checked_sub(offset).and_then(|i| bytes.get_mut(i as usize)) {
                    *byte = 0;
                }
            }
        }
    }
}

#[derive(Debug)]
struct Entry {
    name: &'static str,
    size: u64,
    at: u64,
    packed: u64,
}

/// A setup file that has been read from end to end and found whole. It stays
/// open and cannot be written to, so what was found whole is what is installed,
/// whatever gets its name in the meantime.
#[derive(Debug)]
pub struct Package {
    file: File,
    path: PathBuf,
    program: Program,
    entries: Vec<Entry>,
}

fn damaged() -> Error {
    Error::new(ErrorKind::Corrupted, "the setup file is damaged or was not downloaded completely")
}

/// Reads `file` from `at` on, independent of anybody else who reads it.
struct Reader<'a> {
    file: &'a File,
    at: u64,
}

impl Read for Reader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.file.seek_read(buffer, self.at)?;
        self.at += count as u64;
        Ok(count)
    }
}

/// Calls `take` with the bytes from `from` to `to`, a piece at a time.
fn pieces(
    file: &File,
    from: u64,
    to: u64,
    mut take: impl FnMut(&mut [u8], u64) -> Result<()>,
) -> io::Result<Result<()>> {
    let mut reader = Reader { file, at: from };
    let mut buffer = vec![0; CHUNK];
    while reader.at < to {
        let at = reader.at;
        let want = usize::try_from((to - at).min(CHUNK as u64)).unwrap_or(CHUNK);
        reader.read_exact(&mut buffer[..want])?;
        if let Err(error) = take(&mut buffer[..want], at) {
            return Ok(Err(error));
        }
    }
    Ok(Ok(()))
}

/// The hash of the program, the header before the hash, and the body.
fn digest(file: &File, program: &Program, body: u64) -> io::Result<blake3::Hash> {
    let mut hasher = blake3::Hasher::new();
    let mut add = |bytes: &mut [u8], at: u64| {
        program.mask(bytes, at);
        hasher.update(bytes);
        Ok(())
    };
    // Masking only reaches the first piece; positions further on never match.
    let _ = pieces(file, 0, program.end + HEADER - 32, &mut add)?;
    let start = program.end + HEADER;
    let _ = pieces(file, start, start + body, &mut add)?;
    Ok(hasher.finalize())
}

fn head_of(file: &File) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    Reader { file, at: 0 }.take(PE_HEADERS).read_to_end(&mut head)?;
    Ok(head)
}

/// Whether `path` is a setup file. `None` for a program without a packed part,
/// an error for one whose packed part is not whole.
pub fn inspect(path: &Path) -> Result<Option<Package>> {
    let read = || Error::io("could not read", path);
    let file = File::options().read(true).share_mode(SHARE_READ_AND_DELETE).open(path).map_err(read())?;
    let length = file.metadata().map_err(read())?.len();
    let Some(program) = Program::read(&head_of(&file).map_err(read())?) else { return Ok(None) };
    if length < program.end {
        return Err(damaged());
    }
    let mut magic = Vec::new();
    let start = Reader { file: &file, at: program.end };
    start.take(MAGIC.len() as u64).read_to_end(&mut magic).map_err(read())?;
    // Cut inside the first word of the packed part, it is still a setup file.
    if magic.is_empty() || !MAGIC.starts_with(&magic) {
        return Ok(None);
    }
    let entries = verify(&file, &program, length)?;
    Ok(Some(Package { file, path: path.to_owned(), program, entries }))
}

/// Checks the header and the hash of everything before it believes the list.
fn verify(file: &File, program: &Program, length: u64) -> Result<Vec<Entry>> {
    let mut reader = Reader { file, at: program.end + MAGIC.len() as u64 };
    if u32::from_le_bytes(take(&mut reader)?) != FORMAT {
        return Err(Error::new(ErrorKind::Unsupported, "the setup file is of a newer kind"));
    }
    let body = u64::from_le_bytes(take(&mut reader)?);
    let hash: [u8; 32] = take(&mut reader)?;
    let end = (program.end + HEADER).checked_add(body).filter(|_| body <= MAX_BODY).ok_or_else(damaged)?;
    // Behind the packed part there is nothing but a signature, if it has one.
    let signed = program.signature_at == end.next_multiple_of(8) && program.signature_at < length;
    if end > length || (end < length && !signed) {
        return Err(damaged());
    }
    if digest(file, program, body).map_err(|_| damaged())?.as_bytes() != &hash {
        return Err(damaged());
    }
    table(reader, end)
}

fn take<const N: usize>(reader: &mut Reader) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    reader.read_exact(&mut bytes).map_err(|_| damaged())?;
    Ok(bytes)
}

/// The list of files in the body, from `reader` to `to`. Whatever in it goes
/// beyond `to` is caught at the latest when the end does not fit.
fn table(mut reader: Reader, to: u64) -> Result<Vec<Entry>> {
    let count = u32::from_le_bytes(take(&mut reader)?);
    if count == 0 || count > MAX_FILES {
        return Err(damaged());
    }
    let mut entries: Vec<Entry> = Vec::new();
    for _ in 0..count {
        let length = u16::from_le_bytes(take(&mut reader)?);
        if length > MAX_NAME {
            return Err(damaged());
        }
        let mut name = vec![0; usize::from(length)];
        reader.read_exact(&mut name).map_err(|_| damaged())?;
        // Only the programs of an installation, each once: a name is never a path.
        let name = HELPERS.into_iter().find(|helper| helper.as_bytes() == name).ok_or_else(damaged)?;
        if entries.iter().any(|entry| entry.name == name) {
            return Err(damaged());
        }
        let size = u64::from_le_bytes(take(&mut reader)?);
        let packed = u64::from_le_bytes(take(&mut reader)?);
        if size > MAX_PROGRAM {
            return Err(Error::new(ErrorKind::LimitExceeded, "a file in the setup is larger than any program of UDM"));
        }
        entries.push(Entry { name, size, at: reader.at, packed });
        reader.at = reader.at.checked_add(packed).filter(|&next| next <= to).ok_or_else(damaged)?;
    }
    if reader.at != to || entries.len() != HELPERS.len() {
        return Err(damaged());
    }
    Ok(entries)
}

impl Package {
    /// The files an installation gets, the app first, each with its size.
    pub fn files(&self) -> Vec<(&'static str, u64)> {
        let helpers = self.entries.iter().map(|entry| (entry.name, entry.size));
        [(APP, self.program.end)].into_iter().chain(helpers).collect()
    }

    pub fn total_bytes(&self) -> u64 {
        self.files().iter().map(|(_, size)| size).sum()
    }

    /// Writes the file called `name`, telling `wrote` how many bytes each piece
    /// had. Stops between pieces when cancelled.
    pub fn write(&self, name: &str, out: &mut impl Write, ctx: &OpContext, mut wrote: impl FnMut(u64)) -> Result<()> {
        let read = || Error::io("could not read", &self.path);
        let save = |e| Error::io("could not save", name)(e);
        if name == APP {
            let program = self.program;
            return pieces(&self.file, 0, program.end, |bytes, at| {
                ctx.check()?;
                program.mask(bytes, at);
                out.write_all(bytes).map_err(save)?;
                wrote(bytes.len() as u64);
                Ok(())
            })
            .map_err(read())?;
        }
        let entry = self.entries.iter().find(|entry| entry.name == name).ok_or_else(damaged)?;
        let packed = Reader { file: &self.file, at: entry.at }.take(entry.packed);
        let mut decoder = zstd::stream::read::Decoder::new(packed).map_err(read())?;
        decoder.window_log_max(WINDOW_LOG).map_err(read())?;
        let mut buffer = vec![0; CHUNK];
        let mut left = entry.size;
        loop {
            ctx.check()?;
            let count = decoder.read(&mut buffer).map_err(|_| damaged())?;
            if count == 0 {
                break;
            }
            left = left.checked_sub(count as u64).ok_or_else(damaged)?;
            out.write_all(&buffer[..count]).map_err(save)?;
            wrote(count as u64);
        }
        if left == 0 { Ok(()) } else { Err(damaged()) }
    }
}

/// Makes a setup file at `out` from the built `udm.exe` and the other programs.
pub fn pack(program: &Path, helpers: &[impl AsRef<Path>], out: &Path) -> Result<()> {
    fn read(path: &Path) -> impl FnOnce(io::Error) -> Error {
        Error::io("could not read", path)
    }
    let save = || Error::io("could not save", out);
    let source = File::open(program).map_err(read(program))?;
    let head = head_of(&source).map_err(read(program))?;
    let length = source.metadata().map_err(read(program))?.len();
    let found = Program::read(&head).filter(|found| found.end == length);
    let found = found.ok_or_else(|| {
        Error::malformed("the program to pack must be a Windows program without a signature or anything appended")
    })?;
    let mut names: Vec<&str> = Vec::new();
    for helper in helpers {
        let name = helper.as_ref().file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let known = HELPERS.into_iter().find(|known| *known == name);
        names.push(
            known
                .filter(|known| !names.contains(known))
                .ok_or_else(|| Error::malformed(format!("pack {} and {}, each once", HELPERS[0], HELPERS[1])))?,
        );
    }
    if names.len() != HELPERS.len() {
        return Err(Error::malformed(format!("pack {} and {}", HELPERS[0], HELPERS[1])));
    }

    let mut file = File::options().read(true).write(true).create(true).truncate(true).open(out).map_err(save())?;
    let _ = pieces(&source, 0, length, |bytes, at| {
        found.mask(bytes, at);
        file.write_all(bytes).map_err(save())
    })
    .map_err(read(program))?;
    let written = (|| -> io::Result<()> {
        file.write_all(MAGIC)?;
        file.write_all(&FORMAT.to_le_bytes())?;
        // The length of the body and the hash follow once they are known.
        file.write_all(&[0; 40])?;
        file.write_all(&(names.len() as u32).to_le_bytes())?;
        for (helper, name) in helpers.iter().zip(&names) {
            let mut input = File::open(helper.as_ref())?;
            let size = input.metadata()?.len();
            file.write_all(&(name.len() as u16).to_le_bytes())?;
            file.write_all(name.as_bytes())?;
            file.write_all(&size.to_le_bytes())?;
            let lengths = file.stream_position()?;
            file.write_all(&[0; 8])?;
            let mut encoder = zstd::stream::write::Encoder::new(&mut file, LEVEL)?;
            io::copy(&mut input, &mut encoder)?;
            encoder.finish()?;
            let end = file.stream_position()?;
            file.seek(SeekFrom::Start(lengths))?;
            file.write_all(&(end - lengths - 8).to_le_bytes())?;
            file.seek(SeekFrom::Start(end))?;
        }
        let body = file.stream_position()? - length - HEADER;
        file.seek(SeekFrom::Start(length + 12))?;
        file.write_all(&body.to_le_bytes())?;
        let hash = digest(&file, &found, body)?;
        file.seek(SeekFrom::Start(length + HEADER - 32))?;
        file.write_all(hash.as_bytes())?;
        file.sync_all()
    })();
    written.map_err(save())?;
    drop(file);
    // Read back the way a setup reads itself.
    inspect(out)?.ok_or_else(damaged).map(drop)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::testing::World;

    fn kind(path: &Path) -> Option<ErrorKind> {
        inspect(path).err().map(|error| error.kind())
    }

    fn contents(package: &Package, name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        package.write(name, &mut out, &OpContext::detached(), |_| {}).expect("written");
        out
    }

    #[test]
    fn what_is_packed_comes_out_as_it_went_in() {
        let world = World::new();
        let setup = world.setup_file("7");
        let package = inspect(&setup).expect("whole").expect("a setup file");
        let source = setup.parent().expect("a folder");
        for (name, size) in package.files() {
            let original = fs::read(source.join(name)).expect("readable");
            assert_eq!((contents(&package, name), size), (original.clone(), original.len() as u64), "{name}");
        }
        assert_eq!(package.files().len(), 3);
        // The program alone is not a setup file, and neither is a text file.
        assert!(inspect(&source.join(APP)).expect("readable").is_none());
        assert!(inspect(&source.join(HELPERS[0])).expect("readable").is_none());
    }

    #[test]
    fn a_cut_or_changed_download_is_recognised() {
        let world = World::new();
        let setup = world.setup_file("7");
        let whole = fs::read(&setup).expect("readable");
        let program = fs::read(setup.with_file_name(APP)).expect("readable").len();
        let broken = world.root().join("broken.exe");
        let header = HEADER as usize;
        // Cut inside the program, the first word, the header and the body.
        for length in
            [program - 1, program + 1, program + 7, program + header - 1, program + header + 3, whole.len() - 1]
        {
            fs::write(&broken, &whole[..length]).expect("written");
            assert_eq!(kind(&broken), Some(ErrorKind::Corrupted), "cut to {length}");
        }
        // One bit anywhere: in the program, the length, the hash and the body.
        for at in [0x210, program + 12, program + 20, program + header + 30, whole.len() - 2] {
            let mut bytes = whole.clone();
            bytes[at] ^= 1;
            fs::write(&broken, bytes).expect("written");
            assert_eq!(kind(&broken), Some(ErrorKind::Corrupted), "changed at {at}");
        }
        fs::write(&broken, [&whole[..], b"more"].concat()).expect("written");
        assert_eq!(kind(&broken), Some(ErrorKind::Corrupted));
        let mut newer = whole.clone();
        newer[program + 8] = 2;
        fs::write(&broken, newer).expect("written");
        assert_eq!(kind(&broken), Some(ErrorKind::Unsupported));
    }

    #[test]
    fn a_setup_file_can_be_signed() {
        let world = World::new();
        let setup = world.setup_file("7");
        let mut bytes = fs::read(&setup).expect("readable");
        let program = Program::read(&bytes).expect("a program");
        let entry = program.signature_entry_at.expect("an entry");
        bytes.resize(bytes.len().next_multiple_of(8), 0);
        let at = bytes.len() as u32;
        bytes.extend([7; 64]);
        bytes[entry..entry + 4].copy_from_slice(&at.to_le_bytes());
        bytes[entry + 4..entry + 8].copy_from_slice(&64u32.to_le_bytes());
        bytes[program.checksum_at] = 9;
        let signed = world.root().join("signed.exe");
        fs::write(&signed, &bytes).expect("written");
        let package = inspect(&signed).expect("whole").expect("a setup file");
        // The installed program carries no trace of the setup's signature.
        assert_eq!(contents(&package, APP), fs::read(setup.with_file_name(APP)).expect("readable"));
        drop(package);

        // A signed program on its own stays a program.
        let mut alone = fs::read(setup.with_file_name(APP)).expect("readable");
        let at = alone.len() as u32;
        alone[entry..entry + 4].copy_from_slice(&at.to_le_bytes());
        alone.extend([64, 0, 0, 0, 0, 2, 2, 0, 1, 2, 3, 4]);
        fs::write(&signed, &alone).expect("written");
        assert!(inspect(&signed).expect("readable").is_none());
        assert!(pack(&signed, &[setup.with_file_name(HELPERS[0])], &world.root().join("no.exe")).is_err());
    }

    /// A setup file around `body`, with the hash that such a body would have.
    fn around(world: &World, body: &[u8]) -> PathBuf {
        let program = crate::testing::fake_program(b"app");
        let mut bytes = program.clone();
        bytes.extend(MAGIC);
        bytes.extend(FORMAT.to_le_bytes());
        bytes.extend((body.len() as u64).to_le_bytes());
        let mut hasher = blake3::Hasher::new();
        let mut masked = bytes.clone();
        Program::read(&program).expect("a program").mask(&mut masked, 0);
        hasher.update(&masked);
        hasher.update(body);
        bytes.extend(hasher.finalize().as_bytes());
        bytes.extend(body);
        let path = world.root().join(format!("{}.exe", blake3::hash(body)));
        fs::write(&path, bytes).expect("written");
        path
    }

    #[test]
    fn what_was_checked_is_what_is_installed() {
        let world = World::new();
        let setup = world.setup_file("7");
        let package = inspect(&setup).expect("whole").expect("a setup file");
        assert!(File::options().write(true).open(&setup).is_err(), "nobody changes it now");
        // Downloaded once more under the same name while the window is open.
        fs::rename(&setup, setup.with_file_name("moved.exe")).expect("moved");
        fs::write(&setup, vec![1; 1_000_000]).expect("written");
        for (name, _) in package.files() {
            let original = fs::read(setup.with_file_name(name)).expect("readable");
            assert_eq!(contents(&package, name), original, "{name}");
        }
    }

    #[test]
    fn a_made_up_list_of_files_is_refused() {
        let world = World::new();
        let entry = |name: &str, size: u64, data: &[u8], claimed: u64| {
            let mut bytes = (name.len() as u16).to_le_bytes().to_vec();
            bytes.extend(name.as_bytes());
            bytes.extend(size.to_le_bytes());
            bytes.extend(claimed.to_le_bytes());
            bytes.extend(data);
            bytes
        };
        let body = |entries: &[Vec<u8>]| {
            let mut bytes = (entries.len() as u32).to_le_bytes().to_vec();
            bytes.extend(entries.iter().flatten());
            bytes
        };
        let packed = zstd::encode_all(&[0u8; 5000][..], 3).expect("packed");
        let good = |name: &str| entry(name, 5000, &packed, packed.len() as u64);
        let both = body(&[good(HELPERS[0]), good(HELPERS[1])]);
        let package = inspect(&around(&world, &both)).expect("whole").expect("a setup file");
        assert_eq!(contents(&package, HELPERS[1]), [0; 5000]);

        for bad in [
            body(&[good("..\\..\\evil.exe"), good(HELPERS[1])]),
            body(&[good("udm.exe"), good(HELPERS[1])]),
            body(&[good(HELPERS[0]), good(HELPERS[0])]),
            body(&[good(HELPERS[0])]),
            body(&[good(HELPERS[0]), entry(HELPERS[1], 1, &packed, u64::MAX)]),
            (u32::MAX).to_le_bytes().to_vec(),
        ] {
            assert_eq!(kind(&around(&world, &bad)), Some(ErrorKind::Corrupted));
        }
        let huge = body(&[good(HELPERS[0]), entry(HELPERS[1], u64::MAX, &packed, packed.len() as u64)]);
        assert_eq!(kind(&around(&world, &huge)), Some(ErrorKind::LimitExceeded));
        // A size that the data does not have, smaller and larger.
        for size in [4999, 5001] {
            let lying = body(&[good(HELPERS[0]), entry(HELPERS[1], size, &packed, packed.len() as u64)]);
            let package = inspect(&around(&world, &lying)).expect("whole").expect("a setup file");
            let result = package.write(HELPERS[1], &mut Vec::new(), &OpContext::detached(), |_| {});
            assert_eq!(result.expect_err("lying").kind(), ErrorKind::Corrupted);
        }
    }
}
