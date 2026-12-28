//! Which parts of a changed file have to be looked at to make a delta, and
//! where in the old file their content probably was.
//!
//! The plan already says which chunks the old file holds. Only the rest is read,
//! together with the part of the old file that lies between the same neighbours,
//! so that a small change to a large file stays a small amount of work.

use std::ops::Range;

use udm_core::{FileEntry, Segment};

/// New bytes looked at together, unless a single chunk is larger.
const PIECE: u64 = 2 << 20;
/// How far content may have moved within a changed region and still be found.
const REACH: u64 = 1 << 20;

/// Consecutive whole chunks of a file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ChunkRun {
    pub chunks: Range<usize>,
    pub offset: u64,
    pub len: u64,
}

impl ChunkRun {
    pub fn end(&self) -> u64 {
        self.offset + self.len
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Piece {
    /// The plan found these bytes in the old file.
    Known { offset: u64, len: u64 },
    /// To be matched, or inserted.
    Fresh {
        new: ChunkRun,
        /// Where the old file is worth searching: one or two separate parts, the
        /// first of which comes first in the file. Unused ones are empty.
        old: [ChunkRun; 2],
        /// Offset in the old file that corresponds to the start of `new`.
        expected: u64,
    },
}

/// Lays out `entry`, whose plan is `segments`, for a delta against `source`.
/// `None` if the plan does not follow the chunks of the file.
pub(crate) fn pieces(entry: &FileEntry, source: &FileEntry, segments: &[Segment]) -> Option<Vec<Piece>> {
    let starts = |file: &FileEntry| {
        let mut starts: Vec<u64> = file.located_chunks().map(|(at, _)| at).collect();
        starts.push(file.size);
        starts
    };
    let (new_starts, old_starts) = (starts(entry), starts(source));
    let mut pieces = Vec::new();
    // Start of the region being collected, and where the old file was left.
    let (mut position, mut fresh_from, mut left) = (0u64, 0u64, 0u64);
    for segment in segments {
        if let Segment::Local { source: from, offset, len } = segment
            && from == &source.path
        {
            region(&new_starts, &old_starts, fresh_from..position, left, *offset, &mut pieces)?;
            match pieces.last_mut() {
                Some(Piece::Known { offset: start, len: known }) if *start + *known == *offset => *known += len,
                _ => pieces.push(Piece::Known { offset: *offset, len: *len }),
            }
            fresh_from = position + len;
            left = offset + len;
        }
        position += segment.len();
    }
    region(&new_starts, &old_starts, fresh_from..position, left, source.size, &mut pieces)?;
    (position == entry.size).then_some(pieces)
}

/// Splits one region without known content. In the old file, the known content
/// before it ends at `left` and the one after it starts at `right`.
fn region(
    new_starts: &[u64],
    old_starts: &[u64],
    new: Range<u64>,
    left: u64,
    right: u64,
    pieces: &mut Vec<Piece>,
) -> Option<()> {
    let old_size = *old_starts.last()?;
    let mut next = new_starts.binary_search(&new.start).ok()?;
    let end = new_starts.binary_search(&new.end).ok()?;
    // Usually the old region between the same neighbours. After a move there is
    // none, and the content continues past either neighbour.
    let (after_left, before_right) =
        if left <= right { (left..right, left..right) } else { (left..old_size, 0..right) };
    while next < end {
        let first = next;
        next += 1;
        while next < end && new_starts[next + 1] - new_starts[first] <= PIECE {
            next += 1;
        }
        let (from, to) = (new_starts[first], new_starts[next]);
        // The same distance from the left neighbour, and from the right one.
        let window = |expected: u64, within: &Range<u64>| {
            let clamp = |at: u64| at.clamp(within.start, within.end);
            clamp(expected.saturating_sub(REACH))..clamp(expected.saturating_add(to - from + REACH))
        };
        let expected = left.saturating_add(from - new.start);
        let one = whole_chunks(old_starts, window(expected, &after_left));
        let other = whole_chunks(old_starts, window(right.saturating_sub(new.end - from), &before_right));
        pieces.push(Piece::Fresh {
            new: ChunkRun { chunks: first..next, offset: from, len: to - from },
            old: join(old_starts, one, other),
            expected,
        });
    }
    Some(())
}

/// The chunks that a range touches.
fn whole_chunks(starts: &[u64], range: Range<u64>) -> Range<usize> {
    if range.is_empty() {
        return 0..0;
    }
    starts.partition_point(|&at| at <= range.start) - 1..starts.partition_point(|&at| at < range.end)
}

fn join(starts: &[u64], a: Range<usize>, b: Range<usize>) -> [ChunkRun; 2] {
    let run = |chunks: Range<usize>| ChunkRun {
        offset: starts[chunks.start],
        len: starts[chunks.end] - starts[chunks.start],
        chunks,
    };
    let (first, second) = if a.is_empty() || (!b.is_empty() && b.start < a.start) { (b, a) } else { (a, b) };
    if second.is_empty() || second.end <= first.end {
        [run(first), ChunkRun::default()]
    } else if second.start <= first.end {
        [run(first.start..second.end), ChunkRun::default()]
    } else {
        [run(first), run(second)]
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
    use udm_core::{ChunkingParams, FilePlan, Manifest, RelPath};

    use super::*;

    fn laid_out(old: Vec<u8>, new: Vec<u8>, chunking: ChunkingParams) -> (Vec<Piece>, Manifest, Manifest) {
        let base = Tree::new().file("f", old).manifest(chunking);
        let target = Tree::new().file("f", new).manifest(chunking);
        let plan = crate::plan(&base, &target).unwrap();
        let path = RelPath::parse("f").unwrap();
        let FilePlan::Assemble { segments, .. } = &plan.files[0] else { panic!("{plan:?}") };
        let pieces = pieces(target.file(&path).unwrap(), base.file(&path).unwrap(), segments).unwrap();
        (pieces, base, target)
    }

    /// Everything the rest of the code relies on.
    fn check(pieces: &[Piece], base: &Manifest, target: &Manifest) {
        let (old, new) = (&base.files[0], &target.files[0]);
        let run_is_true = |file: &FileEntry, run: &ChunkRun| {
            let before: u64 = file.chunks[..run.chunks.start].iter().map(|c| u64::from(c.len)).sum();
            let len: u64 = file.chunks[run.chunks.clone()].iter().map(|c| u64::from(c.len)).sum();
            assert!(run.len == 0 || (run.offset, run.len) == (before, len), "{run:?}");
        };
        let mut position = 0;
        for piece in pieces {
            match piece {
                Piece::Known { offset, len } => {
                    assert!(*len > 0 && offset + len <= old.size);
                    position += len;
                }
                Piece::Fresh { new: run, old: [first, second], .. } => {
                    assert_eq!(run.offset, position);
                    assert!(run.len > 0 && (run.len <= PIECE || run.chunks.len() == 1));
                    run_is_true(new, run);
                    run_is_true(old, first);
                    run_is_true(old, second);
                    assert!(second.len == 0 || (first.len > 0 && first.end() < second.offset));
                    position += run.len;
                }
            }
        }
        assert_eq!(position, new.size);
    }

    #[test]
    fn a_small_edit_touches_little_of_a_large_file() {
        let old = random_bytes(1, 5 << 20);
        let mut new = old.clone();
        new.splice(3_000_000..3_000_000, *b"inserted");
        let (pieces, base, target) = laid_out(old, new, TEST_CHUNKING);
        check(&pieces, &base, &target);
        let [Piece::Known { len, .. }, Piece::Fresh { new, old: [first, second], expected }, Piece::Known { .. }] =
            &pieces[..]
        else {
            panic!("{pieces:?}")
        };
        assert_eq!((*expected, first.offset, second.len), (*len, *len, 0));
        assert!(new.len < 50_000 && first.len + 8 == new.len, "{new:?} {first:?}");
        assert!((new.offset..new.end()).contains(&3_000_000));
    }

    /// Both ends of what remains of a long deletion are found.
    #[test]
    fn a_deletion_is_searched_from_both_sides() {
        let old = random_bytes(1, 12 << 20);
        let new = [&old[..1_000_000], &old[11_000_000..]].concat();
        let (pieces, base, target) = laid_out(old, new, TEST_CHUNKING);
        check(&pieces, &base, &target);
        let old = pieces.iter().find_map(|p| match p {
            Piece::Fresh { old, .. } => Some(old),
            Piece::Known { .. } => None,
        });
        let [first, second] = old.unwrap();
        assert!((first.offset..first.end()).contains(&999_999), "{first:?}");
        assert!((second.offset..second.end()).contains(&11_000_000), "{second:?}");
        assert!(first.len + second.len < 5 << 20);
    }

    #[test]
    fn a_plan_that_ignores_the_chunks_is_left_alone() {
        let data = random_bytes(1, 50_000);
        let manifest = Tree::new().file("f", data).manifest(TEST_CHUNKING);
        let entry = &manifest.files[0];
        let local = |offset, len| Segment::Local { source: entry.path.clone(), offset, len };
        assert_eq!(pieces(entry, entry, &[local(0, 50_000)]).unwrap(), [Piece::Known { offset: 0, len: 50_000 }]);
        let elsewhere = Segment::Local { source: RelPath::parse("g").unwrap(), offset: 0, len: 49_999 };
        assert!(pieces(entry, entry, &[local(0, 1), elsewhere]).is_none());
        assert!(pieces(entry, entry, &[local(0, 1)]).is_none());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn pieces_cover_any_edited_file(
            old_size in 1usize..200_000,
            edits in prop::collection::vec((any::<prop::sample::Index>(), 0usize..40_000, 0usize..40_000), 0..5),
            swap in any::<bool>(),
            coarse in any::<bool>(),
        ) {
            let old = random_bytes(1, old_size);
            let mut new = old.clone();
            for (at, remove, add) in edits {
                let at = at.index(new.len().max(1)).min(new.len());
                let end = (at + remove).min(new.len());
                new.splice(at..end, random_bytes(at as u64 + 7, add));
            }
            if swap {
                let half = new.len() / 2;
                new.rotate_left(half);
            }
            prop_assume!(new != old && !new.is_empty());
            let chunking = if coarse { ChunkingParams::with_average(64 << 10) } else { TEST_CHUNKING };
            let (pieces, base, target) = laid_out(old, new, chunking);
            check(&pieces, &base, &target);
        }
    }
}
