//! Planning, packing and opening with very large manifests, without any file
//! content behind them.

use std::time::Instant;

use udm_core::{
    ChunkRef, ChunkingParams, ContentHash, FileAttributes, FileEntry, Manifest, OpContext, RelPath, Result,
};
use udm_delta::{Effort, OldData};
use udm_patch::{PatchFile, PatchInputs, create};
use udm_platform::SafeRoot;

use crate::remove_previous;

/// `files` files of `chunks` chunks each. With `changed > 0`, one chunk in
/// `changed` differs from the version made with 0.
fn version(files: usize, chunks: usize, changed: usize) -> Result<Manifest> {
    let entries = (0..files)
        .map(|file| {
            let chunks: Vec<_> = (0..chunks)
                .map(|chunk| {
                    let number = file * chunks + chunk;
                    let generation = usize::from(changed > 0 && number.is_multiple_of(changed));
                    let hash = ContentHash::of(&[number.to_le_bytes(), generation.to_le_bytes()].concat());
                    ChunkRef { hash, len: 65_536 }
                })
                .collect();
            let joined: Vec<u8> = chunks.iter().flat_map(|c| c.hash.0).collect();
            Ok(FileEntry {
                path: RelPath::parse(&format!("content/area {:03}/f{file:07}.asset", file % 1000))?,
                size: chunks.len() as u64 * 65_536,
                hash: ContentHash::of(&joined),
                attributes: FileAttributes::default(),
                chunks,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Manifest::new(ChunkingParams::DEFAULT, entries, Vec::new())
}

/// Prints how long each step takes for `files` files of `chunks` chunks.
pub fn print(files: usize, chunks: usize) -> Result<()> {
    let (base, target) = (version(files, chunks, 0)?, version(files, chunks, 50)?);
    let timed = |name: &str, run: &mut dyn FnMut() -> Result<()>| {
        let mut best = f64::INFINITY;
        for _ in 0..3 {
            let started = Instant::now();
            run()?;
            best = best.min(started.elapsed().as_secs_f64());
        }
        println!("| {name} | {best:.3} |");
        Ok::<_, udm_core::Error>(())
    };
    println!("{files} files of {chunks} chunks, one chunk in 50 changed\n\n| step | s |\n| --- | ---: |");
    timed("validate a manifest", &mut || target.validate())?;
    timed("build id", &mut || {
        target.build_id();
        Ok(())
    })?;
    let mut plan = None;
    timed("plan", &mut || {
        plan = Some(udm_delta::plan(&base, &target)?);
        Ok(())
    })?;
    let plan = plan.expect("just made");
    timed("validate the plan", &mut || plan.validate(&base, &target))?;

    // Equal versions need no content, so this is the cost of the metadata.
    let dir = tempfile::tempdir().expect("a temporary folder");
    let path = dir.path().join("update.udmpatch");
    let no_files = SafeRoot::open(dir.path())?;
    let mut bytes = 0;
    timed("create a patch without content", &mut || {
        remove_previous(&path)?;
        let inputs = PatchInputs {
            base: &target,
            target: &target,
            target_files: &no_files,
            old: OldData::None,
            effort: Effort::Balanced,
            claims: Vec::new(),
            release: None,
            collection: None,
        };
        bytes = create(inputs, &path, &OpContext::detached())?.bytes;
        Ok(())
    })?;
    timed("open it", &mut || PatchFile::open(&path).map(|_| ()))?;
    let patch = PatchFile::open(&path)?;
    timed("plan with it", &mut || patch.plan_for(&target).map(|_| ()))?;
    println!("\nThe patch, which is only metadata, has {:.1} MiB.", bytes as f64 / f64::from(1 << 20));
    Ok(())
}
