//! Finding the content of an old file in a part of a new one, and writing down
//! what was found as instructions.

use std::ops::Range;
use std::sync::atomic::{AtomicU32, Ordering};

use rayon::prelude::*;
use udm_core::Result;

use crate::instructions::DeltaWriter;
use crate::signature::{BlockSignature, FileSignature, Roller, rolling_sum, strong_of, weak_of};

// --- With the old bytes at hand -------------------------------------------

/// Shortest match looked up anywhere in the old bytes.
const ANCHOR: usize = 16;
/// Every such position of the old bytes is indexed. A run of
/// `ANCHOR + STRIDE - 1` equal bytes is therefore always found.
const STRIDE: usize = 16;
/// Shortest match that is taken from further than `NEAR` off the line. A shorter
/// one saves next to nothing, costs the recipient a jump in the old file, and
/// leads away from better matches.
const FAR_ANCHOR: usize = 32;
const NEAR: u64 = 2 << 20;
/// Shortest match that continues where the previous one would have.
const RESUME: usize = 8;
/// Longest changed stretch between two matches in line that is written as
/// differences. In longer ones, old and new bytes have little in common.
const MAX_DIFFER: usize = 256;

/// Old bytes from here on are indexed on all cores.
const PARALLEL_FROM: usize = 8 << 20;
const EMPTY: u32 = u32::MAX;

/// Where the anchors of some old bytes are, by their content. Can be made again
/// for other bytes without new memory.
#[derive(Default)]
pub(crate) struct AnchorTable(Vec<AtomicU32>);

impl AnchorTable {
    /// Size in memory for `len` bytes.
    pub fn bytes_for(len: u64) -> u64 {
        ((len / STRIDE as u64).max(256).next_power_of_two()) * size_of::<AtomicU32>() as u64
    }

    /// Forgets everything and indexes `bytes`, which must be less than 4 GiB.
    /// The earliest of equal positions stays, which allows the longest matches.
    pub fn index(&mut self, bytes: &[u8]) {
        let slots = (Self::bytes_for(bytes.len() as u64) / size_of::<AtomicU32>() as u64) as usize;
        self.0.clear();
        self.0.resize_with(slots, || AtomicU32::new(EMPTY));
        let bits = slots.ilog2();
        let anchors = (bytes.len() + 1).saturating_sub(ANCHOR).div_ceil(STRIDE);
        if bytes.len() < PARALLEL_FROM {
            for at in (0..anchors).rev().map(|n| n * STRIDE) {
                *self.0[slot(bytes, at, bits)].get_mut() = at as u32;
            }
        } else {
            (0..anchors).into_par_iter().with_min_len(1 << 14).map(|n| n * STRIDE).for_each(|at| {
                self.0[slot(bytes, at, bits)].fetch_min(at as u32, Ordering::Relaxed);
            });
        }
    }

    #[inline]
    fn get(&self, slot: usize) -> Option<usize> {
        let at = self.0[slot].load(Ordering::Relaxed);
        (at != EMPTY).then_some(at as usize)
    }
}

/// Up to two ranges of the old file, back to back in memory.
pub(crate) struct OldBytes<'a> {
    pub bytes: &'a [u8],
    /// Of `bytes`.
    pub table: &'a AnchorTable,
    /// Where in the file the first and the second range start.
    pub offsets: [u64; 2],
    /// Where the second range starts in `bytes`; its length if there is none.
    pub seam: usize,
    /// Where in `bytes` the new bytes would continue if nothing had changed.
    pub expected: usize,
}

impl OldBytes<'_> {
    fn copy(&self, at: usize, len: usize, writer: &mut DeltaWriter) -> Result<()> {
        let first = self.seam.saturating_sub(at).min(len);
        if first > 0 {
            writer.copy(self.offsets[0] + at as u64, first as u64)?;
        }
        if first < len {
            writer.copy(self.offsets[1] + (at + first - self.seam) as u64, (len - first) as u64)?;
        }
        Ok(())
    }
}

/// Writes the instructions that make `new`, byte for byte as many copies as can
/// be found quickly. Returns how many bytes come from the old file.
pub(crate) fn match_bytes(old: &OldBytes, new: &[u8], writer: &mut DeltaWriter) -> Result<u64> {
    let bytes = old.bytes;
    if bytes.len() < ANCHOR {
        writer.insert(new)?;
        return Ok(0);
    }
    let bits = old.table.0.len().ilog2();

    // Everything before `done` is written.
    let (mut at, mut done, mut matched) = (0usize, 0usize, 0u64);
    // Position in the old bytes minus position in the new ones.
    let mut line = old.expected as i64;
    // Where the last copy ended in the old bytes.
    let mut previous_end = None;
    let mut misses = 0usize;
    while at + ANCHOR <= new.len() {
        let Some((from, len)) = find(bytes, new, at, line, old.table, bits) else {
            // New content is crossed ever faster. Odd steps meet every
            // alignment, and a match found late is extended backwards.
            at += 1 + 2 * (misses >> 9);
            misses += 1;
            continue;
        };
        misses = 0;
        let back = common_end(&bytes[..from], &new[done..at]);
        let (from, start, len) = (from - back, at - back, len + back);
        let changed = &new[done..start];
        match previous_end {
            Some(end)
                if from == end + changed.len()
                    && (1..=MAX_DIFFER).contains(&changed.len())
                    && !(end..from).contains(&old.seam) =>
            {
                writer.differ(changed, &bytes[end..from])?;
            }
            _ => writer.insert(changed)?,
        }
        old.copy(from, len, writer)?;
        previous_end = Some(from + len);
        line = from as i64 - start as i64;
        done = start + len;
        at = done;
        matched += len as u64;
    }
    writer.insert(&new[done..])?;
    Ok(matched)
}

/// A match for `new[at..]`: in line with the previous one, or found by content.
#[inline]
fn find(bytes: &[u8], new: &[u8], at: usize, line: i64, table: &AnchorTable, bits: u32) -> Option<(usize, usize)> {
    if let Ok(from) = usize::try_from(at as i64 + line)
        && from + RESUME <= bytes.len()
        && word(bytes, from) == word(new, at)
    {
        return Some((from, common_start(&bytes[from..], &new[at..])));
    }
    let from = table.get(slot(new, at, bits))?;
    let len = common_start(&bytes[from..], &new[at..]);
    let near = (from as i64 - (at as i64 + line)).unsigned_abs() <= NEAR;
    (len >= if near { ANCHOR } else { FAR_ANCHOR }).then_some((from, len))
}

#[inline]
fn word(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight bytes"))
}

/// Table slot for the `ANCHOR` bytes at `at`.
#[inline]
fn slot(bytes: &[u8], at: usize, bits: u32) -> usize {
    let mixed = (word(bytes, at) ^ 0x9e37_79b9_7f4a_7c15).wrapping_mul(0xff51_afd7_ed55_8ccd)
        ^ word(bytes, at + 8).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    ((mixed ^ (mixed >> 32)).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - bits)) as usize
}

/// How many bytes two slices have in common at their start.
#[inline]
fn common_start(a: &[u8], b: &[u8]) -> usize {
    let len = a.len().min(b.len());
    let mut at = 0;
    while at + 8 <= len {
        let different = word(a, at) ^ word(b, at);
        if different != 0 {
            return at + (different.trailing_zeros() / 8) as usize;
        }
        at += 8;
    }
    at + a[at..len].iter().zip(&b[at..len]).take_while(|(a, b)| a == b).count()
}

/// How many bytes two slices have in common at their end.
#[inline]
fn common_end(a: &[u8], b: &[u8]) -> usize {
    a.iter().rev().zip(b.iter().rev()).take_while(|(a, b)| a == b).count()
}

// --- With signatures only ---------------------------------------------------

/// The blocks of an old file, arranged for lookup at every byte of a new one.
pub(crate) struct BlockTable<'a> {
    signature: &'a FileSignature,
    /// `(weak, strong, block)` sorted, the first block of each content only.
    entries: Vec<(u32, [u8; 16], u32)>,
    /// One bit per value of the leading bits of a weak checksum, so that most
    /// positions are rejected without a search.
    filter: Vec<u64>,
    filter_shift: u32,
}

impl<'a> BlockTable<'a> {
    pub fn new(signature: &'a FileSignature) -> Self {
        let block_size = u64::from(signature.block_size());
        // A short last block cannot be found by the sliding window.
        let full = (signature.size() / block_size) as usize;
        let mut entries: Vec<_> =
            signature.blocks()[..full].iter().enumerate().map(|(i, b)| (b.weak, b.strong, i as u32)).collect();
        entries.par_sort_unstable();
        entries.dedup_by_key(|e| (e.0, e.1));
        let bits = (entries.len() * 64).next_power_of_two().ilog2().clamp(12, 26);
        let filter_shift = 32 - bits;
        let mut filter = vec![0u64; 1 << (bits - 6)];
        for &(weak, ..) in &entries {
            let at = weak >> filter_shift;
            filter[(at / 64) as usize] |= 1 << (at % 64);
        }
        Self { signature, entries, filter, filter_shift }
    }

    #[inline]
    fn may_contain(&self, weak: u32) -> bool {
        let at = weak >> self.filter_shift;
        self.filter[(at / 64) as usize] & (1 << (at % 64)) != 0
    }

    /// The block with this content, preferring `expected` so that runs stay
    /// whole where the old file repeats itself.
    fn find(&self, weak: u32, window: &[u8], expected: u32) -> Lookup {
        let from = self.entries.partition_point(|e| e.0 < weak);
        if self.entries.get(from).is_none_or(|e| e.0 != weak) {
            return Lookup::Absent;
        }
        let strong = strong_of(window);
        let wanted = BlockSignature { weak, strong };
        let full = self.signature.size() / u64::from(self.signature.block_size());
        if u64::from(expected) < full && self.signature.blocks()[expected as usize] == wanted {
            return Lookup::Found(expected);
        }
        match self.entries.binary_search_by(|e| (e.0, e.1).cmp(&(weak, strong))) {
            Ok(at) => Lookup::Found(self.entries[at].2),
            Err(_) => Lookup::Collision,
        }
    }
}

enum Lookup {
    Found(u32),
    /// No block has this weak checksum, which cost no hashing.
    Absent,
    /// The window was hashed and no block has its content.
    Collision,
}

/// Writes the instructions that make `new[wanted]`. The bytes around it, up to
/// one less than a block on either side, only help to recognise the blocks that
/// reach into it. `at_end` says that `new` ends where the file does. Returns how
/// many bytes come from the old file.
pub(crate) fn match_blocks(
    table: &BlockTable,
    new: &[u8],
    wanted: Range<usize>,
    at_end: bool,
    writer: &mut DeltaWriter,
) -> Result<u64> {
    let signature = table.signature;
    let block = signature.block_size() as usize;
    let roller = Roller::new(block);
    // Bounds the hashing spent on checksums that keep colliding.
    let mut collisions = wanted.len() / block * 8 + 64;
    let (mut at, mut done, mut matched) = (0, wanted.start, 0u64);
    let (mut sum, mut expected) = (None, 0);
    while at < wanted.end && at + block <= new.len() {
        let window = &new[at..at + block];
        let current = sum.unwrap_or_else(|| rolling_sum(window));
        let weak = weak_of(current);
        if table.may_contain(weak) {
            match table.find(weak, window, expected) {
                Lookup::Found(index) => {
                    let (from, to) = (at.max(done), (at + block).min(wanted.end));
                    if from < to {
                        writer.insert(&new[done..from])?;
                        writer.copy(u64::from(index) * block as u64 + (from - at) as u64, (to - from) as u64)?;
                        matched += (to - from) as u64;
                        done = to;
                    }
                    expected = index + 1;
                    at += block;
                    sum = None;
                    continue;
                }
                Lookup::Absent => {}
                Lookup::Collision => {
                    collisions -= 1;
                    if collisions == 0 {
                        break;
                    }
                }
            }
        }
        sum = new.get(at + block).map(|&entering| roller.roll(current, new[at], entering));
        at += 1;
    }
    // The short last block of the old file can still end the new one.
    let tail = (signature.size() % block as u64) as usize;
    if at_end
        && tail > 0
        && let Some(from) = new.len().checked_sub(tail).map(|start| start.max(done))
        && from < wanted.end
        && signature.blocks().last().is_some_and(|b| b.strong == strong_of(&new[new.len() - tail..]))
    {
        let len = (wanted.end - from) as u64;
        writer.insert(&new[done..from])?;
        writer.copy(signature.size() - (new.len() - from) as u64, len)?;
        matched += len;
        done = wanted.end;
    }
    writer.insert(&new[done..wanted.end])?;
    Ok(matched)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use proptest::prelude::*;
    use udm_core::OpContext;
    use udm_core::plan::DeltaCodec;
    use udm_core::testkit::random_bytes;

    use super::*;
    use crate::{Effort, decode};

    fn rebuilt(old: &[u8], delta: &[u8], len: usize) -> Vec<u8> {
        let mut out = Vec::new();
        decode(DeltaCodec::Rolling, &mut Cursor::new(old), delta, len as u64, &mut out).unwrap();
        out
    }

    /// Size of the delta against the bytes, after checking what it makes.
    fn by_bytes(old: &[u8], new: &[u8]) -> usize {
        let mut sizes = Vec::new();
        // As one range, and as two with an unrelated stretch missing between.
        for (cut, hole) in [(old.len(), 0), (old.len() / 3, old.len() / 5)] {
            let bytes = [&old[..cut], &old[cut + hole..]].concat();
            let offsets = [0, (cut + hole) as u64];
            let mut writer = DeltaWriter::new(Effort::Balanced);
            let mut table = AnchorTable::default();
            table.index(&bytes);
            let known = OldBytes { bytes: &bytes, table: &table, offsets, seam: cut, expected: 0 };
            match_bytes(&known, new, &mut writer).unwrap();
            let delta = writer.finish().unwrap();
            assert!(rebuilt(old, &delta, new.len()) == new);
            sizes.push(delta.len());
        }
        sizes[0]
    }

    /// The same against a signature, in parts of `part` bytes.
    fn by_blocks(old: &[u8], new: &[u8], part: usize) -> usize {
        let signature = FileSignature::compute(old, old.len() as u64, &OpContext::detached()).unwrap();
        let table = BlockTable::new(&signature);
        let around = signature.block_size() as usize - 1;
        let mut delta = Vec::new();
        for start in (0..new.len()).step_by(part) {
            let end = (start + part).min(new.len());
            let (from, to) = (start.saturating_sub(around), (end + around).min(new.len()));
            let mut writer = DeltaWriter::new(Effort::Balanced);
            let wanted = start - from..end - from;
            match_blocks(&table, &new[from..to], wanted, to == new.len(), &mut writer).unwrap();
            delta.extend(writer.finish().unwrap());
        }
        assert!(rebuilt(old, &delta, new.len()) == new);
        delta.len()
    }

    #[test]
    fn large_tables_are_the_same_as_small_ones() {
        // Full of repetitions, so that threads compete for the same slots.
        let bytes = random_bytes(1, 700_000).repeat(PARALLEL_FROM / 700_000 + 1);
        let mut table = AnchorTable::default();
        table.index(&bytes);
        let mut expected = vec![EMPTY; table.0.len()];
        for at in (0..=bytes.len() - ANCHOR).step_by(STRIDE) {
            let found = &mut expected[slot(&bytes, at, table.0.len().ilog2())];
            *found = (*found).min(at as u32);
        }
        assert!(table.0.iter_mut().map(|t| *t.get_mut()).eq(expected));
        assert_eq!(AnchorTable::bytes_for(bytes.len() as u64), table.0.len() as u64 * 4);
    }

    #[test]
    fn finds_shifted_and_moved_content() {
        let old = random_bytes(1, 3_000_001);
        let mut new = old.clone();
        new.splice(1_000..1_000, *b"inserted");
        let moved: Vec<u8> = [&old[1_500_000..], &old[..1_500_000]].concat();
        assert!(by_bytes(&old, &old) < 100);
        assert!(by_bytes(&old, &new) < 120);
        assert!(by_bytes(&old, &moved) < 120);
        for part in [new.len(), 300_000] {
            assert!(by_blocks(&old, &old, part) < 400, "the short last block is found too");
            assert!(by_blocks(&old, &new, part) < 5_000);
            assert!(by_blocks(&old, &moved, part) < 9_000);
        }
        for (old, new) in [(&old[..], &[][..]), (&[], &old), (b"short", b"short and longer"), (&old, b"tiny")] {
            by_bytes(old, new);
            by_blocks(old, new, 1000);
        }
    }

    #[test]
    fn resynchronises_after_every_one_of_many_edits() {
        let old = random_bytes(4, 8 << 20);
        let mut new = old.clone();
        for i in (0..40).rev() {
            new.splice(i * 200_000..i * 200_000, random_bytes(i as u64, 100));
        }
        assert!(by_bytes(&old, &new) < 40 * 120);
        // One block of 4 KiB at most is lost around each edit.
        assert!(by_blocks(&old, &new, 1 << 20) < 40 * 4_600);
    }

    /// Addresses that all moved by the same amount, as after a rebuild.
    #[test]
    fn regular_changes_cost_almost_nothing() {
        let old = random_bytes(5, 1 << 20);
        let mut new = old.clone();
        for at in (0..new.len() - 4).step_by(40) {
            let address = u32::from_le_bytes(new[at..at + 4].try_into().unwrap());
            new[at..at + 4].copy_from_slice(&address.wrapping_add(0x1230).to_le_bytes());
        }
        let size = by_bytes(&old, &new);
        assert!(size < 26_000, "less than a byte per change: {size}");
    }

    #[test]
    fn repetitive_content_stays_small() {
        let old = vec![0u8; 4 << 20];
        let mut new = old.clone();
        new.extend_from_slice(&[1; 100]);
        assert!(by_bytes(&old, &new) < 200);
        assert!(by_blocks(&old, &new, 1 << 20) < 1_000);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]

        #[test]
        fn round_trips_edits(
            seed in 0u64..1000,
            edits in prop::collection::vec((0usize..60_000, 0usize..3000, 0usize..3000, any::<bool>()), 0..6),
            part in 1usize..70_000,
        ) {
            let old = random_bytes(seed, 60_000);
            let mut new = old.clone();
            for (at, remove, add, similar) in edits {
                let at = at.min(new.len());
                let end = (at + remove).min(new.len());
                if similar {
                    new[at..end].iter_mut().step_by(23).for_each(|b| *b = b.wrapping_add(9));
                } else {
                    new.splice(at..end, random_bytes(seed + at as u64, add));
                }
            }
            by_bytes(&old, &new);
            by_blocks(&old, &new, part);
        }

        /// Few distinct bytes: matches overlap, repeat and lie everywhere.
        #[test]
        fn round_trips_repetitive_content(old in prop::collection::vec(0u8..2, 0..3000), new in prop::collection::vec(0u8..2, 0..3000)) {
            by_bytes(&old, &new);
            by_blocks(&old, &new, 700);
        }
    }
}
