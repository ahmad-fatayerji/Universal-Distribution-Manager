//! Add-ons and profiles.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use udm_api::{ImportPackage, JobOutcome, PackageFit, PackageInfo, PackageSource, ProfileInfo, format};
use udm_core::{Error, ErrorKind, PackageId};

use super::install;
use super::words::table;
use crate::args::{AddonCommand, ProfileCommand};
use crate::find;
use crate::report::{Failed, Report};
use crate::session::Session;

fn fit(fit: &PackageFit) -> (&'static str, &'static str) {
    match fit {
        PackageFit::Fits => ("fits", "Fits"),
        PackageFit::DoesNotFit { .. } => ("doesNotFit", "Does not fit this version"),
        PackageFit::Protected { .. } => ("protected", "Touches protected files"),
    }
}

fn package_json(package: &PackageInfo) -> Value {
    json!({
        "id": package.id.to_string(),
        "name": package.name,
        "added": package.added,
        "replaced": package.replaced,
        "removed": package.removed,
        "storedBytes": package.stored_bytes,
        "fit": fit(&package.fit).0,
    })
}

fn full(path: &Path) -> udm_core::Result<PathBuf> {
    std::path::absolute(path).map_err(Error::io("could not resolve", path))
}

pub fn addon(session: &Session, command: AddonCommand) -> Result<Report, Failed> {
    let backend = &*session.backend;
    let item_id = |typed: &str| find::item(backend, typed).map(|item| item.id);
    match command {
        AddonCommand::List { item } => {
            let packages = backend.packages(item_id(&item)?)?;
            let rows: Vec<Vec<String>> = packages
                .iter()
                .map(|p| vec![p.name.clone(), format::bytes(p.stored_bytes), fit(&p.fit).1.to_owned()])
                .collect();
            let text = if rows.is_empty() { "There are no add-ons.".to_owned() } else { table(&rows) };
            Ok(Report::new(text, json!({ "addons": packages.iter().map(package_json).collect::<Vec<_>>() })))
        }
        AddonCommand::Import { item, name, folder, copy, file, current_changes } => {
            let from = match (folder, copy, file, current_changes) {
                (Some(folder), ..) => PackageSource::Folder(full(&folder)?),
                (_, Some(copy), ..) => PackageSource::ModifiedCopy(full(&copy)?),
                (_, _, Some(file), _) => PackageSource::File(full(&file)?),
                (.., true) => PackageSource::CurrentChanges,
                _ => {
                    let message = "say where from: --folder, --copy, --file or --current-changes";
                    return Err(Error::new(ErrorKind::NotPossible, message).into());
                }
            };
            let item = item_id(&item)?;
            let request = ImportPackage { item, name, from, leave_out: Vec::new() };
            let JobOutcome::PackageImported(id) = session.run(|b| b.import_package(request))? else {
                return Err(Error::internal("an import ended without an add-on").into());
            };
            let package = find::package(backend, item, &id.to_string())?;
            let text = format!("Imported {}. It is not enabled yet.", package.name);
            Ok(Report::new(text, package_json(&package)))
        }
        AddonCommand::Export { item, addon, output } => {
            let package = find::package(backend, item_id(&item)?, &addon)?;
            session.run(|b| b.export_package(package.id, &full(&output)?))?;
            Ok(Report::done(format!("Exported {} to {}.", package.name, output.display())))
        }
        AddonCommand::Delete { item, addon } => {
            let package = find::package(backend, item_id(&item)?, &addon)?;
            backend.delete_package(package.id)?;
            Ok(Report::done(format!("Deleted {}.", package.name)))
        }
    }
}

fn profile_json(profile: &ProfileInfo) -> Value {
    let addons: Vec<Value> = profile
        .packages
        .iter()
        .map(|entry| json!({ "id": entry.package.to_string(), "enabled": entry.enabled }))
        .collect();
    json!({
        "id": profile.id.to_string(),
        "name": profile.name,
        "active": profile.is_active,
        "needsApply": profile.needs_apply,
        "addons": addons,
    })
}

pub fn profile(session: &Session, command: ProfileCommand) -> Result<Report, Failed> {
    let backend = &*session.backend;
    let item_id = |typed: &str| find::item(backend, typed).map(|item| item.id);
    match command {
        ProfileCommand::List { item } => {
            let profiles = backend.profiles(item_id(&item)?)?;
            let rows: Vec<Vec<String>> = profiles
                .iter()
                .map(|p| {
                    let state = if p.is_active { "active" } else { "" };
                    vec![p.name.clone(), format::plural(p.packages.len() as u64, "add-on", "add-ons"), state.to_owned()]
                })
                .collect();
            let text = if rows.is_empty() { "There are no profiles.".to_owned() } else { table(&rows) };
            Ok(Report::new(text, json!({ "profiles": profiles.iter().map(profile_json).collect::<Vec<_>>() })))
        }
        ProfileCommand::Create { item, name, addons } => {
            let item = item_id(&item)?;
            let addons = addons
                .iter()
                .map(|addon| find::package(backend, item, addon).map(|package| package.id))
                .collect::<udm_core::Result<Vec<PackageId>>>()?;
            let id = backend.create_profile(item, &name, &addons)?;
            let profile = find::profile(backend, item, &id.to_string())?;
            Ok(Report::new(format!("Created {}.", profile.name), profile_json(&profile)))
        }
        ProfileCommand::Set { item, profile, addons } => {
            let item = item_id(&item)?;
            let profile = find::profile(backend, item, &profile)?;
            let mut entries = Vec::new();
            for addon in &addons {
                let (addon, enabled) = addon.strip_suffix(":off").map_or((addon.as_str(), true), |a| (a, false));
                entries.push((find::package(backend, item, addon)?.id, enabled));
            }
            backend.set_profile_packages(profile.id, entries)?;
            Ok(Report::done("Saved. The files change when the profile is applied with \"profile switch\"."))
        }
        ProfileCommand::Duplicate { item, profile, name } => {
            let item = item_id(&item)?;
            let id = backend.duplicate_profile(find::profile(backend, item, &profile)?.id, &name)?;
            let copy = find::profile(backend, item, &id.to_string())?;
            Ok(Report::new(format!("Created {}.", copy.name), profile_json(&copy)))
        }
        ProfileCommand::Rename { item, profile, name } => {
            let profile = find::profile(backend, item_id(&item)?, &profile)?;
            backend.rename_profile(profile.id, &name)?;
            Ok(Report::done("Renamed."))
        }
        ProfileCommand::Delete { item, profile } => {
            let profile = find::profile(backend, item_id(&item)?, &profile)?;
            backend.delete_profile(profile.id)?;
            Ok(Report::done(format!("Deleted {}. Its add-ons stay.", profile.name)))
        }
        ProfileCommand::Switch { item, profile, choices } => {
            let item = item_id(&item)?;
            let wanted = if profile.eq_ignore_ascii_case("original") {
                None
            } else {
                Some(find::profile(backend, item, &profile)?.id)
            };
            install::profile(session, item, wanted, &choices)
        }
    }
}
