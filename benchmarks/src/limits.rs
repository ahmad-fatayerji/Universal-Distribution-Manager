//! What the machine and the building blocks can do at best, to judge the
//! engine's own numbers by.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::Instant;

use rayon::prelude::*;
use udm_core::{ChunkingParams, ContentHash, Error, Result, chunk_reader};
use udm_delta::{Effort, compress};

use crate::data;

const BLOCK: usize = 2 << 20;

/// Best of three, in MiB/s.
fn speed(bytes: usize, mut run: impl FnMut()) -> f64 {
    let best = (0..3).map(|_| {
        let started = Instant::now();
        run();
        started.elapsed().as_secs_f64()
    });
    bytes as f64 / f64::from(1 << 20) / best.fold(f64::INFINITY, f64::min)
}

fn read_all(path: &Path) {
    let mut buffer = vec![0u8; BLOCK];
    let mut file = File::open(path).expect("just written");
    while file.read(&mut buffer).expect("readable") > 0 {}
}

/// Prints the table for a file of the caller's, or for synthetic content.
pub fn print(sample: Option<&Path>) -> Result<()> {
    let bytes = match sample {
        Some(path) => fs::read(path).map_err(Error::io("could not read", path))?,
        None => data::content(1, 256 << 20),
    };
    let dir = tempfile::tempdir().expect("a temporary folder");
    let path = dir.path().join("data");
    let write = speed(bytes.len(), || fs::write(&path, &bytes).expect("a temporary file"));
    let len = bytes.len();
    println!("| operation, MiB/s | one thread | all threads |\n| --- | ---: | ---: |");
    println!("| write a file (cached) | {write:.0} | - |");
    println!("| read a file (cached) | {:.0} | - |", speed(len, || read_all(&path)));
    let all = |work: &(dyn Fn(&[u8]) + Sync)| {
        let one = speed(len, || bytes.chunks(BLOCK).for_each(work));
        let many = speed(len, || bytes.par_chunks(BLOCK).for_each(work));
        format!("{one:.0} | {many:.0}")
    };
    println!("| BLAKE3 | {} |", all(&|b| assert_ne!(ContentHash::of(b).0[0..4], [0; 4])));
    let chunk = |b: &[u8]| {
        chunk_reader(b, ChunkingParams::DEFAULT, |e| Error::internal(e.to_string()), |_, _| Ok(())).expect("in memory")
    };
    println!("| FastCDC + BLAKE3 | {} |", all(&chunk));
    for effort in [Effort::Fast, Effort::Balanced, Effort::Maximum] {
        if effort == Effort::Maximum && len > 64 << 20 {
            continue;
        }
        let packed: Vec<_> = bytes
            .par_chunks(BLOCK)
            .map(|b| compress::compress(b, effort).expect("compresses").unwrap_or_else(|| b.to_vec()))
            .collect();
        let size: usize = packed.iter().map(Vec::len).sum();
        let speeds = all(&|b| {
            compress::compress(b, effort).expect("compresses");
        });
        println!("| compress {effort:?} to {:.1} % | {speeds} |", 100.0 * size as f64 / len as f64);
        let pairs: Vec<_> = packed.iter().zip(bytes.chunks(BLOCK)).filter(|(p, b)| p.len() < b.len()).collect();
        let raw: usize = pairs.iter().map(|(_, b)| b.len()).sum();
        let unpack = |(p, b): &(&Vec<u8>, &[u8])| {
            compress::decompress(p, b.len()).expect("unpacks");
        };
        let one = speed(raw, || pairs.iter().for_each(unpack));
        let many = speed(raw, || pairs.par_iter().for_each(unpack));
        println!("| unpack {effort:?} | {one:.0} | {many:.0} |");
    }
    Ok(())
}
