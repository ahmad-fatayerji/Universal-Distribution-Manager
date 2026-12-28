//! How many earlier versions stay on this PC, in the same words for one folder
//! and for all new ones.

use udm_api::{RetentionPolicy, format};

/// The choices of "Keep previous versions", with what each means.
pub const RETENTION: [(RetentionPolicy, &str, &str); 7] = [
    (
        RetentionPolicy::LatestOnly,
        "Only the installed one",
        "Uses no extra space. Going back needs the old files from somewhere else.",
    ),
    (RetentionPolicy::KeepPrevious, "Also the previous one", "You can undo the last change without downloading."),
    (RetentionPolicy::KeepLast(3), "The last 3", "Three earlier versions stay ready to switch to."),
    (RetentionPolicy::KeepAll, "All of them", "Nothing is removed. Needs the most space."),
    (RetentionPolicy::PinnedOnly, "Only those you mark", "Versions you choose to keep stay; others go."),
    (
        RetentionPolicy::Budget { max_bytes: 20 << 30 },
        "Up to 20 GB",
        "The versions used last here stay, up to this much space.",
    ),
    (RetentionPolicy::ListOnly, "Only remember them", "Names and dates are kept, the old files are not."),
];

/// The name and meaning of a policy, also of one with other numbers.
pub fn retention_words(policy: RetentionPolicy) -> (String, &'static str) {
    if let Some((_, name, meaning)) = RETENTION.iter().find(|(known, ..)| *known == policy) {
        return (name.to_string(), meaning);
    }
    match policy {
        RetentionPolicy::KeepLast(count) => {
            (format!("The last {count}"), "That many earlier versions stay ready to switch to.")
        }
        RetentionPolicy::Budget { max_bytes } => {
            (format!("Up to {}", format::bytes(max_bytes)), "The versions used last here stay, up to this much space.")
        }
        // Every other policy is in the list.
        _ => (String::new(), ""),
    }
}

/// Whether versions that `now` keeps might not be kept with `next`.
pub fn may_keep_fewer(now: RetentionPolicy, next: RetentionPolicy) -> bool {
    let count = |policy| match policy {
        RetentionPolicy::KeepPrevious => Some(1),
        RetentionPolicy::KeepLast(count) => Some(count),
        _ => None,
    };
    match (now, next) {
        (_, RetentionPolicy::KeepAll) => false,
        (RetentionPolicy::Budget { max_bytes: now }, RetentionPolicy::Budget { max_bytes: next }) => next < now,
        _ => match (count(now), count(next)) {
            (Some(now), Some(next)) => next < now,
            // By number, by space or by mark: nobody knows which keeps more.
            _ => now != next,
        },
    }
}

#[cfg(test)]
mod tests {
    use udm_api::RetentionPolicy;

    use super::{RETENTION, may_keep_fewer, retention_words};

    #[test]
    fn every_policy_has_a_name_and_a_meaning() {
        let others = [RetentionPolicy::KeepLast(5), RetentionPolicy::Budget { max_bytes: 50 << 30 }];
        for policy in RETENTION.iter().map(|(policy, ..)| *policy).chain(others) {
            let (name, meaning) = retention_words(policy);
            assert!(!name.is_empty() && !meaning.is_empty(), "{policy:?}");
        }
        assert_eq!(retention_words(others[0]).0, "The last 5");
        assert_eq!(retention_words(others[1]).0, "Up to 50 GB");
    }

    #[test]
    fn keeping_fewer_is_noticed() {
        use RetentionPolicy::*;
        for (now, next) in [
            (KeepAll, KeepLast(3)),
            (KeepLast(3), KeepPrevious),
            (KeepPrevious, LatestOnly),
            (KeepLast(3), Budget { max_bytes: 20 << 30 }),
            (Budget { max_bytes: 2 }, Budget { max_bytes: 1 }),
            (PinnedOnly, ListOnly),
        ] {
            assert!(may_keep_fewer(now, next), "{now:?} to {next:?}");
        }
        for (now, next) in [(LatestOnly, KeepAll), (KeepPrevious, KeepLast(3)), (KeepLast(3), KeepLast(3))] {
            assert!(!may_keep_fewer(now, next), "{now:?} to {next:?}");
        }
    }
}
