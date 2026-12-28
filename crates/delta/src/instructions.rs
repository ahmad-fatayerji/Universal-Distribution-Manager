//! The copy, insert and differ instructions of [`DeltaCodec::Rolling`]: writing
//! them, and carrying them out.
//!
//! A delta is a sequence of packets. Each one stands alone, so that the parts of
//! a large file can be made side by side, and is small enough to be unpacked in
//! one go. The exact encoding is documented in `docs/PATCH_FORMAT.md`.
//!
//! [`DeltaCodec::Rolling`]: udm_core::plan::DeltaCodec::Rolling

use std::io::{Read, Seek, SeekFrom, Write};

use udm_core::{Error, Result};

use crate::compress::{Effort, compress, decompress};
use crate::decode::wrong_length;
use crate::{read_failed, write_failed};

const COPY: u64 = 0;
const INSERT: u64 = 1;
/// New bytes given as differences to the old bytes after the last copy. Where a
/// program was rebuilt, most differences between two versions are addresses that
/// moved by the same amount, which makes these compress far better than the bytes.
const DIFFER: u64 = 2;

/// Unpacked size of a packet, at most.
const MAX_PACKET: usize = 4 << 20;
/// The sizes in front of a packet, and those at the start of its content.
const PACKET_HEADER: usize = 8;
const CONTENT_HEADER: usize = 8;
/// Control bytes of one instruction, at most: two varints.
const MAX_INSTRUCTION: usize = 20;

/// Collects the instructions for one part of a file.
pub(crate) struct DeltaWriter {
    effort: Effort,
    control: Vec<u8>,
    differences: Vec<u8>,
    inserted: Vec<u8>,
    /// Offset and length of a copy that may still grow.
    copy: (u64, u64),
    /// Where the last copy or differ instruction of this packet ended, if it has
    /// one. A new packet does not know about those before it.
    previous_end: Option<u64>,
    out: Vec<u8>,
}

impl DeltaWriter {
    pub fn new(effort: Effort) -> Self {
        Self {
            effort,
            control: Vec::new(),
            differences: Vec::new(),
            inserted: Vec::new(),
            copy: (0, 0),
            previous_end: None,
            out: Vec::new(),
        }
    }

    /// Appends `len` bytes of the old file at `offset`.
    pub fn copy(&mut self, offset: u64, len: u64) -> Result<()> {
        if self.copy.1 > 0 && self.copy.0 + self.copy.1 == offset {
            self.copy.1 += len;
            return Ok(());
        }
        self.flush_copy()?;
        self.copy = (offset, len);
        Ok(())
    }

    fn flush_copy(&mut self) -> Result<()> {
        let (offset, len) = std::mem::take(&mut self.copy);
        if len == 0 {
            return Ok(());
        }
        if self.room() == 0 {
            self.seal()?;
        }
        let step = offset as i64 - self.previous_end.unwrap_or(0) as i64;
        put_number(&mut self.control, len << 2 | COPY);
        put_number(&mut self.control, ((step << 1) ^ (step >> 63)) as u64);
        self.previous_end = Some(offset + len);
        Ok(())
    }

    /// Appends new bytes.
    pub fn insert(&mut self, mut bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.flush_copy()?;
        while !bytes.is_empty() {
            if self.room() == 0 {
                self.seal()?;
            }
            let (part, rest) = bytes.split_at(bytes.len().min(self.room()));
            put_number(&mut self.control, (part.len() as u64) << 2 | INSERT);
            self.inserted.extend_from_slice(part);
            bytes = rest;
        }
        Ok(())
    }

    /// Appends `new`, of which many bytes equal `old`, where `old` directly
    /// follows the last copied bytes in the old file. They are inserted if the
    /// instruction would need a new packet, or already is in another one.
    pub fn differ(&mut self, new: &[u8], old: &[u8]) -> Result<()> {
        self.flush_copy()?;
        let Some(end) = self.previous_end.filter(|_| new.len() <= self.room()) else {
            return self.insert(new);
        };
        put_number(&mut self.control, (new.len() as u64) << 2 | DIFFER);
        self.differences.extend(new.iter().zip(old).map(|(new, old)| new.wrapping_sub(*old)));
        self.previous_end = Some(end + new.len() as u64);
        Ok(())
    }

    /// Bytes that still fit into the packet along with their instruction.
    fn room(&self) -> usize {
        let used = CONTENT_HEADER + self.control.len() + self.differences.len() + self.inserted.len();
        MAX_PACKET.saturating_sub(used + MAX_INSTRUCTION)
    }

    fn seal(&mut self) -> Result<()> {
        if self.control.is_empty() {
            return Ok(());
        }
        let parts = [&self.control, &self.differences, &self.inserted];
        let mut content = Vec::with_capacity(CONTENT_HEADER + parts.iter().map(|p| p.len()).sum::<usize>());
        content.extend_from_slice(&(self.control.len() as u32).to_le_bytes());
        content.extend_from_slice(&(self.differences.len() as u32).to_le_bytes());
        parts.iter().for_each(|part| content.extend_from_slice(part));
        let packed = compress(&content, self.effort)?;
        let stored = packed.as_deref().unwrap_or(&content);
        self.out.extend_from_slice(&(content.len() as u32).to_le_bytes());
        self.out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        self.out.extend_from_slice(stored);
        self.control.clear();
        self.differences.clear();
        self.inserted.clear();
        self.previous_end = None;
        Ok(())
    }

    /// The finished packets. Those of consecutive parts of a file can simply be
    /// joined.
    pub fn finish(mut self) -> Result<Vec<u8>> {
        self.flush_copy()?;
        self.seal()?;
        Ok(self.out)
    }
}

/// Unsigned LEB128.
fn put_number(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn take_number(bytes: &mut &[u8]) -> Result<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let Some((&byte, rest)) = bytes.split_first() else { break };
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Ok(value);
        }
    }
    Err(damaged("an invalid number"))
}

fn damaged(what: &str) -> Error {
    Error::malformed(format!("a delta is damaged: it contains {what}"))
}

fn take_bytes<'a>(bytes: &mut &'a [u8], len: u64) -> Result<&'a [u8]> {
    let len = usize::try_from(len).map_err(|_| wrong_length())?;
    let (part, rest) = bytes.split_at_checked(len).ok_or_else(|| damaged("too few bytes"))?;
    *bytes = rest;
    Ok(part)
}

/// Carries out a delta. Every instruction produces at least one byte and
/// together they may not exceed `expected_len`, so a hostile delta ends in time
/// proportional to the file it claims to make. Memory is one packet, one buffer
/// and up to 8 MiB of the old file.
pub(crate) fn apply(
    source: &mut (impl Read + Seek),
    source_len: u64,
    mut delta: &[u8],
    expected_len: u64,
    out: &mut impl Write,
) -> Result<()> {
    let mut old = OldFile::new(source, source_len);
    let mut out = Output { out, buffer: Vec::with_capacity(OUTPUT_BUFFER), left: expected_len };
    while !delta.is_empty() {
        let header = take_bytes(&mut delta, PACKET_HEADER as u64)?;
        let (raw_len, stored_len) = lengths(header);
        if raw_len as usize > MAX_PACKET || stored_len > raw_len {
            return Err(damaged("a packet of impossible size"));
        }
        let stored = take_bytes(&mut delta, u64::from(stored_len))?;
        let unpacked;
        let content = if stored_len == raw_len {
            stored
        } else {
            unpacked = decompress(stored, raw_len as usize)?;
            &unpacked
        };
        carry_out(content, &mut old, &mut out)?;
    }
    out.flush()?;
    if out.left == 0 { Ok(()) } else { Err(wrong_length()) }
}

fn lengths(header: &[u8]) -> (u32, u32) {
    let number = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().expect("four bytes"));
    (number(0), number(4))
}

/// Runs the instructions of one packet.
fn carry_out(mut content: &[u8], old: &mut OldFile<impl Read + Seek>, out: &mut Output<impl Write>) -> Result<()> {
    let (control_len, differences_len) = lengths(take_bytes(&mut content, CONTENT_HEADER as u64)?);
    let mut control = take_bytes(&mut content, u64::from(control_len))?;
    let mut differences = take_bytes(&mut content, u64::from(differences_len))?;
    let mut inserted = content;
    if control.is_empty() {
        return Err(damaged("an empty packet"));
    }
    let mut previous_end = 0u64;
    while !control.is_empty() {
        let number = take_number(&mut control)?;
        let len = number >> 2;
        if len == 0 || len > out.left {
            return Err(wrong_length());
        }
        out.left -= len;
        match number & 3 {
            COPY => {
                let zigzag = take_number(&mut control)?;
                let step = (zigzag >> 1) as i64 ^ -((zigzag & 1) as i64);
                let offset = previous_end.checked_add_signed(step).ok_or_else(|| damaged("a copy from nowhere"))?;
                previous_end = old.range(offset, len)?;
                out.pieces(len, |at, part, buffer| old.append(offset + at, part, buffer))?;
            }
            INSERT => {
                let bytes = take_bytes(&mut inserted, len)?;
                out.pieces(len, |at, part, buffer| {
                    buffer.extend_from_slice(&bytes[at as usize..][..part]);
                    Ok(())
                })?;
            }
            DIFFER => {
                let bytes = take_bytes(&mut differences, len)?;
                let offset = previous_end;
                previous_end = old.range(offset, len)?;
                out.pieces(len, |at, part, buffer| {
                    let start = buffer.len();
                    old.append(offset + at, part, buffer)?;
                    let changes = &bytes[at as usize..][..part];
                    buffer[start..]
                        .iter_mut()
                        .zip(changes)
                        .for_each(|(byte, change)| *byte = byte.wrapping_add(*change));
                    Ok(())
                })?;
            }
            _ => return Err(damaged("an unknown instruction")),
        }
    }
    if differences.is_empty() && inserted.is_empty() { Ok(()) } else { Err(damaged("unused bytes")) }
}

const OUTPUT_BUFFER: usize = 256 << 10;

/// Gathers small pieces into large writes.
struct Output<'a, W> {
    out: &'a mut W,
    buffer: Vec<u8>,
    /// Bytes that may still be produced.
    left: u64,
}

impl<W: Write> Output<'_, W> {
    /// Splits `len` bytes into parts that fit the buffer. `append` is given the
    /// position within them, the size of the part, and the buffer to extend.
    fn pieces(&mut self, len: u64, mut append: impl FnMut(u64, usize, &mut Vec<u8>) -> Result<()>) -> Result<()> {
        let mut at = 0;
        while at < len {
            if self.buffer.len() == OUTPUT_BUFFER {
                self.flush()?;
            }
            let part = (len - at).min((OUTPUT_BUFFER - self.buffer.len()) as u64) as usize;
            append(at, part, &mut self.buffer)?;
            at += part as u64;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        self.out.write_all(&self.buffer).map_err(write_failed)?;
        self.buffer.clear();
        Ok(())
    }
}

const PAGE: usize = 16 << 10;
/// Together more than the part of the old file that one packet usually uses.
const PAGES: usize = 512;

/// The old file behind recently used pages of it, because most copies are short
/// and jump about in the same few megabytes.
struct OldFile<'a, F> {
    file: &'a mut F,
    len: u64,
    /// Of the file's cursor.
    position: u64,
    /// Number and content of the page in each place. A page has one place, so
    /// that neighbouring pages never push each other out.
    pages: Vec<(u64, Vec<u8>)>,
}

impl<'a, F: Read + Seek> OldFile<'a, F> {
    fn new(file: &'a mut F, len: u64) -> Self {
        let used = len.div_ceil(PAGE as u64).min(PAGES as u64) as usize;
        Self { file, len, position: 0, pages: vec![(u64::MAX, Vec::new()); used] }
    }

    /// The end of a range, if it lies inside the file.
    fn range(&self, offset: u64, len: u64) -> Result<u64> {
        offset
            .checked_add(len)
            .filter(|end| *end <= self.len)
            .ok_or_else(|| damaged("a copy from outside the old file"))
    }

    /// Appends a range that lies inside the file.
    fn append(&mut self, mut offset: u64, mut len: usize, into: &mut Vec<u8>) -> Result<()> {
        if len >= PAGE {
            let start = into.len();
            into.resize(start + len, 0);
            return self.read(offset, &mut into[start..]);
        }
        while len > 0 {
            let within = (offset % PAGE as u64) as usize;
            let part = len.min(PAGE - within);
            into.extend_from_slice(&self.page(offset / PAGE as u64)?[within..within + part]);
            offset += part as u64;
            len -= part;
        }
        Ok(())
    }

    fn page(&mut self, number: u64) -> Result<&[u8]> {
        let place = (number % self.pages.len() as u64) as usize;
        if self.pages[place].0 != number {
            // Not a valid page while it is being filled.
            let mut page = std::mem::replace(&mut self.pages[place], (u64::MAX, Vec::new())).1;
            let start = number * PAGE as u64;
            page.resize((self.len - start).min(PAGE as u64) as usize, 0);
            self.read(start, &mut page)?;
            self.pages[place] = (number, page);
        }
        Ok(&self.pages[place].1)
    }

    fn read(&mut self, offset: u64, into: &mut [u8]) -> Result<()> {
        if self.position != offset {
            self.file.seek(SeekFrom::Start(offset)).map_err(read_failed)?;
        }
        self.file.read_exact(into).map_err(read_failed)?;
        self.position = offset + into.len() as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use proptest::prelude::*;
    use udm_core::ErrorKind;
    use udm_core::plan::DeltaCodec;
    use udm_core::testkit::random_bytes;

    use super::*;
    use crate::decode;

    pub fn rebuilt(old: &[u8], delta: &[u8], len: usize) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let result = decode(DeltaCodec::Rolling, &mut Cursor::new(old), delta, len as u64, &mut out);
        assert!(out.len() <= len, "never more than expected");
        result.map(|()| out)
    }

    #[derive(Debug, Clone)]
    enum Step {
        Copy(usize, usize),
        Insert(usize),
        Differ(usize),
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            (0usize..90_000, 1usize..10_000).prop_map(|(offset, len)| Step::Copy(offset, len)),
            // Long copies and inserts cross the buffers.
            (0usize..1000, 60_000usize..98_000).prop_map(|(offset, len)| Step::Copy(offset, len)),
            (0usize..5000).prop_map(Step::Insert),
            (400_000usize..600_000).prop_map(Step::Insert),
            (1usize..300).prop_map(Step::Differ),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn any_instructions_round_trip(parts in prop::collection::vec(prop::collection::vec(step(), 0..20), 1..4)) {
            let old = random_bytes(1, 100_000);
            let new = random_bytes(2, 600_000);
            let (mut delta, mut expected) = (Vec::new(), Vec::new());
            for steps in parts {
                let mut writer = DeltaWriter::new(Effort::Fast);
                // Where a differ instruction may continue.
                let mut end = None;
                for step in steps {
                    match step {
                        Step::Copy(offset, len) => {
                            writer.copy(offset as u64, len as u64).unwrap();
                            expected.extend_from_slice(&old[offset..offset + len]);
                            end = Some(offset + len);
                        }
                        Step::Insert(len) => {
                            writer.insert(&new[..len]).unwrap();
                            expected.extend_from_slice(&new[..len]);
                        }
                        Step::Differ(len) => {
                            let Some(at) = end.filter(|end| end + len <= old.len()) else { continue };
                            writer.differ(&new[..len], &old[at..at + len]).unwrap();
                            expected.extend_from_slice(&new[..len]);
                            end = Some(at + len);
                        }
                    }
                }
                delta.extend(writer.finish().unwrap());
            }
            prop_assert!(rebuilt(&old, &delta, expected.len()).unwrap() == expected);
        }

        #[test]
        fn damaged_deltas_never_panic(at in any::<prop::sample::Index>(), bit in 0u8..8, cut in any::<prop::sample::Index>()) {
            let old = random_bytes(9, 20_000);
            let mut writer = DeltaWriter::new(Effort::Fast);
            for i in 0..100u64 {
                writer.copy((i * 7919) % 19_000, 500 + i).unwrap();
                writer.differ(&[i as u8; 20], &[0; 20]).unwrap();
                writer.insert(&[i as u8; 30]).unwrap();
            }
            let mut delta = writer.finish().unwrap();
            let len = (0..100).map(|i| 550 + i).sum();
            prop_assert!(rebuilt(&old, &delta[..cut.index(delta.len())], len).is_err());
            let i = at.index(delta.len());
            delta[i] ^= 1 << bit;
            if let Ok(out) = rebuilt(&old, &delta, len) {
                prop_assert_eq!(out.len(), len);
            }
        }
    }

    /// The new packet does not know where the copy in the last one ended.
    #[test]
    fn a_differ_after_an_insert_that_began_a_new_packet() {
        let old = random_bytes(5, 1000);
        let new = random_bytes(6, MAX_PACKET);
        for filled in MAX_PACKET - 80..=MAX_PACKET {
            let mut writer = DeltaWriter::new(Effort::Fast);
            writer.copy(100, 50).unwrap();
            writer.insert(&new[..filled]).unwrap();
            writer.differ(&new[..30], &old[150..180]).unwrap();
            writer.differ(&new[30..60], &old[180..210]).unwrap();
            let expected = [&old[100..150], &new[..filled], &new[..60]].concat();
            let delta = writer.finish().unwrap();
            assert!(rebuilt(&old, &delta, expected.len()).unwrap() == expected, "{filled}");
        }
    }

    /// More instructions than one packet holds, and a differ right at the seam.
    #[test]
    fn packets_are_split_before_they_grow_too_large() {
        let old = random_bytes(3, 1 << 20);
        let new = random_bytes(4, 9 << 20);
        let (mut writer, mut expected) = (DeltaWriter::new(Effort::Fast), Vec::new());
        for i in 0..200_000usize {
            let at = (i * 7919) % (old.len() - 100);
            writer.copy(at as u64, 40).unwrap();
            expected.extend_from_slice(&old[at..at + 40]);
            writer.differ(&new[i..i + 25], &old[at + 40..at + 65]).unwrap();
            expected.extend_from_slice(&new[i..i + 25]);
        }
        writer.insert(&new).unwrap();
        expected.extend_from_slice(&new);
        let delta = writer.finish().unwrap();
        assert!(rebuilt(&old, &delta, expected.len()).unwrap() == expected);
    }

    /// A packet holding arbitrary content, stored as it is.
    fn packet(control: &[u8], differences: &[u8], inserted: &[u8]) -> Vec<u8> {
        let mut content = (control.len() as u32).to_le_bytes().to_vec();
        content.extend((differences.len() as u32).to_le_bytes());
        content.extend([control, differences, inserted].concat());
        let len = (content.len() as u32).to_le_bytes();
        [&len[..], &len, &content].concat()
    }

    fn instruction(kind: u64, len: u64) -> Vec<u8> {
        let mut out = Vec::new();
        put_number(&mut out, len << 2 | kind);
        out
    }

    #[test]
    fn hostile_instructions_are_refused() {
        let old = b"0123456789";
        let copy = |len, zigzag: u8| [instruction(COPY, len), vec![zigzag]].concat();
        let whole = packet(&copy(10, 0), b"", b"");
        assert_eq!(rebuilt(old, &whole, 10).unwrap(), old);
        let mut torn = whole.clone();
        torn[0] = 0xff;
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("copy past the end", packet(&copy(8, 6), b"", b"")),
            ("copy before the start", packet(&copy(1, 1), b"", b"")),
            ("copy far outside", packet(&[instruction(COPY, 1), vec![0xff; 9], vec![1]].concat(), b"", b"")),
            (
                "differ past the end",
                packet(&[copy(8, 0), instruction(DIFFER, 2), instruction(DIFFER, 1)].concat(), b"abc", b""),
            ),
            ("zero length", packet(&instruction(INSERT, 0), b"", b"")),
            ("more than expected", packet(&[copy(5, 0), copy(5, 0), copy(5, 0)].concat(), b"", b"")),
            ("less than expected", packet(&copy(5, 0), b"", b"")),
            ("enormous length", packet(&instruction(INSERT, u64::MAX >> 2), b"", b"a")),
            ("unknown instruction", packet(&instruction(3, 1), b"", b"")),
            ("endless number", packet(&[0xff; 11], b"", b"")),
            ("too few bytes", packet(&instruction(INSERT, 10), b"", b"a")),
            ("too few differences", packet(&instruction(DIFFER, 10), b"a", b"")),
            ("unused bytes", packet(&copy(10, 0), b"", b"x")),
            ("unused differences", packet(&copy(10, 0), b"x", b"")),
            ("no instructions", [whole.clone(), packet(b"", b"", b"")].concat()),
            ("trailing bytes", [whole.clone(), vec![0]].concat()),
            ("too large a packet", torn),
            ("shorter than its header", vec![4, 0, 0, 0, 4, 0, 0, 0, 1, 2, 3, 4]),
            ("nothing at all", Vec::new()),
        ];
        for (name, delta) in cases {
            assert_eq!(rebuilt(old, &delta, 10).map_err(|e| e.kind()), Err(ErrorKind::Malformed), "{name}");
        }
        assert_eq!(rebuilt(old, &[], 0).unwrap(), b"");
    }

    /// Consecutive small copies must not cost a read of the file each.
    /// Counts how often and how much is read.
    struct Counting(Cursor<Vec<u8>>, usize, usize);

    impl Read for Counting {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            let read = self.0.read(into)?;
            (self.1, self.2) = (self.1 + 1, self.2 + read);
            Ok(read)
        }
    }

    impl Seek for Counting {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(to)
        }
    }

    /// Reads and bytes read for a delta of copies from `offsets`.
    fn reads(old_len: usize, offsets: impl Iterator<Item = usize>) -> (usize, usize) {
        let old = random_bytes(5, old_len);
        let (mut writer, mut expected) = (DeltaWriter::new(Effort::Fast), Vec::new());
        for at in offsets {
            writer.copy(at as u64, 90).unwrap();
            writer.insert(b"0123456789").unwrap();
            expected.extend_from_slice(&old[at..at + 90]);
            expected.extend_from_slice(b"0123456789");
        }
        let delta = writer.finish().unwrap();
        let mut file = Counting(Cursor::new(old), 0, 0);
        let mut out = Vec::new();
        decode(DeltaCodec::Rolling, &mut file, &delta, expected.len() as u64, &mut out).unwrap();
        assert!(out == expected);
        (file.1, file.2)
    }

    #[test]
    fn small_copies_share_reads() {
        let len = 4 << 20;
        let (count, bytes) = reads(len, (0..len - 100).step_by(100));
        assert!(count <= len / PAGE && bytes <= len, "{count} reads of {bytes} bytes");
        // Programs are full of copies that jump about within a few megabytes.
        let (count, bytes) = reads(20 << 20, (0..40_000).map(|i| (10 << 20) + i * 7919 * 97 % (3 << 20)));
        assert!(count <= (4 << 20) / PAGE && bytes <= 4 << 20, "{count} reads of {bytes} bytes");
    }
}
