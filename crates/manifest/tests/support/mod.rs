#![allow(dead_code)] // Each test binary uses its own part.

use std::path::Path;
use std::process::Command;

use udm_core::testkit::TEST_CHUNKING;
use udm_core::{OpContext, Result, TrackedScope};
use udm_manifest::{ScanCache, ScanOptions, ScanResult, scan};

pub fn scan_scoped(root: &Path, scope: &TrackedScope, cache: Option<&dyn ScanCache>) -> Result<ScanResult> {
    let scope = scope.compile()?;
    scan(root, &ScanOptions { scope: &scope, chunking: TEST_CHUNKING, cache }, &OpContext::detached())
}

pub fn scan_all(root: &Path) -> ScanResult {
    scan_scoped(root, &TrackedScope::everything(), None).unwrap()
}

/// Junctions need no special privilege, unlike symbolic links.
pub fn junction(link: &Path, target: &Path) {
    let status = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(target).output().unwrap();
    assert!(status.status.success(), "{status:?}");
}
