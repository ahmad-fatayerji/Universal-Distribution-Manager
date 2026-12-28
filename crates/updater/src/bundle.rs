//! The application bundle: the files of one release in a single zstd stream.
//!
//! `"UDMBUNDL" | u16 version | u32 count | (u16 path length, path, u64 size,
//! bytes)*`, all little endian.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;

use udm_core::{Error, ErrorKind, RelPath, Result};

const MAGIC: &[u8; 8] = b"UDMBUNDL";
const VERSION: u16 = 1;
const MAX_FILES: u32 = 4096;
const MAX_UNPACKED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const LEVEL: i32 = 19;

fn read_array<const N: usize>(reader: &mut impl Read) -> Result<[u8; N]> {
    let mut out = [0; N];
    reader.read_exact(&mut out).map_err(damaged)?;
    Ok(out)
}

fn damaged(error: io::Error) -> Error {
    Error::malformed(format!("the update package is damaged: {error}"))
}

/// Packs every file below `folder` into `output`. Returns the file count.
pub fn pack(folder: &Path, output: &Path) -> Result<u32> {
    let mut files = Vec::new();
    collect(folder, "", &mut files)?;
    files.sort();
    let count = u32::try_from(files.len()).ok().filter(|c| (1..=MAX_FILES).contains(c));
    let count = count.ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "a bundle needs 1 to 4096 files"))?;

    let target = File::create(output).map_err(Error::io("could not create", output))?;
    let write = |e| Error::io("could not write", output)(e);
    let mut encoder = zstd::Encoder::new(BufWriter::new(target), LEVEL).map_err(write)?;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
    encoder.multithread(threads).map_err(write)?;
    encoder.write_all(MAGIC).and_then(|()| encoder.write_all(&VERSION.to_le_bytes())).map_err(write)?;
    encoder.write_all(&count.to_le_bytes()).map_err(write)?;
    for path in files {
        let native = path.to_native(folder);
        let source = File::open(&native).map_err(Error::io("could not open", &native))?;
        let size = source.metadata().map_err(Error::io("could not inspect", &native))?.len();
        let name = path.as_str().as_bytes();
        let length = (name.len() as u16).to_le_bytes();
        encoder
            .write_all(&length)
            .and_then(|()| encoder.write_all(name))
            .and_then(|()| encoder.write_all(&size.to_le_bytes()))
            .map_err(write)?;
        if io::copy(&mut source.take(size), &mut encoder).map_err(write)? != size {
            return Err(Error::new(ErrorKind::SourceChanged, format!("{path} changed while it was packed")));
        }
    }
    let target = encoder.finish().map_err(write)?.into_inner().map_err(|e| write(e.into_error()))?;
    target.sync_all().map_err(write)?;
    Ok(count)
}

fn collect(dir: &Path, prefix: &str, files: &mut Vec<RelPath>) -> Result<()> {
    for entry in fs::read_dir(dir).map_err(Error::io("could not list", dir))? {
        let entry = entry.map_err(Error::io("could not list", dir))?;
        let path = RelPath::parse(&format!("{prefix}{}", entry.file_name().to_string_lossy()))?;
        let kind = entry.file_type().map_err(Error::io("could not inspect", entry.path()))?;
        if kind.is_dir() {
            collect(&entry.path(), &format!("{path}/"), files)?;
        } else if kind.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

/// Extracts a bundle into an empty or new folder, flushing every file, and
/// returns the paths. Paths cannot leave the folder, and counts and sizes are
/// bounded. `check` is called once per block so that callers can cancel.
pub fn unpack(source: impl Read, folder: &Path, check: impl Fn() -> Result<()>) -> Result<Vec<RelPath>> {
    let mut reader = zstd::Decoder::new(source).map_err(damaged)?;
    if read_array::<8>(&mut reader)? != *MAGIC {
        return Err(Error::malformed("this is not an update package"));
    }
    if u16::from_le_bytes(read_array(&mut reader)?) != VERSION {
        return Err(Error::new(ErrorKind::Unsupported, "this update package needs a newer updater"));
    }
    let count = u32::from_le_bytes(read_array(&mut reader)?);
    if count == 0 || count > MAX_FILES {
        return Err(Error::new(ErrorKind::LimitExceeded, "the update package holds an unreasonable number of files"));
    }
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    let mut total = 0u64;
    let mut buffer = vec![0u8; 256 * 1024];
    for _ in 0..count {
        let mut name = vec![0; usize::from(u16::from_le_bytes(read_array(&mut reader)?))];
        reader.read_exact(&mut name).map_err(damaged)?;
        let name = String::from_utf8(name).map_err(|_| Error::malformed("a file name in the package is not text"))?;
        let path = RelPath::parse(&name)?;
        if !seen.insert(path.collision_key()) {
            return Err(Error::malformed("the update package names a file twice"));
        }
        let mut left = u64::from_le_bytes(read_array(&mut reader)?);
        total = total.saturating_add(left);
        if total > MAX_UNPACKED_BYTES {
            return Err(Error::new(ErrorKind::LimitExceeded, "the update package is too large"));
        }
        let native = path.to_native(folder);
        if let Some(parent) = native.parent() {
            fs::create_dir_all(parent).map_err(Error::io("could not create", parent))?;
        }
        let mut file = File::create_new(&native).map_err(Error::io("could not create", &native))?;
        while left > 0 {
            check()?;
            let want = buffer.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            reader.read_exact(&mut buffer[..want]).map_err(damaged)?;
            file.write_all(&buffer[..want]).map_err(Error::io("could not write", &native))?;
            left -= want as u64;
        }
        file.sync_all().map_err(Error::io("could not save", &native))?;
        paths.push(path);
    }
    if reader.read(&mut buffer[..1]).map_err(damaged)? != 0 {
        return Err(Error::malformed("the update package has unexpected extra data"));
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::{Tree, random_bytes};

    use super::*;

    fn raw(entries: &[(&str, u64, &[u8])], count: u32) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        for (name, size, data) in entries {
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(data);
        }
        zstd::encode_all(&out[..], 1).unwrap()
    }

    fn extract(bytes: &[u8]) -> Result<Vec<RelPath>> {
        let dir = tempfile::tempdir().unwrap();
        unpack(bytes, &dir.path().join("out"), || Ok(()))
    }

    #[test]
    fn round_trips() {
        let tree = Tree::new().file("udm.exe", random_bytes(1, 700_000)).file("res/a.txt", "hi").file("empty", "");
        let source = tree.materialize();
        let work = tempfile::tempdir().unwrap();
        let bundle = work.path().join("b");
        assert_eq!(pack(source.path(), &bundle).unwrap(), 3);
        let out = work.path().join("out");
        unpack(File::open(&bundle).unwrap(), &out, || Ok(())).unwrap();
        assert_eq!(Tree::read_from(&out), tree);
    }

    #[test]
    fn refuses_hostile_packages() {
        let kind = |bytes: Vec<u8>| extract(&bytes).unwrap_err().kind();
        assert_eq!(kind(raw(&[("../evil", 1, b"x")], 1)), ErrorKind::UnsafePath);
        assert_eq!(kind(raw(&[("C:\\evil", 1, b"x")], 1)), ErrorKind::UnsafePath);
        assert_eq!(kind(raw(&[("a", 1, b"x"), ("A", 1, b"x")], 2)), ErrorKind::Malformed);
        assert_eq!(kind(raw(&[("a", u64::MAX, b"x")], 1)), ErrorKind::LimitExceeded);
        assert_eq!(kind(raw(&[("a", 100, b"x")], 1)), ErrorKind::Malformed);
        assert_eq!(kind(raw(&[("a", 1, b"xtra")], 1)), ErrorKind::Malformed);
        assert_eq!(kind(raw(&[], u32::MAX)), ErrorKind::LimitExceeded);
        assert_eq!(kind(b"not zstd at all".to_vec()), ErrorKind::Malformed);
    }
}
