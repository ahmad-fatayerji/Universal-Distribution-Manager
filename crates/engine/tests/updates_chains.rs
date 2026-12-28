//! What the app promises about old versions, over random histories: whatever it
//! shows as available offline can be restored, byte for byte, and what the user
//! pinned is among it.

mod updates_support;

use std::fs;

use udm_api::{Availability, Backend, ConflictChoice, RetentionPolicy};
use udm_core::CollectionId;
use udm_core::testkit::random_bytes;
use udm_engine::testing::{TestEngine, assert_folder};
use updates_support::*;

const VERSIONS: u64 = 6;

fn number(wanted: udm_core::BuildId) -> u64 {
    (0..VERSIONS).find(|number| build(&version(*number)) == wanted).unwrap()
}

/// The versions besides the installed one that are shown as available offline.
fn offline(t: &TestEngine, id: CollectionId) -> Vec<u64> {
    let versions = t.engine.versions(id).unwrap();
    let kept = versions.iter().filter(|version| version.availability == Availability::Offline);
    kept.map(|version| number(version.build)).collect()
}

fn policy(dice: u8) -> RetentionPolicy {
    match dice % 7 {
        0 => RetentionPolicy::LatestOnly,
        1 => RetentionPolicy::KeepPrevious,
        2 => RetentionPolicy::KeepLast(2),
        3 => RetentionPolicy::PinnedOnly,
        4 => RetentionPolicy::Budget { max_bytes: 60_000 },
        5 => RetentionPolicy::ListOnly,
        _ => RetentionPolicy::KeepAll,
    }
}

fn walk(seed: u64) {
    let t = TestEngine::new();
    let id = t.add(&t.folder("App", &version(0)));
    let (mut at, mut pinned) = (0, Vec::<u64>::new());
    for (step, dice) in random_bytes(seed, 7 * 5).chunks(5).enumerate() {
        let here = format!("seed {seed}, step {step}");
        t.engine.set_retention(id, policy(dice[0])).unwrap();
        let kept = offline(&t, id);
        // Pin something that is here, or let go of something.
        let candidates: Vec<u64> = kept.iter().copied().chain([at]).collect();
        let chosen = candidates[usize::from(dice[1]) % candidates.len()];
        let pin = dice[2] % 3 == 0;
        t.engine.set_version_pinned(id, build(&version(chosen)), pin).unwrap();
        pinned.retain(|number| *number != chosen);
        if pin {
            pinned.push(chosen);
        }

        let next = u64::from(dice[3]) % VERSIONS;
        if next == at {
            continue;
        }
        let source = match kept.contains(&next) {
            true => kept_version(id, &version(next)),
            false => from_patch(&t, &format!("p{step}"), &version(at), &version(next)),
        };
        // Now and then with a file that was changed, which makes it impossible to
        // keep the version that is replaced, and only that.
        let changed = dice[4] % 5 == 0 && !pinned.contains(&at);
        if changed {
            fs::write(t.path("App").join("app.exe"), "mine").unwrap();
        }
        let shown = preview(&t, source);
        assert_eq!(shown.unavailable_bytes, 0, "{here}");
        assert_eq!(shown.conflicts.len(), usize::from(changed), "{here}");
        let done = install_with(&t, &shown, shown.keep_previous_default, ConflictChoice::Overwrite);
        assert_folder(&t.path("App"), &version(next));
        let kept = offline(&t, id);
        assert_eq!(done.kept_previous, kept.contains(&at), "{here}: what was said is what is shown");
        at = next;
        for number in pinned.iter().filter(|number| **number != at) {
            assert!(kept.contains(number), "{here}: version {number} was pinned");
        }
    }
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    for number in offline(&t, id) {
        let shown = preview(&t, kept_version(id, &version(number)));
        assert_eq!((shown.unavailable_bytes, shown.download_bytes), (0, 0), "seed {seed}, version {number}");
        install(&t, &shown);
        assert_folder(&t.path("App"), &version(number));
    }
}

#[test]
fn whatever_is_shown_as_available_offline_can_be_restored() {
    std::thread::scope(|scope| {
        for seed in 0..12 {
            scope.spawn(move || walk(seed));
        }
    });
}
