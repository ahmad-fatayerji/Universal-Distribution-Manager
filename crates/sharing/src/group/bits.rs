//! Sets of entry numbers.

/// A set of entry numbers, one bit each: at most 1.25 KB for a full log.
#[derive(Clone, Default)]
pub(super) struct Bits(Vec<u64>);

impl Bits {
    /// Every number below `end`.
    pub fn below(end: u32) -> Self {
        let mut words = vec![u64::MAX; end as usize / 64];
        if !end.is_multiple_of(64) {
            words.push((1 << (end % 64)) - 1);
        }
        Self(words)
    }

    pub fn contains(&self, at: u32) -> bool {
        self.0.get(at as usize / 64).is_some_and(|word| word & (1 << (at % 64)) != 0)
    }

    pub fn insert(&mut self, at: u32) {
        let word = at as usize / 64;
        if word >= self.0.len() {
            self.0.resize(word + 1, 0);
        }
        self.0[word] |= 1 << (at % 64);
    }

    pub fn union(&mut self, other: &Self) {
        if other.0.len() > self.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        for (word, more) in self.0.iter_mut().zip(&other.0) {
            *word |= more;
        }
    }

    /// Removes everything in `other`. An empty result takes no memory.
    pub fn without(mut self, other: &Self) -> Self {
        for (word, less) in self.0.iter_mut().zip(&other.0) {
            *word &= !less;
        }
        if self.0.iter().all(|word| *word == 0) { Self::default() } else { self }
    }

    pub fn is_subset(&self, of: &Self) -> bool {
        self.0.iter().enumerate().all(|(at, word)| word & !of.0.get(at).copied().unwrap_or(0) == 0)
    }

    /// Whether anything in it is in `set` but not in `part`.
    pub fn reaches(&self, set: &Self, part: &Self) -> bool {
        let part = part.0.iter().copied().chain(std::iter::repeat(0));
        self.0.iter().zip(&set.0).zip(part).any(|((word, set), part)| word & set & !part != 0)
    }

    pub fn len(&self) -> u32 {
        self.0.iter().map(|word| word.count_ones()).sum()
    }

    /// The largest number in both.
    pub fn last_common(&self, other: &Self) -> Option<u32> {
        let common = self.0.iter().zip(&other.0).map(|(a, b)| a & b);
        let (at, word) = common.enumerate().rev().find(|(_, word)| *word != 0)?;
        Some(at as u32 * 64 + word.ilog2())
    }

    /// In ascending order.
    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.iter().enumerate().flat_map(|(at, &word)| {
            let mut left = word;
            std::iter::from_fn(move || {
                (left != 0).then(|| {
                    let bit = left.trailing_zeros();
                    left &= left - 1;
                    at as u32 * 64 + bit
                })
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use proptest::prelude::*;

    use super::*;

    fn bits(of: &BTreeSet<u32>) -> Bits {
        let mut bits = Bits::default();
        of.iter().for_each(|&at| bits.insert(at));
        bits
    }

    fn numbers() -> impl Strategy<Value = BTreeSet<u32>> {
        proptest::collection::btree_set(0..200u32, 0..40)
    }

    proptest! {
        #[test]
        fn bits_behave_like_a_set(a in numbers(), b in numbers(), c in numbers(), end in 0..200u32) {
            let list = |bits: &Bits| bits.iter().collect::<Vec<_>>();
            let (x, y) = (bits(&a), bits(&b));
            prop_assert_eq!(list(&x), a.iter().copied().collect::<Vec<_>>());
            prop_assert!((0..210).all(|at| x.contains(at) == a.contains(&at)));
            let mut joined = x.clone();
            joined.union(&y);
            prop_assert_eq!(list(&joined), a.union(&b).copied().collect::<Vec<_>>());
            prop_assert_eq!(list(&x.clone().without(&y)), a.difference(&b).copied().collect::<Vec<_>>());
            prop_assert_eq!(x.last_common(&y), a.intersection(&b).last().copied());
            prop_assert_eq!((x.is_subset(&y), joined.is_subset(&x)), (a.is_subset(&b), b.is_subset(&a)));
            prop_assert!(x.is_subset(&joined));
            prop_assert_eq!(x.len() as usize, a.len());
            prop_assert_eq!(x.reaches(&y, &bits(&c)), a.intersection(&b).any(|at| !c.contains(at)));
            prop_assert_eq!(list(&Bits::below(end)), (0..end).collect::<Vec<_>>());
        }
    }
}
