//! What Home lists and says about each folder, decided apart from how it is
//! drawn.

use udm_api::{
    BuildId, CollectionId, IncomingOffer, IncomingState, ItemDetail, ItemStatus, JobInfo, JobKind, JobState,
    LibraryItem, OfferId, PeerRef, Presence, Relationship, UNKNOWN_VERSION, UpdateSource, VersionInfo, peer_names,
};

use crate::pages::friend_lines::{getting, on_home};
use crate::pages::item::{Doing, files_here, is_change, is_for, is_own_writing, verbs};
use crate::store::People;

/// Longer names of versions do not fit on the button.
const BUTTON_NAME: usize = 14;
/// Folders that are not here with a row of their own, at most.
const NOT_HERE: usize = 3;

/// Indices of the folders that match the search: what waits for a decision
/// first, then the most recently opened, then those never opened, the latest
/// change first.
pub fn order(items: &[LibraryItem], recent: &[CollectionId], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let mut shown: Vec<usize> = (0..items.len())
        .filter(|&at| {
            let item = &items[at];
            query.is_empty()
                || item.name.to_lowercase().contains(&query)
                || item.path.to_string_lossy().to_lowercase().contains(&query)
        })
        .collect();
    let opened: std::collections::HashMap<_, _> = recent.iter().enumerate().map(|(at, id)| (*id, at)).collect();
    shown.sort_by_cached_key(|&at| {
        let item = &items[at];
        let place = opened.get(&item.id).copied().unwrap_or(usize::MAX);
        (!is_urgent(item), place, std::cmp::Reverse(item.last_changed), item.name.to_lowercase())
    });
    shown
}

/// It waits for a decision.
pub fn is_urgent(item: &LibraryItem) -> bool {
    matches!(item.status, ItemStatus::NeedsRecovery | ItemStatus::Missing)
}

/// What the pages know beside the library.
#[derive(Default)]
pub struct World<'a> {
    /// The versions of the folder, once they are read.
    pub versions: &'a [VersionInfo],
    /// `None` while there is nobody to say something about.
    pub people: Option<&'a People>,
    /// Offers whose end was already seen on the page of their folder.
    pub seen: &'a [OfferId],
    /// What has changed in the folder, once that is read.
    pub changed: Option<&'a Changed>,
}

/// Why a folder is not as it was recorded. A launcher is only named where it says
/// so itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Changed {
    UpdatedBy(String),
    /// A program has only written what it writes for itself, which is no news.
    OwnFiles,
    Files,
}

impl Changed {
    pub fn of(detail: &ItemDetail) -> Self {
        match detail.changes.as_ref().and_then(|changes| changes.updated_by.clone()) {
            Some(launcher) => Self::UpdatedBy(launcher),
            None if is_own_writing(detail) => Self::OwnFiles,
            None => Self::Files,
        }
    }
}

/// The one thing to do from a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// `label` is for the button, `name` is all of what it stands for.
    Get {
        source: UpdateSource,
        label: String,
        name: String,
        /// The label without the name of the version.
        short: &'static str,
    },
    /// The page of that folder says first where it goes.
    Choose {
        item: CollectionId,
        label: String,
        name: String,
    },
    /// The update that was interrupted.
    Recover,
    Find,
}

impl Action {
    pub fn label(&self) -> &str {
        match self {
            Self::Get { label, .. } | Self::Choose { label, .. } => label,
            Self::Recover | Self::Find => "",
        }
    }

    /// Without the name of the version on the button.
    pub fn short(mut self) -> Self {
        match &mut self {
            Self::Get { label, short, .. } => *label = (*short).into(),
            Self::Choose { label, .. } => *label = "Get it…".into(),
            Self::Recover | Self::Find => {}
        }
        self
    }

    /// Says to a screen reader whose version it is, which stands beside it.
    pub fn from(mut self, who: &str) -> Self {
        if let Self::Get { name, .. } | Self::Choose { name, .. } = &mut self {
            name.push_str(&format!(" from {who}"));
        }
        self
    }
}

/// Who a row is about, at its right.
#[derive(Debug, Clone)]
pub enum Who {
    /// Whose version the button gets.
    Has(PeerRef),
    /// Nobody who has it can be reached.
    Offline(PeerRef),
    /// Gets this folder's version from here: how much of how much.
    Gets(PeerRef, u64, u64),
}

/// What a row says.
#[derive(Debug, Clone)]
pub struct Said {
    pub second: String,
    /// A dot in front of it: something waits for a decision.
    pub urgent: bool,
    pub action: Option<Action>,
    pub who: Option<Who>,
    /// The version that could come next, for the chain.
    pub next: Option<BuildId>,
}

impl Said {
    /// A change that was asked for here is compared first.
    pub fn comparing() -> Self {
        Self::quiet("Comparing")
    }

    fn quiet(second: impl Into<String>) -> Self {
        Self { second: second.into(), urgent: false, action: None, who: None, next: None }
    }

    fn waits(second: &str, action: Action) -> Self {
        Self { urgent: true, action: Some(action), ..Self::quiet(second) }
    }
}

/// A version that could come next, and who has it.
struct Coming<'a> {
    build: BuildId,
    title: Option<&'a str>,
    relationship: Relationship,
    from: Vec<&'a PeerRef>,
    /// The folder it is offered for, if this one only looks like it.
    elsewhere: Option<CollectionId>,
    /// All of it is on this PC.
    here: bool,
}

/// What is offered for a folder and not older. An older one is not announced here,
/// nor one that was answered with *Not now*: both are on the folder's page.
fn coming<'a>(item: &'a LibraryItem, world: &World<'a>) -> Option<Coming<'a>> {
    let is_older = |relationship| matches!(relationship, Relationship::Older(_) | Relationship::Same);
    let known = |build: BuildId| world.versions.iter().find(|version| version.build == build);
    let has = |build: BuildId| known(build).is_some_and(|version| version.is_current);
    let offers = world.people.map_or(&[][..], |people| &people.incoming);
    let order = |offer: &IncomingOffer| {
        known(offer.version.build).map_or(offer.version.relationship, |version| version.relationship)
    };
    let offered = offers.iter().filter(|offer| {
        let is_open = matches!(offer.state, IncomingState::Open | IncomingState::Getting);
        is_open && is_for(offer, item) && !is_older(order(offer)) && !has(offer.version.build)
    });
    if let Some(offer) = offered.max_by_key(|offer| offer.received) {
        let known = known(offer.version.build);
        let others = known.into_iter().flat_map(|version| &version.peers).filter(|peer| peer.id != offer.from.id);
        return Some(Coming {
            build: offer.version.build,
            title: offer.version.title.as_deref(),
            relationship: order(offer),
            from: std::iter::once(&offer.from).chain(others).collect(),
            elsewhere: (offer.item != item.id).then_some(offer.item),
            here: known.is_some_and(files_here),
        });
    }
    let ItemStatus::OtherVersionAvailable { version, relationship, .. } = &item.status else { return None };
    let turned_down = |offer: &IncomingOffer| {
        offer.item == item.id && offer.version.build == version.build && offer.state == IncomingState::NotNow
    };
    let known = known(version.build);
    let here = known.is_some_and(files_here);
    // Without anybody there is nobody to get it from.
    if is_older(*relationship) || offers.iter().any(turned_down) || (world.people.is_none() && !here) {
        return None;
    }
    Some(Coming {
        build: version.build,
        title: version.title.as_deref(),
        relationship: *relationship,
        from: known.into_iter().flat_map(|version| &version.peers).collect(),
        elsewhere: None,
        here,
    })
}

/// The button for a version: its name if that fits, and all of it for a screen
/// reader.
fn get_words((verb, alone): (&str, &str), title: Option<&str>) -> (String, String) {
    let name = format!("{verb} {}", title.unwrap_or("it"));
    match title {
        Some(title) if title.chars().count() <= BUTTON_NAME => (name.clone(), name),
        _ => (alone.into(), name),
    }
}

/// The right side of a row: who has the version, and the way to get it.
fn offer_of(item: &LibraryItem, coming: Coming) -> (Option<Who>, Option<Action>) {
    let nearest = coming.from.iter().find(|peer| peer.presence != Presence::Offline).or(coming.from.first());
    if !coming.here
        && let Some(peer) = nearest
        && peer.presence == Presence::Offline
    {
        return (Some(Who::Offline((*peer).clone())), None);
    }
    let action = match coming.elsewhere {
        Some(item) => {
            // Its page comes first.
            let (label, name) = get_words(verbs(Relationship::Unknown, false), coming.title);
            Action::Choose { item, label: format!("{label}…"), name }
        }
        None => {
            let words = verbs(coming.relationship, coming.here);
            let (label, name) = get_words(words, coming.title);
            let source = UpdateSource::Version { item: item.id, build: coming.build };
            Action::Get { source, label, name, short: words.1 }
        }
    };
    (nearest.filter(|_| !coming.here).map(|peer| Who::Has((*peer).clone())), Some(action))
}

/// What running work is called in a row: "Getting V1.4.2 from Robin".
fn doing(item: &LibraryItem, job: &JobInfo, world: &World) -> String {
    if matches!(job.state, JobState::Paused(_)) {
        return "Paused".into();
    }
    if matches!(job.state, JobState::Queued) {
        return "Waiting".into();
    }
    let to = job.update.as_ref().map(|update| &update.to).filter(|_| is_change(job.kind));
    let Some(to) = to else { return named(job.kind).into() };
    let version = world.versions.iter().find(|version| version.build == to.build);
    let title = to.title.as_deref();
    match Doing::of(job, version) {
        Doing::Getting => {
            let offers = world.people.map_or(&[][..], |people| &people.incoming);
            let offer = offers.iter().find(|offer| is_for(offer, item) && offer.version.build == to.build);
            let from = match (offer, version) {
                (Some(offer), _) => peer_names(std::slice::from_ref(&offer.from)),
                (None, Some(version)) => peer_names(&version.peers),
                (None, None) => String::new(),
            };
            let what = format!("Getting {}", title.unwrap_or("a version"));
            if from.is_empty() { what } else { format!("{what} from {from}") }
        }
        Doing::GoingBack => format!("Going back to {}", title.unwrap_or("an earlier version")),
        Doing::Restoring => format!("Restoring {}", title.unwrap_or("the files")),
        Doing::AddOns => "Changing the add-ons".into(),
        Doing::Changing => match title {
            Some(title) => format!("Changing to {title}"),
            None => named(job.kind).into(),
        },
    }
}

/// Work without a version to name.
fn named(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Scan => "Reading files",
        JobKind::Check => "Checking files",
        JobKind::Preview => "Comparing",
        JobKind::Download => "Getting a version",
        JobKind::Upload => "Sending",
        JobKind::InstallPatch => "Applying a patch",
        JobKind::SwitchVersion => "Changing the version",
        JobKind::SwitchProfile => "Changing the add-ons",
        JobKind::CreatePatch => "Creating a patch",
        JobKind::ImportPackage => "Adding an add-on",
        JobKind::Share => "Getting ready to offer",
        JobKind::Recovery => "Finishing an update",
        JobKind::Export => "Saving a version file",
        _ => "Working",
    }
}

/// Who is getting the installed version from here, and how far that is.
fn sending(item: &LibraryItem, job: Option<&JobInfo>, world: &World) -> Option<(PeerRef, u64, u64)> {
    let told = item.version.as_ref().zip(world.people);
    let told = told.and_then(|(version, people)| getting(item.id, version.build, &people.offers));
    told.or_else(|| {
        // Somebody who follows the folder gets it without an offer.
        let job = job.filter(|job| job.kind == JobKind::Upload)?;
        let (JobState::Running(live) | JobState::Paused(live)) = &job.state else { return None };
        Some((job.person.clone()?, live.progress.done_bytes, live.progress.total_bytes?))
    })
}

/// What the row of a folder says while `job` runs for it, or while nothing does.
pub fn said(item: &LibraryItem, job: Option<&JobInfo>, world: &World) -> Said {
    let installed = item.version.as_ref().map(|version| version.title.as_deref().unwrap_or(UNKNOWN_VERSION));
    match &item.status {
        ItemStatus::NeedsRecovery => return Said::waits("Update interrupted", Action::Recover),
        ItemStatus::Missing => return Said::waits("Not found", Action::Find),
        _ => {}
    }
    let own = job.filter(|job| job.kind != JobKind::Upload);
    if let Some(job) = own {
        return Said::quiet(doing(item, job, world));
    }
    let with = |more: &str| match installed {
        Some(name) => format!("{name}, {more}"),
        None => {
            let mut letters = more.chars();
            letters.next().map(char::to_uppercase).into_iter().flatten().chain(letters).collect()
        }
    };
    let news = || {
        let version = item.version.as_ref()?;
        on_home(item.id, version.build, &world.people?.offers, world.seen)
    };
    if let Some((who, done, total)) = sending(item, job, world) {
        let second = with(&news().unwrap_or_else(|| format!("sending to {}", who.name)));
        return Said { who: Some(Who::Gets(who, done, total)), ..Said::quiet(second) };
    }
    if item.status == ItemStatus::Preparing {
        return Said::quiet("Not read yet");
    }
    let changed = world.changed.filter(|_| item.status == ItemStatus::ChangedLocally);
    let second = match (changed, news()) {
        (Some(Changed::UpdatedBy(launcher)), _) => with(&format!("updated by {launcher}")),
        (Some(Changed::Files), _) => with("files changed"),
        (_, Some(news)) => with(&news),
        _ if installed.is_none() && item.file_count == 0 => "Nothing downloaded yet".into(),
        _ => installed.unwrap_or(UNKNOWN_VERSION).into(),
    };
    let coming = coming(item, world);
    let next = coming.as_ref().map(|coming| coming.build);
    let (who, action) = coming.map_or((None, None), |coming| offer_of(item, coming));
    Said { who, action, next, ..Said::quiet(second) }
}

/// Folders that friends offer and that are not on this PC, the newest offer
/// first. A friend who offers a hundred of them does not fill the page.
pub fn not_here<'a>(offers: &'a [IncomingOffer], library: &[LibraryItem], query: &str) -> Vec<&'a IncomingOffer> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<&IncomingOffer> = Vec::new();
    let mut open: Vec<_> = offers
        .iter()
        .filter(|offer| matches!(offer.state, IncomingState::Open | IncomingState::Getting))
        .filter(|offer| !library.iter().any(|item| is_for(offer, item)))
        .filter(|offer| offer.name.to_lowercase().contains(&query))
        .collect();
    open.sort_by_key(|offer| std::cmp::Reverse(offer.received));
    for offer in open {
        if !found.iter().any(|known| known.item == offer.item) {
            found.push(offer);
        }
    }
    found.truncate(NOT_HERE);
    found
}

/// What the row of such a folder says.
pub fn said_of_offer(offer: &IncomingOffer) -> Said {
    let second = format!("{}, not on this PC yet", offer.version.title());
    let next = Some(offer.version.build);
    if offer.from.presence == Presence::Offline {
        return Said { who: Some(Who::Offline(offer.from.clone())), next, ..Said::quiet(second) };
    }
    let name = format!("Get {}", offer.version.title.as_deref().unwrap_or("it"));
    let action = Action::Choose { item: offer.item, label: "Get it…".into(), name };
    Said { who: Some(Who::Has(offer.from.clone())), action: Some(action), next, ..Said::quiet(second) }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use udm_api::{
        Audience, Backend as _, BuildId, CalendarDate, CollectionId, DateKind, DateLabel, DeviceId, GroupId,
        IncomingOffer, IncomingState, ItemStatus, LibraryItem, Offer, OfferId, OfferState, OfferedTo, PeerRef,
        Presence, VersionInfo, VersionLabel,
    };
    use udm_core::version::RelationBasis;

    use super::{Action, Changed, People, Relationship, Who, World, not_here, order, said};
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    fn item(name: &str, changed: i64) -> LibraryItem {
        LibraryItem {
            id: CollectionId::new(),
            name: name.into(),
            path: PathBuf::from(format!("D:/Stuff/{name}")),
            status: ItemStatus::Ready,
            version: None,
            size: 1,
            file_count: 1,
            history_bytes: 0,
            active_profile: None,
            shared_with: 0,
            origin: None,
            active_job: None,
            last_changed: changed,
        }
    }

    fn label(title: Option<&str>) -> VersionLabel {
        let date = DateLabel {
            kind: DateKind::Shared,
            date: CalendarDate::new(2026, 1, 1).expect("a date"),
            confidence: None,
        };
        VersionLabel { build: BuildId([1; 32]), title: title.map(Into::into), date }
    }

    #[test]
    fn what_waits_for_a_decision_comes_first_then_the_opened_ones() {
        let mut items = [item("old", 1), item("new", 9), item("seen", 2), item("just", 0)];
        let recent = [items[3].id, items[2].id];
        assert_eq!(order(&items, &recent, ""), [3, 2, 1, 0]);
        assert_eq!(order(&items, &recent, "stuff/ne"), [1]);
        items[0].status = ItemStatus::Missing;
        assert_eq!(order(&items, &recent, ""), [0, 3, 2, 1]);
    }

    fn peer(n: u8, name: &str, presence: Presence) -> PeerRef {
        PeerRef { id: DeviceId([n; 32]), name: name.into(), presence }
    }

    fn sent(item: &LibraryItem, people: &[(&str, OfferState)], group: bool) -> Offer {
        let to = |(n, (name, state)): (usize, &(&str, OfferState))| OfferedTo {
            who: peer(n as u8 + 1, name, Presence::Direct),
            state: *state,
            heard: None,
        };
        let audience = match group {
            true => vec![Audience::Group { id: GroupId::new(), name: "Friday Crew".into() }],
            false => vec![Audience::Friend { id: DeviceId([1; 32]), name: people[0].0.into() }],
        };
        Offer {
            id: OfferId::new(),
            item: item.id,
            name: item.name.clone(),
            version: item.version.clone().expect("installed"),
            available: true,
            audience,
            invitation: None,
            text: None,
            made: 0,
            people: people.iter().enumerate().map(to).collect(),
        }
    }

    /// The offers that the sample world starts with.
    fn received() -> Vec<IncomingOffer> {
        DemoBackend::manual(DemoState::Full).incoming_offers().expect("offers")
    }

    #[test]
    fn a_row_says_its_version_and_what_is_not_normal() {
        let nobody = World::default();
        let mut folder = item("x", 0);
        assert_eq!(said(&folder, None, &nobody).second, "Unknown version");
        folder.version = Some(label(Some("V2")));
        let plain = said(&folder, None, &nobody);
        assert_eq!((plain.second.as_str(), plain.urgent, plain.action), ("V2", false, None));
        folder.status = ItemStatus::ChangedLocally;
        folder.origin = Some("Steam".into());
        let line = |changed: Option<Changed>| {
            said(&folder, None, &World { changed: changed.as_ref(), ..World::default() }).second
        };
        assert_eq!(line(None), "V2", "nothing is said before it is known");
        assert_eq!(line(Some(Changed::Files)), "V2, files changed");
        assert_eq!(line(Some(Changed::UpdatedBy("Steam".into()))), "V2, updated by Steam");
        assert_eq!(line(Some(Changed::OwnFiles)), "V2", "it has only been played");
        folder.status = ItemStatus::NeedsRecovery;
        assert_eq!(said(&folder, None, &nobody).action, Some(Action::Recover));
        assert!(said(&folder, None, &nobody).urgent);
    }

    #[test]
    fn what_became_of_an_offer_is_said_until_the_folder_was_opened() {
        let mut folder = item("x", 0);
        folder.version = Some(label(Some("V2")));
        let line = |people: &[(&str, OfferState)], group: bool, was_seen: bool| {
            let offer = sent(&folder, people, group);
            let seen = if was_seen { vec![offer.id] } else { Vec::new() };
            let people = People { offers: vec![offer], ..People::default() };
            said(&folder, None, &World { people: Some(&people), seen: &seen, ..World::default() }).second
        };
        use OfferState::{Getting, HasIt, NotNow, NotReached, Offered};
        assert_eq!(line(&[("Robin", Offered)], false, true), "V2, offered to Robin");
        assert_eq!(line(&[("Sam", NotReached)], false, true), "V2, waits for Sam");
        let some = Getting { done_bytes: 1, total_bytes: 2 };
        assert_eq!(line(&[("Robin", some)], false, true), "V2, Robin is getting it");
        let crew = [("Robin", HasIt), ("Alex", some), ("Kim", Offered)];
        assert_eq!(line(&crew, true, true), "V2, 1 of 3 have it");
        assert_eq!(line(&[("Robin", Offered), ("Alex", Offered)], true, true), "V2, nobody has it yet");
        // What has ended is news once.
        assert_eq!(line(&[("Robin", HasIt)], false, false), "V2, Robin has it too");
        assert_eq!(line(&[("Robin", NotNow)], false, false), "V2, Robin said not now");
        assert_eq!(line(&[("Robin", HasIt), ("Alex", HasIt)], true, false), "V2, all 2 have it");
        assert_eq!(line(&[("Robin", HasIt)], false, true), "V2");
        // An offer of another version is not about this one.
        let mut offer = sent(&folder, &[("Robin", Offered)], false);
        offer.version.build = BuildId([9; 32]);
        let people = People { offers: vec![offer], ..People::default() };
        assert_eq!(said(&folder, None, &World { people: Some(&people), ..World::default() }).second, "V2");
    }

    #[test]
    fn only_an_offer_that_is_not_older_has_a_button() {
        let people = People::default();
        let world = World { people: Some(&people), ..World::default() };
        let mut folder = item("x", 0);
        folder.version = Some(label(Some("V2")));
        let offered = |title, relationship| ItemStatus::OtherVersionAvailable {
            version: label(title),
            relationship,
            download_bytes: None,
        };
        let get = |folder: &LibraryItem, world: &World| match said(folder, None, world).action {
            Some(Action::Get { label, name, .. }) => Some((label, name)),
            _ => None,
        };
        folder.status = offered(Some("V3"), Relationship::Newer(RelationBasis::ReleaseHistory));
        assert_eq!(get(&folder, &world), Some(("Update to V3".into(), "Update to V3".into())));
        assert_eq!(get(&folder, &World::default()), None, "without sharing nobody can send it");
        folder.status = offered(Some("The long winter update"), Relationship::Unknown);
        assert_eq!(get(&folder, &world), Some(("Get it".into(), "Get The long winter update".into())));
        folder.status = offered(Some("V1"), Relationship::Older(RelationBasis::Person));
        assert_eq!(get(&folder, &world), None);
    }

    #[test]
    fn an_offer_that_was_turned_down_or_cannot_be_reached_has_no_button() {
        let backend = DemoBackend::manual(DemoState::Full);
        let library = backend.library().expect("library");
        let item = library.iter().find(|item| item.name == "Project Meridian").expect("in the sample");
        let versions = backend.versions(item.id).expect("versions");
        let mut offer = received().into_iter().find(|offer| offer.item == item.id).expect("offered");
        let row = |offer: &IncomingOffer, versions: &[VersionInfo]| {
            let people = People { incoming: vec![offer.clone()], ..People::default() };
            said(item, None, &World { versions, people: Some(&people), ..World::default() })
        };
        assert!(matches!(row(&offer, &versions).who, Some(Who::Has(who)) if who.name == "Robin"));
        offer.state = IncomingState::NotNow;
        assert_eq!(row(&offer, &versions).action, None);
        offer.state = IncomingState::Open;
        offer.from.presence = Presence::Offline;
        let mut away = versions.clone();
        away.iter_mut().for_each(|version| version.peers.clear());
        let said = row(&offer, &away);
        assert!(said.action.is_none() && matches!(said.who, Some(Who::Offline(who)) if who.name == "Robin"));
    }

    #[test]
    fn folders_that_are_not_here_have_few_rows_and_the_newest_offer_is_first() {
        let one = received().into_iter().find(|offer| offer.name == "Voxel Workshop").expect("offered");
        let many: Vec<IncomingOffer> = (0..100)
            .map(|n| IncomingOffer {
                id: OfferId::new(),
                item: CollectionId::new(),
                name: format!("Folder {n}"),
                received: n,
                ..one.clone()
            })
            .collect();
        let names = |found: Vec<&IncomingOffer>| found.into_iter().map(|offer| offer.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(not_here(&many, &[], "")), ["Folder 99", "Folder 98", "Folder 97"]);
        assert_eq!(names(not_here(&many, &[], "R 42")), ["Folder 42"]);
        // One that was answered loses its row, and so does one that is here.
        let turned_down = IncomingOffer { state: IncomingState::NotNow, ..one.clone() };
        assert!(not_here(&[turned_down], &[], "").is_empty());
        let mut here = item("Voxel Workshop", 0);
        here.path = PathBuf::from("D:\\Games\\Voxel Workshop");
        assert!(not_here(std::slice::from_ref(&one), std::slice::from_ref(&here), "").is_empty());
        let people = People { incoming: vec![one.clone()], ..People::default() };
        here.version = Some(label(Some("V1")));
        let said = said(&here, None, &World { people: Some(&people), ..World::default() });
        assert!(
            matches!(&said.action, Some(Action::Choose { item, label, .. }) if *item == one.item && label.ends_with('…')),
            "its page says first where it goes: {:?}",
            said.action
        );
    }
}
