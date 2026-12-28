//! The `.udmaddon` file: a package with the content of its files.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use udm_core::codec::decode_framed;
use udm_core::package::{Package, PackageChange};
use udm_core::{BlobRef, BlobSource, ChunkRef, Error, OpContext, Result};
use udm_delta::Effort;

use crate::container::{Container, Opened};
use crate::layout::{ADDON_MAGIC, Table};
use crate::write::{ContainerWriter, Existing};

const META_MAGIC: [u8; 8] = *b"UDMAMETA";
const META_VERSION: u16 = 1;

#[derive(Serialize, Deserialize)]
struct PackageMeta<'a> {
    package: Cow<'a, Package>,
    table: Table,
}

fn chunks(package: &Package) -> impl Iterator<Item = BlobRef> + '_ {
    package
        .changes
        .iter()
        .filter_map(PackageChange::entry)
        .flat_map(|entry| &entry.chunks)
        .map(|&ChunkRef { hash, len }| BlobRef { hash, len })
}

/// Writes `package` and the content of its files to `output`, which appears
/// only when complete. Returns the size of the file.
pub fn export_package(package: &Package, blobs: &dyn BlobSource, output: &Path, ctx: &OpContext) -> Result<u64> {
    package.validate()?;
    let mut seen = HashSet::new();
    let needed: Vec<BlobRef> = chunks(package).filter(|blob| seen.insert(blob.hash)).collect();
    blobs.prepare(&needed, ctx)?;
    let mut writer = ContainerWriter::new(output, Existing::Replace)?;
    let wanted = needed.clone();
    // Where the source keeps its data is not known, so it is read in order, as
    // even a hard disk can do well.
    let table = writer.pack(
        needed,
        Effort::Balanced,
        true,
        ctx,
        || (),
        |(), range, into| {
            wanted[range].iter().try_for_each(|blob| {
                into.extend_from_slice(&blobs.read(blob)?);
                Ok(())
            })
        },
    )?;
    let meta = PackageMeta { package: Cow::Borrowed(package), table };
    writer.finish(ADDON_MAGIC, META_MAGIC, META_VERSION, &meta, 0, ctx)
}

/// An opened `.udmaddon`, and the source of its files' content. Opening it
/// installs and enables nothing.
pub struct PackageFile {
    package: Package,
    container: Container,
}

impl PackageFile {
    /// Opens an add-on from anyone and checks everything except the payload
    /// bytes, including that the content of every file is present.
    pub fn open(path: &Path) -> Result<Self> {
        let mut opened = Opened::open(path, ADDON_MAGIC)?;
        let meta = std::mem::take(&mut opened.meta);
        let meta: PackageMeta = decode_framed(META_MAGIC, META_VERSION, &meta, "add-on information")?;
        let container = opened.into_container(meta.table)?;
        let package = meta.package.into_owned();
        package.validate()?;
        if !chunks(&package).all(|blob| container.holds(&blob)) {
            return Err(Error::malformed("the add-on lacks the content of one of its files"));
        }
        Ok(Self { package, container })
    }

    pub fn package(&self) -> &Package {
        &self.package
    }

    /// Reads the whole file and checks every block and blob.
    pub fn verify(&self, ctx: &OpContext) -> Result<()> {
        self.container.verify(ctx)
    }
}

impl BlobSource for PackageFile {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.container.contains(blob)
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        self.container.read(blob)
    }
}
