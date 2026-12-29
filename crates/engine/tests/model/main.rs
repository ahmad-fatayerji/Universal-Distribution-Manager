//! Random histories of whole items, compared with a model that is too simple to
//! be wrong: edits, scans, installs, returns, add-ons, retention, clean-ups,
//! safety copies, moved folders, crashes at any phase and an app that is closed at any moment.
//!
//! After every step the folder holds exactly what the model says, files that no
//! version knows included, and the engine says the same about it. Whatever is
//! shown as available offline can be brought back.
//!
//! The long version runs for as many minutes as `UDM_MODEL_MINUTES` says, or 10:
//! `cargo test -p udm-engine --release --test model -- --ignored --nocapture`.
//! A failure prints its seed; `UDM_MODEL_SEED` repeats that one.

mod dice;
mod expected;
mod steps;
mod world;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use world::World;

fn walk(seed: u64, steps: usize) {
    let mut world = World::new(seed);
    for _ in 0..steps {
        world.step();
        world.check();
    }
    world.restore_everything();
}

#[test]
fn random_histories_end_as_expected() {
    std::thread::scope(|scope| {
        for seed in 0..8 {
            scope.spawn(move || walk(seed, 40));
        }
    });
}

#[test]
#[ignore = "runs for minutes"]
fn random_histories_for_a_long_time() {
    let number = |name: &str| std::env::var(name).ok().and_then(|text| text.parse::<u64>().ok());
    if let Some(seed) = number("UDM_MODEL_SEED") {
        return walk(seed, 150);
    }
    let until = Instant::now() + Duration::from_secs(60 * number("UDM_MODEL_MINUTES").unwrap_or(10));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let next = AtomicU64::new(1000);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while Instant::now() < until {
                    walk(next.fetch_add(1, Ordering::Relaxed), 150);
                }
            });
        }
    });
    println!("{} histories of 150 steps", next.load(Ordering::Relaxed) - 1000);
}
