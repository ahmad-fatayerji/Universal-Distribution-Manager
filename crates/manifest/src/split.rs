//! The arithmetic that lets many threads work on one file: finding chunk
//! boundaries and the file hash block by block, in any order, with exactly the
//! result of going through the file from start to end.

use blake3::hazmat::{ChainingValue, Mode, merge_subtrees_non_root, merge_subtrees_root};
use fastcdc::v2020::{self, Normalization};
use udm_core::{ChunkingParams, ContentHash};

/// Finds the boundaries of [`udm_core::chunk_reader`] in memory.
pub(crate) struct Cutter {
    min: usize,
    avg: usize,
    pub max: usize,
    /// Below and above the average size a boundary has to pass different tests.
    strict: u64,
    loose: u64,
}

impl Cutter {
    /// `params` must be valid.
    pub fn new(params: ChunkingParams) -> Self {
        let (strict, loose) = v2020::select_masks(params.avg as usize, Normalization::Level1);
        Self { min: params.min as usize, avg: params.avg as usize, max: params.max as usize, strict, loose }
    }

    /// Length of the chunk at the front of `window`, or `None` when that depends
    /// on what follows. `complete` says that nothing follows.
    pub fn next(&self, window: &[u8], complete: bool) -> Option<usize> {
        let (strict, loose) = (self.strict, self.loose);
        let len = v2020::cut(window, self.min, self.avg, self.max, strict, loose, strict << 1, loose << 1).1;
        // Shorter than the window: the content decided, not the end of the data.
        let settled = complete || len < window.len() || window.len() >= self.max;
        (settled && len > 0).then_some(len)
    }
}

/// A chunk within a window: where it ends (it starts where the one before ends)
/// and its hash, if that is known already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Piece {
    pub end: usize,
    pub hash: Option<ContentHash>,
}

/// Splits a block that is preceded by the unfinished chunk of the blocks before
/// it. `window` holds both, the block starting at `lead`. Appends the chunks
/// that are certain to `pieces` and returns where the unfinished rest starts.
///
/// `guess` is the block split as if a chunk started at its front, with ends
/// counted from there. A boundary depends only on where its chunk starts, so
/// once the true sequence meets any boundary of the guess, the rest of the guess
/// is true. That usually takes a few chunks. Where it never happens, as in some
/// repetitive data, everything is cut here.
pub(crate) fn join(
    cutter: &Cutter,
    window: &[u8],
    lead: usize,
    guess: &[Piece],
    complete: bool,
    pieces: &mut Vec<Piece>,
) -> usize {
    let mut at = 0usize;
    loop {
        let met = match at.checked_sub(lead) {
            None => None,
            Some(0) => Some(0),
            Some(inside) => guess.binary_search_by_key(&inside, |p| p.end).ok().map(|index| index + 1),
        };
        if let Some(rest) = met.map(|from| &guess[from..]) {
            pieces.extend(rest.iter().map(|p| Piece { end: p.end + lead, ..*p }));
            return rest.last().map_or(at, |p| p.end + lead);
        }
        match cutter.next(&window[at..], complete) {
            Some(len) => {
                at += len;
                pieces.push(Piece { end: at, hash: None });
            }
            None => return at,
        }
    }
}

/// Combines the BLAKE3 values of a file's blocks, given in order, into the hash
/// of the file. Every block but the last must have the same length, a power of
/// two of at least [`blake3::CHUNK_LEN`].
#[derive(Default)]
pub(crate) struct TreeHash {
    /// One finished subtree for each bit set in `blocks`, the largest first.
    subtrees: Vec<ChainingValue>,
    blocks: u64,
}

impl TreeHash {
    /// Adds a block that is not the last.
    pub fn push(&mut self, mut value: ChainingValue) {
        self.blocks += 1;
        for _ in 0..self.blocks.trailing_zeros() {
            let left = self.subtrees.pop().expect("one subtree for each bit set");
            value = merge_subtrees_non_root(&left, &value, Mode::Hash);
        }
        self.subtrees.push(value);
    }

    /// Adds the last block. There must be others before it.
    pub fn finish(mut self, mut value: ChainingValue) -> ContentHash {
        while self.subtrees.len() > 1 {
            let left = self.subtrees.pop().expect("just counted");
            value = merge_subtrees_non_root(&left, &value, Mode::Hash);
        }
        ContentHash(*merge_subtrees_root(&self.subtrees[0], &value, Mode::Hash).as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use blake3::hazmat::HasherExt;
    use proptest::prelude::*;
    use udm_core::testkit::{TEST_CHUNKING, random_bytes};

    use super::*;

    /// The shared, sequential implementation.
    fn oracle(data: &[u8], params: ChunkingParams) -> Vec<usize> {
        let mut ends = Vec::new();
        let mut at = 0;
        let visit = |chunk: udm_core::ChunkRef, _: &[u8]| {
            at += chunk.len as usize;
            ends.push(at);
            Ok(())
        };
        udm_core::chunk_reader(data, params, |e| panic!("{e}"), visit).unwrap();
        ends
    }

    fn cut_all(cutter: &Cutter, data: &[u8], complete: bool) -> Vec<Piece> {
        let (mut at, mut pieces) = (0, Vec::new());
        while let Some(len) = cutter.next(&data[at..], complete) {
            at += len;
            pieces.push(Piece { end: at, hash: Some(ContentHash::of(&at.to_le_bytes())) });
        }
        pieces
    }

    /// Splits block by block and returns the boundaries and how many of them
    /// came from guesses.
    fn in_blocks(data: &[u8], params: ChunkingParams, block: usize) -> (Vec<usize>, usize) {
        let cutter = Cutter::new(params);
        let (mut ends, mut guessed, mut start) = (Vec::new(), 0, 0);
        for at in (0..data.len()).step_by(block) {
            let end = (at + block).min(data.len());
            let complete = end == data.len();
            let guess = cut_all(&cutter, &data[at..end], complete);
            let mut pieces = Vec::new();
            let rest = join(&cutter, &data[start..end], at - start, &guess, complete, &mut pieces);
            assert_eq!(rest, pieces.last().map_or(0, |p| p.end));
            guessed += pieces.iter().filter(|p| p.hash.is_some()).count();
            ends.extend(pieces.iter().map(|p| p.end + start));
            start += rest;
            assert!(end - start < cutter.max);
        }
        (ends, guessed)
    }

    #[test]
    fn blocks_are_split_like_the_whole() {
        let period = random_bytes(3, 100_003);
        let mixed = [random_bytes(4, 700_000), vec![0; 2_000_000], random_bytes(5, 900_001)].concat();
        let inputs = [random_bytes(2, 4_206_649), vec![7; 1 << 20], vec![0; 3_000_001], period.repeat(40), mixed];
        for data in &inputs {
            for params in [ChunkingParams::DEFAULT, TEST_CHUNKING, ChunkingParams::with_average(256 * 1024)] {
                for block in [64 * 1024, 1 << 20, 1_000_001] {
                    let (ends, _) = in_blocks(data, params, block);
                    assert_eq!(ends, oracle(data, params), "{} bytes, {params:?}, {block}", data.len());
                }
            }
        }
        // The point of guessing: ordinary data hardly ever needs a second look.
        let (ends, guessed) = in_blocks(&inputs[0], TEST_CHUNKING, 1 << 20);
        assert!(guessed * 100 >= ends.len() * 95, "{guessed} of {}", ends.len());
    }

    /// Chunk boundaries are stored in every manifest and patch. If this fails,
    /// a dependency changed them, and all stored chunks would stop matching.
    #[test]
    fn boundaries_are_stable_across_releases() {
        let ends = oracle(&random_bytes(1, 2_000_000), ChunkingParams::DEFAULT);
        let bytes: Vec<u8> = ends.iter().flat_map(|end| (*end as u64).to_le_bytes()).collect();
        let golden = "775ed03af2ba02320919c377b0b55dcfb9c5aa6ac00bf6d7a82e58ca3c474407";
        assert_eq!((ends.len(), ContentHash::of(&bytes).to_string().as_str()), (25, golden));
    }

    #[test]
    fn block_values_combine_to_the_file_hash() {
        const BLOCK: usize = 4096;
        let data = random_bytes(6, 70 * BLOCK);
        for len in (2..70).flat_map(|n| [n * BLOCK - 4095, n * BLOCK - 1, n * BLOCK]) {
            let mut tree = TreeHash::default();
            let mut values = data[..len].chunks(BLOCK).enumerate().map(|(i, block)| {
                blake3::Hasher::new().set_input_offset((i * BLOCK) as u64).update(block).finalize_non_root()
            });
            let last = values.next_back().unwrap();
            values.for_each(|value| tree.push(value));
            assert_eq!(tree.finish(last), ContentHash::of(&data[..len]), "{len}");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]
        #[test]
        fn any_block_size_gives_the_same_boundaries(
            parts in prop::collection::vec((any::<u64>(), 0usize..200_000, any::<bool>()), 0..6),
            power in 12u32..17,
            block in 5_000usize..400_000,
        ) {
            // Stretches of random and of constant data.
            let data: Vec<u8> = parts
                .iter()
                .flat_map(|&(seed, len, flat)| if flat { vec![seed as u8; len] } else { random_bytes(seed, len) })
                .collect();
            let params = ChunkingParams::with_average(1 << power);
            prop_assert_eq!(in_blocks(&data, params, block).0, oracle(&data, params));
        }
    }
}
