//! Offline patches and version information files.

use std::path::{Path, PathBuf};

use serde_json::json;
use udm_api::{
    BuildId, CollectionId, CreatePatch, JobOutcome, PatchBase, PatchTarget, Preset as ApiPreset, UNKNOWN_VERSION,
    format,
};
use udm_core::{Error, ErrorKind};

use super::install;
use crate::args::{NewPatch, PatchCommand, Preset};
use crate::find;
use crate::report::{Failed, Report};
use crate::session::Session;

fn full(path: &Path) -> udm_core::Result<PathBuf> {
    std::path::absolute(path).map_err(Error::io("could not resolve", path))
}

pub fn run(session: &Session, command: PatchCommand) -> Result<Report, Failed> {
    let backend = &*session.backend;
    match command {
        PatchCommand::Create(args) => {
            let NewPatch { new, new_item, new_version, old, list, item, version, output, preset, label, notes } = *args;
            let known = |item: &str, version: &str| -> udm_core::Result<(CollectionId, BuildId)> {
                let item = find::item(backend, item)?.id;
                let build = find::version(backend, item, version)?.build;
                Ok((item, build))
            };
            let new = match (new, new_item.as_ref().or(item.as_ref()), &new_version) {
                (Some(folder), ..) => PatchTarget::Folder(full(&folder)?),
                (None, Some(item), Some(version)) => {
                    let (item, build) = known(item, version)?;
                    PatchTarget::KnownVersion { item, build }
                }
                _ => {
                    let message = "say whose version is the new one with --new-item";
                    return Err(Error::new(ErrorKind::NotPossible, message).into());
                }
            };
            let base = match (old, list, &item, &version) {
                (Some(folder), ..) => PatchBase::OldFolder(full(&folder)?),
                (_, Some(file), ..) => PatchBase::FileList(full(&file)?),
                (_, _, Some(item), Some(version)) => {
                    let (item, build) = known(item, version)?;
                    PatchBase::KnownVersion { item, build }
                }
                // The command line parser requires one of them.
                _ => return Err(Error::internal("no base for the patch").into()),
            };
            let preset = match preset {
                Preset::Fast => ApiPreset::Fast,
                Preset::Balanced => ApiPreset::Balanced,
                Preset::Smallest => ApiPreset::MaximumSavings,
            };
            let request = CreatePatch { new, base, output: full(&output)?, preset, label, notes };
            let summary = match session.run(|b| b.create_patch(request))? {
                JobOutcome::PatchCreated(summary) => summary,
                JobOutcome::NothingToPatch => {
                    let text = "Both are the same version, so there is nothing to put into a patch.";
                    return Ok(Report::new(text.to_owned(), json!({ "nothingToPatch": true })));
                }
                _ => return Err(Error::internal("creating a patch ended without a result").into()),
            };
            let text = format!(
                "Created {}: {} instead of {}, {} changed.",
                summary.path.display(),
                format::bytes(summary.patch_bytes),
                format::bytes(summary.full_size),
                format::plural(summary.changed_files, "file", "files"),
            );
            let json = json!({
                "path": summary.path,
                "patchBytes": summary.patch_bytes,
                "fullSize": summary.full_size,
                "changedFiles": summary.changed_files,
            });
            Ok(Report::new(text, json))
        }
        PatchCommand::Inspect { file } => {
            let patch = backend.inspect_patch(&full(&file)?)?;
            let items = backend.library()?;
            let matches: Vec<&str> =
                items.iter().filter(|item| patch.matches.contains(&item.id)).map(|item| item.name.as_str()).collect();
            let signed = patch.publisher.map(|device| match device.name.is_empty() {
                true => device.id.to_string(),
                false => device.name,
            });
            let text = format!(
                "{}\n  from: {}\n  to:   {}\n  Size: {} (complete version: {})\n  Files: {} added, {} changed, {} removed, {} moved\n  Signed by: {}\n  Fits: {}",
                patch.label.as_deref().unwrap_or(UNKNOWN_VERSION),
                find::short(patch.from_build),
                find::short(patch.to_build),
                format::bytes(patch.patch_bytes),
                format::bytes(patch.full_size),
                patch.added,
                patch.modified,
                patch.removed,
                patch.moved,
                signed.as_deref().unwrap_or("not signed"),
                if matches.is_empty() { "nothing in the library as it is now".to_owned() } else { matches.join(", ") },
            );
            let json = json!({
                "label": patch.label,
                "notes": patch.notes,
                "publisher": signed,
                "from": patch.from_build.to_string(),
                "to": patch.to_build.to_string(),
                "patchBytes": patch.patch_bytes,
                "fullSize": patch.full_size,
                "added": patch.added,
                "modified": patch.modified,
                "removed": patch.removed,
                "moved": patch.moved,
                "matches": matches,
            });
            Ok(Report::new(text, json))
        }
        PatchCommand::Apply { file, to, choices } => install::patch(session, &file, &to, &choices),
    }
}

pub fn export_list(session: &Session, item: &str, output: &Path) -> Result<Report, Failed> {
    let item = find::item(&*session.backend, item)?;
    session.run(|b| b.export_file_list(item.id, &full(output)?))?;
    Ok(Report::done(format!("Wrote the version information of {} to {}.", item.name, output.display())))
}
