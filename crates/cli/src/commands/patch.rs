//! Offline patches and version information files.

use std::path::{Path, PathBuf};

use serde_json::json;
use udm_api::{CreatePatch, JobOutcome, PatchBase, Preset as ApiPreset, UNKNOWN_VERSION, format};
use udm_core::Error;

use super::install;
use crate::args::{PatchCommand, Preset};
use crate::find;
use crate::report::{Failed, Report};
use crate::session::Session;

fn full(path: &Path) -> udm_core::Result<PathBuf> {
    std::path::absolute(path).map_err(Error::io("could not resolve", path))
}

pub fn run(session: &Session, command: PatchCommand) -> Result<Report, Failed> {
    let backend = &*session.backend;
    match command {
        PatchCommand::Create { new, old, list, item, version, output, preset, label, notes } => {
            let base = match (old, list, item, version) {
                (Some(folder), ..) => PatchBase::OldFolder(full(&folder)?),
                (_, Some(file), ..) => PatchBase::FileList(full(&file)?),
                (_, _, Some(item), Some(version)) => {
                    let item = find::item(backend, &item)?.id;
                    let build = find::version(backend, item, &version)?.build;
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
            let request = CreatePatch { new_folder: full(&new)?, base, output: full(&output)?, preset, label, notes };
            let JobOutcome::PatchCreated(summary) = session.run(|b| b.create_patch(request))? else {
                return Err(Error::internal("creating a patch ended without a result").into());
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
            let signed = patch.publisher.map(|device| device.to_string());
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
