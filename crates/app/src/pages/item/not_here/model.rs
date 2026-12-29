//! What is offered for a folder that is not here, and where it could go.

use std::path::{Path, PathBuf};

use udm_api::{
    Backend, BuildId, ErrorKind, IncomingOffer, IncomingState, LibraryItem, OfferedFolder, PeerRef, SharedItem,
    VersionInfo, format,
};

use crate::flows::pick::safe_name;

/// Places for a new folder that are suggested at most.
const PLACES: usize = 3;
/// "Name 2" and so on, before another place is the better answer.
const TRIES: usize = 9;

/// What is known of the folder from others.
#[derive(Debug, Clone)]
pub struct Found {
    pub name: String,
    /// The newest offer of it.
    pub offer: Option<IncomingOffer>,
    /// Every version that can be got.
    pub versions: Vec<VersionInfo>,
    /// A folder on this PC that looks like the same.
    pub looks_like: Option<PathBuf>,
}

impl Found {
    pub fn new(item: udm_api::CollectionId, incoming: &[IncomingOffer], shared: &[SharedItem]) -> Option<Self> {
        let offers = incoming.iter().filter(|offer| offer.item == item);
        let offer = offers.max_by_key(|offer| (offer.state != IncomingState::NotNow, offer.received)).cloned();
        let shared = shared.iter().find(|shared| shared.collection == item);
        let name = offer.as_ref().map(|offer| offer.name.clone()).or_else(|| shared.map(|it| it.name.clone()))?;
        let mut versions = shared.map(|shared| shared.versions.clone()).unwrap_or_default();
        if let Some(offer) = &offer
            && !versions.iter().any(|version| version.build == offer.version.build)
        {
            versions.insert(0, offer.version.clone());
        }
        let looks_like = offer.as_ref().and_then(|offer| match &offer.folder {
            OfferedFolder::LooksLike(path) => Some(path.clone()),
            OfferedFolder::Here | OfferedFolder::NotHere => None,
        });
        let looks_like = looks_like.or_else(|| shared.and_then(|shared| shared.suggested_match.clone()));
        Some(Self { name, offer, versions, looks_like })
    }

    /// The version to begin with. Which of several is the right one is not for the
    /// app to say, unless somebody has offered one.
    pub fn first(&self) -> Option<BuildId> {
        match (&self.offer, self.versions.as_slice()) {
            (Some(offer), _) => Some(offer.version.build),
            (None, [only]) => Some(only.build),
            _ => None,
        }
    }

    pub fn version(&self, build: BuildId) -> Option<&VersionInfo> {
        self.versions.iter().find(|version| version.build == build)
    }

    /// Who can send that version.
    pub fn holders(&self, build: BuildId) -> Vec<PeerRef> {
        let mut holders: Vec<PeerRef> = Vec::new();
        let offered = self.offer.iter().filter(|offer| offer.version.build == build).map(|offer| &offer.from);
        for who in offered.chain(self.version(build).into_iter().flat_map(|version| &version.peers)) {
            if !holders.iter().any(|known| known.id == who.id) {
                holders.push(who.clone());
            }
        }
        holders
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// The folder that looks like it, with the version it has if UDM knows it.
    LooksLike(Option<String>),
    /// Made when its files come.
    New,
    /// One that was picked and has files in it.
    Existing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub path: PathBuf,
    pub kind: Kind,
    /// On its drive.
    pub free: Option<u64>,
}

impl Place {
    /// The line below the path.
    pub fn words(&self) -> String {
        match (&self.kind, self.free) {
            (Kind::LooksLike(Some(version)), _) => format!("Looks like the same folder, with {version}"),
            (Kind::LooksLike(None), _) => "Looks like the same folder".into(),
            (Kind::New, Some(free)) => format!("A new folder, {} free", format::bytes(free)),
            (Kind::New, None) => "A new folder".into(),
            (Kind::Existing, _) => "A folder with files in it. They are compared first.".into(),
        }
    }

    /// Why the version does not fit, if all of it has to come.
    pub fn shortage(&self, bytes: u64) -> Option<String> {
        let free = self.free.filter(|free| self.kind == Kind::New && *free < bytes)?;
        Some(format!("It needs {}, {} are free.", format::bytes(bytes), format::bytes(free)))
    }
}

/// The folders that new ones are put into: where most of the user's folders are.
pub fn parents(library: &[LibraryItem], else_in: Option<PathBuf>) -> Vec<PathBuf> {
    let mut parents: Vec<(PathBuf, usize)> = Vec::new();
    for parent in library.iter().filter_map(|item| item.path.parent()) {
        match parents.iter_mut().find(|(known, _)| known == parent) {
            Some((_, count)) => *count += 1,
            None => parents.push((parent.to_path_buf(), 1)),
        }
    }
    // A stable sort: the order of the library decides between equals.
    parents.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let mut parents: Vec<PathBuf> = parents.into_iter().map(|(path, _)| path).take(PLACES).collect();
    if parents.is_empty() {
        parents.extend(else_in);
    }
    parents
}

/// A folder of that name that is not there yet, or has nothing in it. Blocks.
pub fn new_in(backend: &dyn Backend, parent: &Path, name: &str) -> Option<Place> {
    let name = match safe_name(name) {
        name if name.is_empty() => "New folder".to_string(),
        name => name,
    };
    let is_free = |path: &Path| match backend.inspect_path(path) {
        Ok(found) => found.is_empty,
        Err(error) => error.kind() == ErrorKind::NotFound,
    };
    let names = std::iter::once(name.clone()).chain((2..=TRIES).map(|number| format!("{name} {number}")));
    let path = names.map(|name| parent.join(name)).find(|path| is_free(path))?;
    let free = backend.free_space(&path).ok();
    Some(Place { path, kind: Kind::New, free })
}

/// What a folder that was picked can be: the folder itself, or where the new one is
/// put. The likelier one is first. Blocks.
pub fn picked(backend: &dyn Backend, folder: &Path, name: &str) -> udm_api::Result<Vec<Place>> {
    let found = backend.inspect_path(folder)?;
    if found.is_empty {
        let free = backend.free_space(folder).ok();
        return Ok(vec![Place { path: folder.to_path_buf(), kind: Kind::New, free }]);
    }
    let itself = Place { path: folder.to_path_buf(), kind: Kind::Existing, free: None };
    let is_called_so = folder.file_name().is_some_and(|called| called.eq_ignore_ascii_case(safe_name(name)));
    Ok(match new_in(backend, folder, name) {
        Some(new) if !is_called_so && found.already_added.is_none() => vec![new, itself],
        Some(new) => vec![itself, new],
        None => vec![itself],
    })
}

/// A long path with its drive and its last name: `E:\…\Skyline Racers`.
pub fn short_path(path: &Path, longest: usize) -> String {
    let whole = path.display().to_string();
    if whole.chars().count() <= longest {
        return whole;
    }
    let (Some(root), Some(last)) = (path.ancestors().last(), path.file_name()) else { return whole };
    format!("{}…{}{}", root.display(), std::path::MAIN_SEPARATOR, last.display())
}
