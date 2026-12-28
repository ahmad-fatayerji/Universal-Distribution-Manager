//! Synthetic old and new folders. Content is deterministic and about as
//! compressible as typical build output (roughly two thirds of its size).

use udm_core::testkit::{Tree, random_bytes};

/// Half of the bytes are random, half carry little information.
pub fn content(seed: u64, len: usize) -> Vec<u8> {
    let mut bytes = random_bytes(seed, len);
    for (i, byte) in bytes.iter_mut().enumerate() {
        if i & 0x20 != 0 {
            *byte &= 0x03;
        }
    }
    bytes
}

/// A repeatable stream of positions below a bound.
struct Positions(Vec<u8>, usize);

impl Positions {
    fn new(seed: u64) -> Self {
        Self(random_bytes(seed, 1 << 20), 0)
    }

    fn below(&mut self, bound: usize) -> usize {
        let at = self.1;
        self.1 = (at + 8) % self.0.len();
        let number = u64::from_le_bytes(self.0[at..at + 8].try_into().expect("eight bytes"));
        (number % bound.max(1) as u64) as usize
    }
}

fn shifts(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    let mut positions = Positions::new(11);
    for edit in 0..40 {
        let at = positions.below(out.len() - 4096);
        if edit % 2 == 0 {
            out.splice(at..at, content(500 + edit, 1 + positions.below(2000)));
        } else {
            out.drain(at..at + 1 + positions.below(2000));
        }
    }
    out
}

/// Changes a few bytes in many places, as rebuilt binaries do.
fn scattered(data: &[u8], every: usize) -> Vec<u8> {
    let mut out = data.to_vec();
    let mut positions = Positions::new(12);
    let mut at = positions.below(every);
    while at + 4 < out.len() {
        out[at..at + 4].iter_mut().for_each(|b| *b = b.wrapping_add(37));
        at += every / 2 + positions.below(every);
    }
    out
}

/// Entries compressed one by one. A changed entry differs completely.
fn archive(entries: usize, entry: usize, changed_every: usize) -> Vec<u8> {
    (0..entries)
        .flat_map(|i| {
            let generation = u64::from(changed_every > 0 && i % changed_every == 0);
            random_bytes(1000 + i as u64 + generation * 1_000_000, entry)
        })
        .collect()
}

/// A large asset container: assets packed back to back, a few replaced by
/// assets of another size, one added.
fn package(total: usize, updated: bool) -> Vec<u8> {
    let mut positions = Positions::new(13);
    let mut out = Vec::with_capacity(total + total / 8);
    let mut asset = 0u64;
    while out.len() < total {
        let len = 4096 + positions.below(400_000);
        if updated && asset % 23 == 5 {
            out.extend(content(90_000 + asset, len * 9 / 10));
        } else {
            out.extend(content(2000 + asset, len));
        }
        if updated && asset == 40 {
            out.extend(content(95_000, 300_000));
        }
        asset += 1;
    }
    out
}

fn small_files(total: usize, updated: bool) -> Tree {
    let mut tree = Tree::new();
    let count = total / 8192;
    for i in 0..count {
        let mut data = content(3000 + i as u64, 4096 + (i * 97) % 8192);
        if updated && i % 20 == 0 {
            data = scattered(&data, 2000);
        }
        tree = tree.file(&format!("d{}/f{i}.dat", i % 64), data);
    }
    tree
}

/// Builds one scenario with about `size` bytes per version.
type Build = fn(usize) -> (Tree, Tree);

fn one(data: Vec<u8>) -> Tree {
    Tree::new().file("data.bin", data)
}

fn edited(size: usize, edit: impl Fn(&[u8]) -> Vec<u8>) -> (Tree, Tree) {
    let big = content(1, size);
    let new = edit(&big);
    (one(big), one(new))
}

fn renames(size: usize) -> (Tree, Tree) {
    let third = size / 3;
    let old = Tree::new()
        .file("a/one.bin", content(2, third))
        .file("a/two.bin", content(3, third))
        .file("three.bin", content(4, third));
    let new = Tree::new()
        .file("b/one.bin", content(2, third))
        .file("a/renamed.bin", content(3, third))
        .file("three.bin", content(4, third))
        .file("copy of three.bin", content(4, third))
        .file("joined.bin", [&content(2, third)[..third / 2], &content(3, third)[third / 2..]].concat());
    (old, new)
}

/// Built one at a time, so that only one is in memory.
pub const SCENARIOS: [(&str, Build); 9] = [
    ("identical", |size| edited(size, <[u8]>::to_vec)),
    ("insert/delete (40 edits)", |size| edited(size, shifts)),
    ("scattered edits, 1 per 8 KiB", |size| edited(size, |b| scattered(b, 8 << 10))),
    ("scattered edits, 1 per 512 KiB", |size| edited(size, |b| scattered(b, 512 << 10))),
    ("compressed archive, 1/10 changed", |size| {
        (one(archive(size / 65_536, 65_536, 0)), one(archive(size / 65_536, 65_536, 10)))
    }),
    ("asset package", |size| (one(package(size, false)), one(package(size, true)))),
    ("renames and duplicates", renames),
    ("many small files, 5% edited", |size| (small_files(size, false), small_files(size, true))),
    ("all new content", |size| (one(content(5, size)), one(content(6, size)))),
];
