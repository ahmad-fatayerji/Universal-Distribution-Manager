//! Version information for a publisher: the installed version's file list, with
//! rolling signatures of its large files so that small differences can be made
//! without the old files.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use udm_api::{JobId, JobKind, JobOutcome};
use udm_core::{CollectionId, Error, ErrorKind, Manifest, OpContext, Phase, Progress, Result};
use udm_delta::{FileSignature, SignatureSet};
use udm_platform::SafeRoot;

use super::{claims_for_others, lies_in};
use crate::Inner;
use crate::items::{self, ItemRecord};
use crate::jobs::{self, JobContext, JobSpec, Step};

/// The section of a `.udmlist` that holds the signatures.
pub(super) const SIGNATURES: &str = "signatures";
/// Smaller files travel about as cheaply without one.
const SIGNED_FROM: u64 = 256 * 1024;

pub(crate) fn export_file_list(engine: &Arc<Inner>, id: CollectionId, output: &Path) -> Result<JobId> {
    let item = items::find(engine, id)?;
    let output = std::path::absolute(output).map_err(Error::io("could not save", output))?;
    if lies_in(&output, &item.path()) {
        return Err(Error::new(ErrorKind::NotPossible, "save the version information outside the item's folder"));
    }
    let spec = JobSpec::new(JobKind::Export, &item.collection.name).about(id).folder(item.root());
    let spec = spec.retry({
        let output = output.clone();
        move |engine| export_file_list(engine, id, &output)
    });
    Ok(jobs::start(engine, spec, move |engine, job| {
        export(engine, &items::find(engine, id)?, &output, job)?;
        Ok(JobOutcome::Exported(output))
    }))
}

/// Reports what was read of all signed files together.
struct Counted<'a, R> {
    file: R,
    done: u64,
    total: u64,
    ctx: &'a OpContext,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.file.read(buffer)?;
        self.done += read as u64;
        let total_bytes = Some(self.total);
        self.ctx.report(Progress { done_bytes: self.done, total_bytes, ..Progress::new(Phase::Scanning) });
        Ok(read)
    }
}

/// Signatures of the large files that are still what the version says.
fn signatures(item: &ItemRecord, list: &Manifest, ctx: &OpContext) -> Result<SignatureSet> {
    let mut set = SignatureSet::new();
    if !item.is_present() {
        return Ok(set);
    }
    let folder = SafeRoot::open(item.root())?;
    let signed = || list.files.iter().filter(|file| file.size >= SIGNED_FROM);
    let total = signed().map(|file| file.size).sum();
    let mut before = 0;
    for file in signed() {
        ctx.check()?;
        let done = before;
        before += file.size;
        // A file that is missing or different, for example behind an add-on,
        // goes without.
        let Ok(opened) = folder.open_file(&file.path) else { continue };
        match FileSignature::compute(Counted { file: opened, done, total, ctx }, file.size, ctx) {
            Ok(signature) if signature.hash() == file.hash => set.insert(file.path.clone(), signature),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            _ => {}
        }
    }
    Ok(set)
}

fn export(engine: &Inner, item: &ItemRecord, output: &Path, job: &JobContext) -> Result<()> {
    items::check_usable(engine, item)?;
    // The version without add-ons: that is what others have.
    let list = items::base(engine, item)?
        .ok_or_else(|| Error::new(ErrorKind::NotPossible, "this folder has not been scanned yet"))?;
    let _disk = job.disk()?;
    job.plan(vec![Step::one(1.0, Phase::Scanning)]);
    let signatures = signatures(item, &list, &job.ctx)?;
    let mut sections = BTreeMap::new();
    if !signatures.is_empty() {
        let bytes = postcard::to_stdvec(&signatures).map_err(|error| Error::internal(error.to_string()))?;
        sections.insert(SIGNATURES.to_owned(), bytes);
    }
    let claims = claims_for_others(engine, item.id(), list.build_id())?;
    udm_manifest::file_list::write(output, &list, &claims, &sections)
}
