//! Compact lists of chunks. An owner may need millions of them, so one chunk
//! takes a few bytes in a packed list and one bit in memory.

use udm_core::{Error, ErrorKind, Result};

/// Entries per stored row, which bounds what is decoded at once.
pub(crate) const PER_ROW: usize = 64 * 1024;
/// Ids are handed out one by one, so this many are never reached; a larger one
/// is damage. It bounds the page table of an [`IdSet`].
pub(crate) const MAX_ID: u64 = 1 << 36;

/// A chunk in an owner's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Entry {
    pub id: u64,
    /// Size on disk and in full, repeated here so that adding up sizes does not
    /// have to look up every chunk.
    pub stored: u32,
    pub len: u32,
}

fn put(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn take(data: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// Packs entries, which must be sorted by id without repetition.
pub(crate) fn encode(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(entries.len() * 8);
    let mut next = 0;
    for entry in entries {
        put(&mut out, entry.id - next);
        put(&mut out, entry.stored.into());
        put(&mut out, entry.len.into());
        next = entry.id + 1;
    }
    out
}

/// Calls `each` for every entry of a packed list, by ascending id.
pub(crate) fn decode(mut data: &[u8], mut each: impl FnMut(Entry)) -> Result<()> {
    let damaged = || Error::new(ErrorKind::Database, "the app's data about stored history is damaged");
    let mut next = 0u64;
    while !data.is_empty() {
        let mut number = || take(&mut data).ok_or_else(damaged);
        let id = next.checked_add(number()?).filter(|id| *id < MAX_ID).ok_or_else(damaged)?;
        let mut size = || u32::try_from(number()?).map_err(|_| damaged());
        each(Entry { id, stored: size()?, len: size()? });
        next = id + 1;
    }
    Ok(())
}

const PAGE_WORDS: usize = 1024;
const PAGE_IDS: u64 = PAGE_WORDS as u64 * 64;

/// A set of ids below [`MAX_ID`]. Takes a bit per id between used neighbours and
/// next to nothing for long unused stretches.
#[derive(Default)]
pub(crate) struct IdSet(Vec<Option<Box<[u64; PAGE_WORDS]>>>);

impl IdSet {
    /// Whether the id is new.
    pub fn insert(&mut self, id: u64) -> bool {
        debug_assert!(id < MAX_ID);
        let page = (id / PAGE_IDS) as usize;
        if page >= self.0.len() {
            self.0.resize_with(page + 1, || None);
        }
        let words = self.0[page].get_or_insert_with(|| Box::new([0; PAGE_WORDS]));
        let (word, bit) = ((id % PAGE_IDS / 64) as usize, 1u64 << (id % 64));
        let new = words[word] & bit == 0;
        words[word] |= bit;
        new
    }

    pub fn contains(&self, id: u64) -> bool {
        let page = self.0.get((id / PAGE_IDS) as usize).and_then(Option::as_ref);
        page.is_some_and(|words| words[(id % PAGE_IDS / 64) as usize] & (1 << (id % 64)) != 0)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use proptest::prelude::*;

    use super::*;

    proptest! {
        #[test]
        fn lists_round_trip(entries in prop::collection::btree_map(0..MAX_ID, any::<(u32, u32)>(), 0..200)) {
            let entries: Vec<Entry> = entries.into_iter().map(|(id, (stored, len))| Entry { id, stored, len }).collect();
            let mut back = Vec::new();
            decode(&encode(&entries), |e| back.push(e)).unwrap();
            prop_assert_eq!(back, entries);
        }

        #[test]
        fn damaged_lists_are_errors_or_stay_in_range(data in prop::collection::vec(any::<u8>(), 0..200)) {
            let mut last = None;
            let _ = decode(&data, |e| {
                assert!(e.id < MAX_ID && last < Some(e.id));
                last = Some(e.id);
            });
        }

        #[test]
        fn a_set_is_a_set(ids in prop::collection::vec(prop_oneof![0..300u64, 0..1u64 << 28], 0..200)) {
            let (mut set, mut model) = (IdSet::default(), BTreeSet::new());
            for id in &ids {
                prop_assert_eq!(set.insert(*id), model.insert(*id));
            }
            for id in ids.iter().flat_map(|id| [*id, id.saturating_sub(1), id + 1]) {
                prop_assert_eq!(set.contains(id), model.contains(&id));
            }
        }
    }

    #[test]
    fn the_largest_id_fits() {
        let mut set = IdSet::default();
        assert!(set.insert(MAX_ID - 1) && !set.insert(MAX_ID - 1));
        assert!(set.contains(MAX_ID - 1) && !set.contains(MAX_ID - 2));
    }

    #[test]
    fn neighbours_take_few_bytes() {
        let entries: BTreeMap<u64, Entry> =
            (5000..6000).map(|id| (id, Entry { id, stored: 40_000, len: 65_536 })).collect();
        let packed = encode(&entries.into_values().collect::<Vec<_>>());
        assert!(packed.len() <= 7 * 1000 + 2, "{}", packed.len());
        assert_eq!(decode(&[0x80; 12], |_| ()).unwrap_err().kind(), ErrorKind::Database);
        assert_eq!(decode(&packed[..packed.len() - 1], |_| ()).unwrap_err().kind(), ErrorKind::Database);
    }
}
