//! Which kept versions a retention policy keeps. Pure.
//!
//! "Newest" here means **most recently installed on this device**, not release
//! chronology: the order of releases is often unknown and is never guessed.

use serde::{Deserialize, Serialize};
use udm_core::BuildId;

/// "Keep previous versions". Mirrors the policy of the user interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RetentionPolicy {
    #[default]
    LatestOnly,
    /// The same as `KeepLast(1)`.
    KeepPrevious,
    /// This many versions besides the current one.
    KeepLast(u32),
    KeepAll,
    /// Only versions the user pinned.
    PinnedOnly,
    /// Newest first until the limit is reached. Pinned versions always stay,
    /// and what they take, and what is stored for the current version, counts
    /// towards the limit.
    Budget {
        max_bytes: u64,
    },
    /// Remember version information but not the old files.
    ListOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub build: BuildId,
    /// Most recent installation here; never installed sorts as oldest.
    pub installed: Option<i64>,
    pub pinned: bool,
    pub current: bool,
    /// What keeping it costs. For exact budgets fill it with
    /// [`crate::ChunkStore::added_bytes`] in [`cost_order`].
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Decision {
    pub keep: Vec<BuildId>,
    pub remove: Vec<BuildId>,
}

impl Candidate {
    fn always_stays(&self) -> bool {
        self.pinned || self.current
    }
}

/// Most recently installed first, ties by build so that the result does not
/// depend on input order.
fn newest_first(candidates: &mut [Candidate]) {
    candidates.sort_by(|a, b| b.installed.cmp(&a.installed).then(a.build.cmp(&b.build)));
}

/// The order in which a budget is spent: first what stays anyway, then the
/// newest. If the size of each version is what it adds to the ones before it,
/// chunks that versions share are counted once and the budget is exact.
pub fn cost_order(candidates: &mut [Candidate]) {
    newest_first(candidates);
    candidates.sort_by_key(|c| !c.always_stays());
}

/// Splits the versions. Pinned and current versions are never in `remove`.
pub fn decide(policy: RetentionPolicy, candidates: &[Candidate]) -> Decision {
    let mut ordered = candidates.to_vec();
    newest_first(&mut ordered);
    let staying = ordered.iter().filter(|c| c.always_stays()).fold(0u64, |sum, c| sum.saturating_add(c.bytes));
    let (mut count, mut bytes, mut full) = (0u32, staying, false);
    let mut decision = Decision::default();
    for candidate in &ordered {
        let keep = candidate.always_stays()
            || match policy {
                RetentionPolicy::LatestOnly | RetentionPolicy::PinnedOnly | RetentionPolicy::ListOnly => false,
                RetentionPolicy::KeepPrevious => count < 1,
                RetentionPolicy::KeepLast(n) => count < n,
                RetentionPolicy::KeepAll => true,
                RetentionPolicy::Budget { max_bytes } => {
                    bytes = bytes.saturating_add(candidate.bytes);
                    // Stop at the first that does not fit: a history without
                    // holes is easier to understand than a densely packed one.
                    full |= bytes > max_bytes;
                    !full
                }
            };
        // A pinned version counts as one of the last N only through its age.
        count += u32::from(!candidate.current);
        if keep {
            decision.keep.push(candidate.build);
        } else {
            decision.remove.push(candidate.build);
        }
    }
    decision
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn build(n: u8) -> BuildId {
        BuildId([n; 32])
    }

    /// Versions 1 (oldest) to 5 (current), ten bytes each except the current
    /// one, for which nothing is stored; 2 is pinned.
    fn history() -> Vec<Candidate> {
        (1..=5)
            .map(|n| Candidate {
                build: build(n),
                installed: Some(i64::from(n)),
                pinned: n == 2,
                current: n == 5,
                bytes: if n == 5 { 0 } else { 10 },
            })
            .collect()
    }

    fn kept(policy: RetentionPolicy) -> Vec<u8> {
        let mut kept: Vec<u8> = decide(policy, &history()).keep.iter().map(|b| b.0[0]).collect();
        kept.sort_unstable();
        kept
    }

    #[test]
    fn each_policy_keeps_what_it_says() {
        use RetentionPolicy::*;
        assert_eq!(kept(LatestOnly), [2, 5]);
        assert_eq!(kept(PinnedOnly), [2, 5]);
        assert_eq!(kept(ListOnly), [2, 5]);
        assert_eq!(kept(KeepPrevious), [2, 4, 5]);
        assert_eq!(kept(KeepLast(0)), [2, 5]);
        assert_eq!(kept(KeepLast(2)), [2, 3, 4, 5]);
        assert_eq!(kept(KeepAll), [1, 2, 3, 4, 5]);
        assert_eq!(kept(Budget { max_bytes: 0 }), [2, 5]);
        // Ten bytes are taken by the pinned version already.
        assert_eq!(kept(Budget { max_bytes: 29 }), [2, 4, 5]);
        assert_eq!(kept(Budget { max_bytes: 30 }), [2, 3, 4, 5]);
        assert_eq!(kept(Budget { max_bytes: u64::MAX }), [1, 2, 3, 4, 5]);

        let mut history = history();
        history[4].bytes = 5;
        let kept = decide(Budget { max_bytes: 34 }, &history).keep;
        assert_eq!(kept, [build(5), build(4), build(2)], "what is stored for the current one counts as well");
        cost_order(&mut history);
        let order: Vec<u8> = history.iter().map(|c| c.build.0[0]).collect();
        assert_eq!(order, [5, 2, 4, 3, 1]);
    }

    proptest! {
        #[test]
        fn pinned_and_current_survive_every_policy(
            versions in prop::collection::vec((any::<Option<i64>>(), any::<bool>(), any::<bool>(), any::<u64>()), 0..20),
            choice in 0..7usize,
            limit in any::<u32>(),
        ) {
            let candidates: Vec<Candidate> = versions.iter().enumerate()
                .map(|(i, &(installed, pinned, current, bytes))| Candidate {
                    build: build(i as u8), installed, pinned, current, bytes,
                })
                .collect();
            use RetentionPolicy::*;
            let policy = [LatestOnly, KeepPrevious, KeepLast(limit % 5), KeepAll, PinnedOnly,
                          Budget { max_bytes: u64::from(limit) }, ListOnly][choice];
            let decision = decide(policy, &candidates);
            prop_assert_eq!(decision.keep.len() + decision.remove.len(), candidates.len());
            for c in candidates.iter().filter(|c| c.pinned || c.current) {
                prop_assert!(decision.keep.contains(&c.build));
            }
        }
    }
}
