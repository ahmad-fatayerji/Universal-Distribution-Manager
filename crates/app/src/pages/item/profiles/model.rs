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

/// Which files of this add-on are taken from another one, and the reverse.
pub fn overlap_notes(profile: &ProfileInfo, packages: &[PackageInfo], package: PackageId) -> Vec<String> {
    let enabled = |id| profile.packages.iter().any(|e| e.package == id && e.enabled);
    profile
        .overlaps
        .iter()
        .filter(|o| enabled(o.first) && enabled(o.used))
        .filter_map(|o| {
            let files = format::plural(o.files, "file", "files");
            if o.used == package {
                Some(format!("Used instead of {} for {files}.", name_of(packages, o.first)))
            } else if o.first == package {
                Some(format!("{} is used instead of this one for {files}.", name_of(packages, o.used)))
            } else {
                None
            }
        })
        .collect()
}

/// "212 files replaced", "70 added" and "6.0 GB"
pub fn changes(package: &PackageInfo) -> Vec<String> {
    let mut parts = Vec::new();
    if package.replaced > 0 {
        parts.push(format!("{} replaced", format::plural(package.replaced, "file", "files")));
    }
    if package.added > 0 {
        parts.push(format!("{} added", format::count(package.added)));
    }
    if package.removed > 0 {
        parts.push(format!("{} removed", format::count(package.removed)));
    }
    parts.push(format::bytes(package.stored_bytes));
    parts
}

/// Why it cannot be switched on, and what to do about it. `by_update` when that is
/// news: it was in use until an update changed the files it was made for.
pub fn cannot_enable(fit: &PackageFit, by_update: bool) -> Option<String> {
    let first = |examples: &[udm_api::RelPath]| examples.first().map_or("a file", |p| p.as_str()).to_string();
    match fit {
        PackageFit::Fits => None,
        PackageFit::DoesNotFit { examples, count } => {
            let more = match count.saturating_sub(1) {
                0 => String::new(),
                more => format!(" and {}", format::plural(more, "other file", "other files")),
            };
            let what = if by_update { "Switched off by an update" } else { "Does not fit the installed version" };
            Some(format!("{what}: {}{more} changed. Add a newer copy of it, or remove it.", first(examples)))
        }
        PackageFit::Protected { examples } => {
            Some(format!("Changes protected files such as {}. It can never be switched on.", first(examples)))
        }
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{PackageFit, PackageId, RelPath};

    use super::{cannot_enable, placed};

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
        let text = cannot_enable(&unfit, true).expect("a reason");
        assert!(text.starts_with("Switched off by an update: ui/hud.xml and 2 other files changed."), "{text}");
        assert!(cannot_enable(&unfit, false).is_some_and(|text| text.starts_with("Does not fit")));
        assert_eq!(cannot_enable(&PackageFit::Fits, true), None);
    }
}
