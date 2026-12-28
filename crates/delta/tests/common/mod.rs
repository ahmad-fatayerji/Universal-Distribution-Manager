//! A naive in-memory executor of plans, the oracle for what a plan produces.

use std::collections::BTreeMap;
use std::io::Cursor;

use udm_core::testkit::Tree;
use udm_core::{BlobSource, ContentHash, FilePlan, Manifest, Segment, UpdatePlan};

/// Applies a plan to an in-memory folder and checks every resulting file
/// against the target manifest.
pub fn rebuild(old: &Tree, plan: &UpdatePlan, target: &Manifest, blobs: &dyn BlobSource) -> Tree {
    let base = |path: &udm_core::RelPath| &old.0[path.as_str()];
    let mut files: BTreeMap<String, Vec<u8>> = old.0.clone();
    for removal in &plan.removals {
        assert_eq!(ContentHash::of(base(&removal.path)), removal.expected);
        files.remove(removal.path.as_str());
    }
    for file in &plan.files {
        let bytes = match file {
            FilePlan::CopyOf { source, .. } => base(source).clone(),
            FilePlan::Assemble { segments, .. } => {
                let mut out = Vec::new();
                for segment in segments {
                    match segment {
                        Segment::Local { source, offset, len } => {
                            out.extend_from_slice(&base(source)[*offset as usize..(offset + len) as usize]);
                        }
                        Segment::Blob(blob) => out.extend_from_slice(&blobs.read(blob).unwrap()),
                    }
                }
                out
            }
            FilePlan::Delta { path, source, source_hash, codec, delta } => {
                assert_eq!(ContentHash::of(base(source)), *source_hash);
                let mut out = Vec::new();
                let delta = blobs.read(delta).unwrap();
                let size = target.file(path).unwrap().size;
                udm_delta::decode(*codec, &mut Cursor::new(base(source)), &delta, size, &mut out).unwrap();
                out
            }
        };
        files.insert(file.path().to_string(), bytes);
    }
    for entry in &target.files {
        let bytes = &files[entry.path.as_str()];
        assert_eq!(ContentHash::of(bytes), entry.hash, "{}", entry.path);
    }
    // Empty folders are not part of a plan.
    files.retain(|path, _| !path.ends_with('/'));
    assert_eq!(files.len(), target.files.len());
    Tree(files)
}
