//! A profile's list of add-ons: changes to it and what to say about its entries.

use udm_api::{PackageFit, PackageId, PackageInfo, ProfileInfo, format};

/// The list as the backend takes it.
pub type Entries = Vec<(PackageId, bool)>;

pub fn entries(profile: &ProfileInfo) -> Entries {
    profile.packages.iter().map(|entry| (entry.package, entry.enabled)).collect()
}

/// Moves an add-on to the place `to`; the others keep their order.
pub fn placed(mut list: Entries, package: PackageId, to: usize) -> Entries {
    if let Some(from) = list.iter().position(|(id, _)| *id == package).filter(|_| to < list.len()) {
        let entry = list.remove(from);
        list.insert(to, entry);
    }
    list
}

fn name_of(packages: &[PackageInfo], id: PackageId) -> &str {
    packages.iter().find(|p| p.id == id).map_or("another add-on", |p| p.name.as_str())
}

/// Which files of this add-on are not used, because another one changes them too.
/// Said on this one only: nothing is missing from the other.
pub fn overlap_note(profile: &ProfileInfo, packages: &[PackageInfo], package: PackageId) -> Option<String> {
    let enabled = |id| profile.packages.iter().any(|e| e.package == id && e.enabled);
    let lost = profile.overlaps.iter().find(|o| o.first == package && enabled(o.first) && enabled(o.used))?;
    let come = if lost.files == 1 { "comes" } else { "come" };
    Some(format!(
        "{} {come} from {} instead",
        format::plural(lost.files, "file", "files"),
        name_of(packages, lost.used)
    ))
}

/// "212 files replaced", "70 added" and "6.0 GB": the first number says of what.
pub fn changes(package: &PackageInfo) -> Vec<String> {
    let counts = [(package.replaced, "replaced"), (package.added, "added"), (package.removed, "removed")];
    let mut parts: Vec<String> = Vec::new();
    for (count, what) in counts.into_iter().filter(|(count, _)| *count > 0) {
        let count = if parts.is_empty() { format::plural(count, "file", "files") } else { format::count(count) };
        parts.push(format!("{count} {what}"));
    }
    parts.push(format::bytes(package.stored_bytes));
    parts
}

/// Why it cannot be switched on, and what to do about it. `by_update` when that is
/// news: it was in use until an update changed the files it was made for.
pub fn cannot_enable(fit: &PackageFit, by_update: bool) -> Option<&'static str> {
    match fit {
        PackageFit::Fits => None,
        PackageFit::DoesNotFit { .. } if by_update => Some("Switched off by an update, because it no longer fits"),
        PackageFit::DoesNotFit { .. } => Some("Does not fit the installed version"),
        PackageFit::Protected { .. } => Some("Changes protected files and can never be switched on"),
    }
}

/// Which files are the reason: "ui/hud.xml and 2 other files changed"
pub fn changed_files(fit: &PackageFit) -> Option<String> {
    let first = |examples: &[udm_api::RelPath]| examples.first().map_or("a file", |p| p.as_str()).to_string();
    match fit {
        PackageFit::Fits => None,
        PackageFit::DoesNotFit { examples, count } => {
            let more = match count.saturating_sub(1) {
                0 => String::new(),
                more => format!(" and {}", format::plural(more, "other file", "other files")),
            };
            Some(format!("{}{more} changed", first(examples)))
        }
        PackageFit::Protected { examples } => Some(format!("{} is protected", first(examples))),
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{PackageFit, PackageId, RelPath};

    use super::{cannot_enable, changed_files, placed};

    #[test]
    fn moving_keeps_the_order_of_the_others() {
        let (a, b, c) = (PackageId::new(), PackageId::new(), PackageId::new());
        let list = vec![(a, true), (b, false), (c, true)];
        assert_eq!(placed(list.clone(), a, 2), vec![(b, false), (c, true), (a, true)]);
        assert_eq!(placed(list.clone(), c, 0), vec![(c, true), (a, true), (b, false)]);
        assert_eq!(placed(list.clone(), b, 1), list);
        // Neither a place that does not exist nor an unknown add-on changes it.
        assert_eq!(placed(list.clone(), a, 3), list);
        assert_eq!(placed(list.clone(), PackageId::new(), 0), list);
    }

    #[test]
    fn an_add_on_that_cannot_be_used_says_why() {
        let file = |name: &str| RelPath::parse(name).expect("valid");
        let unfit = PackageFit::DoesNotFit { examples: vec![file("ui/hud.xml")], count: 3 };
        assert!(cannot_enable(&unfit, true).is_some_and(|text| text.starts_with("Switched off by an update")));
        assert_eq!(changed_files(&unfit).as_deref(), Some("ui/hud.xml and 2 other files changed"));
        assert!(cannot_enable(&unfit, false).is_some_and(|text| text.starts_with("Does not fit")));
        assert_eq!(cannot_enable(&PackageFit::Fits, true), None);
    }
}
