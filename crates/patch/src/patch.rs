//! Opening a patch and planning with it.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;
use udm_core::codec::Fields;
use udm_core::release::SignedBytes;
use udm_core::{
    BlobRef, BlobSource, BuildId, CollectionId, Error, ErrorKind, FilePlan, Manifest, OpContext, Result, Segment,
    UpdatePlan, VersionClaim,
};

use crate::container::{Container, Opened};
use crate::layout::{PATCH_MAGIC, Table};

pub(crate) const META_MAGIC: [u8; 8] = *b"UDMPMETA";
pub(crate) const META_VERSION: u16 = 1;
const MAX_CLAIMS: usize = 256;
const MAX_RELEASE_BYTES: usize = 1 << 20;

/// The metadata record of a `.udmpatch`. [`PatchFile::open`] reads it field by
/// field: what comes first limits what follows.
#[derive(Serialize)]
pub(crate) struct PatchMeta<'a> {
    pub base: BuildId,
    pub claims: Cow<'a, [VersionClaim]>,
    pub release: Option<SignedBytes>,
    pub collection: Option<CollectionId>,
    pub target: Cow<'a, Manifest>,
    pub plan: Cow<'a, UpdatePlan>,
    pub table: Table,
}

/// What a patch says about itself. Claims and the release are as received:
/// unverified statements until the caller has checked their signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchHeader {
    pub base: BuildId,
    pub target: BuildId,
    pub claims: Vec<VersionClaim>,
    pub release: Option<SignedBytes>,
    pub collection: Option<CollectionId>,
}

pub(crate) fn check_claims(claims: &[VersionClaim], base: BuildId, target: BuildId) -> Result<()> {
    if claims.len() > MAX_CLAIMS {
        return Err(Error::new(ErrorKind::LimitExceeded, "too many statements about versions"));
    }
    claims.iter().try_for_each(|claim| {
        if claim.build != base && claim.build != target {
            return Err(Error::malformed("the patch makes statements about other versions"));
        }
        claim.fact.validate()
    })
}

pub(crate) fn check_release(release: Option<&SignedBytes>) -> Result<()> {
    match release {
        Some(r) if r.payload.len() > MAX_RELEASE_BYTES || r.signature.len() != 64 => {
            Err(Error::malformed("the release information is not usable"))
        }
        _ => Ok(()),
    }
}

/// An opened `.udmpatch`, and the source of the blobs it carries.
pub struct PatchFile {
    header: PatchHeader,
    target: Manifest,
    plan: UpdatePlan,
    container: Container,
}

impl PatchFile {
    /// Opens a patch from anyone. Everything except the payload bytes is checked
    /// here, including that each instruction is complete and its data present.
    pub fn open(path: &Path) -> Result<Self> {
        let mut opened = Opened::open(path, PATCH_MAGIC)?;
        let meta = std::mem::take(&mut opened.meta);
        let mut fields = Fields::open(META_MAGIC, META_VERSION, &meta, "patch information")?;
        let base = fields.next()?;
        let claims = (0..fields.count(MAX_CLAIMS)?).map(|_| fields.next()).collect::<Result<_>>()?;
        let (release, collection) = fields.next()?;
        let target: Manifest = fields.next()?;
        target.validate()?;
        let plan = UpdatePlan::read(&mut fields, &target)?;
        let table: Table = fields.next()?;
        fields.finish()?;
        drop(meta);
        let container = opened.into_container(table)?;
        let header = PatchHeader { base, target: target.build_id(), claims, release, collection };
        check_claims(&header.claims, header.base, header.target)?;
        check_release(header.release.as_ref())?;
        check_plan(&plan, &header, &target, &container)?;
        Ok(Self { header, target, plan, container })
    }

    pub fn header(&self) -> &PatchHeader {
        &self.header
    }

    /// The version the patch produces.
    pub fn target(&self) -> &Manifest {
        &self.target
    }

    /// The instructions as they were made for [`PatchHeader::base`]: which files
    /// they build and remove. Its statistics are only the maker's claim; use
    /// [`PatchFile::plan_for`] to apply the patch.
    pub fn base_plan(&self) -> &UpdatePlan {
        &self.plan
    }

    /// The plan that turns `local` into the target with this patch: the embedded
    /// one if `local` is the expected base, an empty one if it already is the
    /// target, and otherwise a new one if local data and the patch together
    /// hold everything ([`ErrorKind::IncompatibleBase`] if they do not). The
    /// result has passed [`UpdatePlan::validate`] and carries true statistics.
    /// `local` must be a valid manifest, as every scanned or decoded one is.
    pub fn plan_for(&self, local: &Manifest) -> Result<UpdatePlan> {
        match self.planned(local)? {
            (plan, true) => Ok(plan),
            (_, false) => Err(Error::new(
                ErrorKind::IncompatibleBase,
                "this patch was made for a different version and does not contain everything yours needs",
            )),
        }
    }

    /// The same for a caller who may find data elsewhere: what neither `local`
    /// nor this patch has stays in the plan. Compare its needed blobs with
    /// [`BlobSource::contains`].
    pub fn plan_with_others(&self, local: &Manifest) -> Result<UpdatePlan> {
        self.planned(local).map(|(plan, _)| plan)
    }

    /// The best plan, and whether `local` and this patch are enough for it.
    fn planned(&self, local: &Manifest) -> Result<(UpdatePlan, bool)> {
        let for_base = local.build_id() == self.header.base;
        let (mut plan, complete) = if for_base { (self.plan.clone(), true) } else { self.replan(local)? };
        plan.validate(local, &self.target)?;
        plan.stats = udm_delta::stats(&plan, local, &self.target);
        Ok((plan, complete))
    }

    fn replan(&self, local: &Manifest) -> Result<(UpdatePlan, bool)> {
        let mut plan = udm_delta::plan(local, &self.target)?;
        let mut enough = true;
        let mut by_hash = HashMap::new();
        for file in &local.files {
            by_hash.entry(file.hash).or_insert(&file.path);
        }
        for file in &mut plan.files {
            let complete = match file {
                FilePlan::Assemble { segments, .. } => segments.iter().all(|segment| match segment {
                    Segment::Blob(blob) => self.container.holds(blob),
                    Segment::Local { .. } => true,
                }),
                _ => true,
            };
            if complete {
                continue;
            }
            // A delta of the patch still serves if its base file is here.
            let path = file.path();
            let embedded = self.plan.files.binary_search_by(|p| p.path().cmp(path)).ok();
            let delta = embedded.and_then(|at| match &self.plan.files[at] {
                FilePlan::Delta { path, source, source_hash, codec, delta } => {
                    let same = local.file(source).filter(|f| f.hash == *source_hash).map(|f| &f.path);
                    let source = same.or_else(|| by_hash.get(source_hash).copied())?.clone();
                    Some(FilePlan::Delta {
                        path: path.clone(),
                        source,
                        source_hash: *source_hash,
                        codec: *codec,
                        delta: *delta,
                    })
                }
                _ => None,
            });
            match delta {
                Some(delta) => *file = delta,
                None => enough = false,
            }
        }
        Ok((plan, enough))
    }

    /// Reads the whole file and checks every block and blob.
    pub fn verify(&self, ctx: &OpContext) -> Result<()> {
        self.container.verify(ctx)
    }
}

/// The checks of [`UpdatePlan::validate`] that need no base manifest.
fn check_plan(plan: &UpdatePlan, header: &PatchHeader, target: &Manifest, container: &Container) -> Result<()> {
    let ordered =
        plan.files.is_sorted_by(|a, b| a.path() < b.path()) && plan.removals.is_sorted_by(|a, b| a.path < b.path);
    if plan.base != header.base || plan.target != header.target || !ordered {
        return Err(Error::malformed("the patch's instructions are inconsistent"));
    }
    let present = |blob: &BlobRef| {
        if container.holds(blob) { Ok(()) } else { Err(Error::malformed("the patch lacks data that it needs")) }
    };
    for file in &plan.files {
        let entry = target
            .file(file.path())
            .ok_or_else(|| Error::malformed("the patch builds a file that is not in its version"))?;
        match file {
            FilePlan::Assemble { segments, .. } => {
                let mut total = 0u64;
                for segment in segments {
                    if let Segment::Blob(blob) = segment {
                        present(blob)?;
                    }
                    total = total.saturating_add(segment.len());
                }
                if total != entry.size {
                    return Err(Error::malformed("the patch builds a file of the wrong size"));
                }
            }
            FilePlan::Delta { delta, .. } => present(delta)?,
            FilePlan::CopyOf { .. } => {}
        }
    }
    Ok(())
}

impl BlobSource for PatchFile {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.container.contains(blob)
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        self.container.read(blob)
    }
}
