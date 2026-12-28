//! Writing a large file from start to end without the file cache.
//!
//! The file is flushed to the device before it is used, so the cache could only
//! delay the writes, and flushing it takes twice as long as writing directly.

use std::fs::{File, OpenOptions};
use std::io::{self, Seek, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

/// `FILE_FLAG_NO_BUFFERING`: positions, lengths and addresses of all writes must
/// be multiples of the sector size.
const NO_BUFFERING: u32 = 0x2000_0000;
/// A multiple of the sector size of every usual drive.
const SECTOR: usize = 4096;
const PIECE: usize = 2 << 20;

pub(crate) struct DirectFile {
    file: File,
    /// Holds an aligned piece that starts at `start`.
    memory: Vec<u8>,
    start: usize,
    filled: usize,
    /// Bytes in the file, always whole sectors until the end.
    written: u64,
    /// The first sector, which is written again at the end.
    head: Vec<u8>,
}

impl DirectFile {
    /// Creates a file that must not exist yet.
    pub fn create(path: &Path) -> io::Result<Self> {
        let mut memory = vec![0; PIECE + SECTOR];
        let address = memory.as_ptr().addr();
        let start = address.next_multiple_of(SECTOR) - address;
        let mut file = OpenOptions::new().write(true).create_new(true).custom_flags(NO_BUFFERING).open(path)?;
        // Drives with larger sectors and some network shares refuse; an ordinary
        // file accepts the same writes.
        if file.write_all(&memory[start..start + SECTOR]).is_err() {
            file = OpenOptions::new().write(true).open(path)?;
        }
        file.rewind()?;
        // Capacity and address stay as they are from here on.
        memory.truncate(start + PIECE);
        Ok(Self { file, memory, start, filled: 0, written: 0, head: Vec::new() })
    }

    pub fn append(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let (now, later) = bytes.split_at(bytes.len().min(PIECE - self.filled));
            self.memory[self.start + self.filled..][..now.len()].copy_from_slice(now);
            self.filled += now.len();
            bytes = later;
            if self.filled == PIECE {
                self.write_piece()?;
            }
        }
        Ok(())
    }

    /// Writes what is gathered, filled up to whole sectors.
    fn write_piece(&mut self) -> io::Result<()> {
        let len = self.filled.next_multiple_of(SECTOR);
        let piece = &mut self.memory[self.start..][..len];
        piece[self.filled..].fill(0);
        if self.written == 0 {
            self.head = piece[..SECTOR].to_vec();
        }
        self.file.write_all(piece)?;
        self.written += self.filled as u64;
        self.filled = 0;
        Ok(())
    }

    /// Replaces the first bytes of the file by `start`, cuts it to what was
    /// appended, and returns it. It is not yet on the device.
    pub fn finish(mut self, start: &[u8]) -> io::Result<File> {
        debug_assert!(start.len() <= SECTOR && start.len() as u64 <= self.written + self.filled as u64);
        if self.written == 0 {
            self.memory[self.start..][..start.len()].copy_from_slice(start);
            self.write_piece()?;
        } else {
            if self.filled > 0 {
                self.write_piece()?;
            }
            let sector = &mut self.memory[self.start..][..SECTOR];
            sector.copy_from_slice(&self.head);
            sector[..start.len()].copy_from_slice(start);
            self.file.rewind()?;
            self.file.write_all(sector)?;
        }
        self.file.set_len(self.written)?;
        Ok(self.file)
    }
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::random_bytes;

    use super::*;

    #[test]
    fn any_length_is_written_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let data = random_bytes(1, 2 * PIECE + 3 * SECTOR + 77);
        let ends = [104, SECTOR - 1, SECTOR, SECTOR + 1, PIECE - 1, PIECE, PIECE + 1, 2 * PIECE, data.len()];
        for (n, end) in ends.into_iter().enumerate() {
            let path = dir.path().join(n.to_string());
            let mut file = DirectFile::create(&path).unwrap();
            for part in data[..end].chunks(700_001) {
                file.append(part).unwrap();
            }
            drop(file.finish(b"beginning").unwrap());
            let found = std::fs::read(&path).unwrap();
            assert!(found[..9] == *b"beginning" && found[9..] == data[9..end], "{end}");
            assert!(DirectFile::create(&path).is_err(), "never over an existing file");
        }
    }
}
