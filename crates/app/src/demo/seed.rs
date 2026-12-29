//! The sample world: invented folders and people that between them show every
//! state the interface has.

use std::path::PathBuf;

use udm_api::*;
use udm_core::version::{Field, MetadataSource, RelationBasis, Resolved, VersionFact};

/// December 28, 2026, at noon.
pub const NOW: UnixTime = 1_798_459_200;
pub const DAY: i64 = 86_400;
pub const GB: u64 = 1 << 30;
pub const MB: u64 = 1 << 20;
pub const DISK_FREE: u64 = 212 * GB;

/// The same ids every time, so that tests and `--item` can rely on them.
pub fn id<T: std::str::FromStr>(n: u128) -> T {
    let Ok(id) = format!("{n:032x}").parse() else { panic!("32 hexadecimal digits are an id") };
    id
}

pub fn path(text: &str) -> RelPath {
    RelPath::parse(text).expect("sample paths are valid")
}

/// Why an item cannot simply be used right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    None,
    Preparing,
    Changed,
    Interrupted,
    Missing,
}

pub struct Item {
    /// Everything but `status`, which is derived; see [`Item::status`].
    pub info: LibraryItem,
    pub trouble: Trouble,
    pub versions: Vec<VersionInfo>,
    pub profiles: Vec<ProfileInfo>,
    pub packages: Vec<PackageInfo>,
    /// The add-ons that are in the folder now, in their order.
    pub applied: Vec<PackageId>,
    pub retention: RetentionPolicy,
    pub audiences: Vec<Audience>,
    pub following: Option<Following>,
    pub patterns: Vec<String>,
    pub last_checked: Option<UnixTime>,
    /// Content that differs without anybody having noticed; only a check finds it.
    pub damaged: bool,
    /// The user has agreed to uploads of this item before.
    pub uploads_allowed: bool,
    /// A program that holds its files open until the next preview.
    pub blocked_by: Option<&'static str>,
    /// What was written into it since, where that is no update.
    pub wrote: Option<&'static Wrote>,
}

/// Files that differ, and the pattern that leaves all of them out, if one does.
pub struct Wrote {
    pub files: [&'static str; 3],
    pub pattern: Option<&'static str>,
}

/// What a game saved while it was played.
static SAVES: Wrote =
    Wrote { files: ["saves/profile.sav", "saves/slot1.sav", "saves/slot2.sav"], pattern: Some("saves/**") };
/// What somebody edited.
static EDITED: Wrote =
    Wrote { files: ["Letterhead.dotx", "Offers/Cover page.dotx", "Offers/Price list.xltx"], pattern: None };

impl Item {
    pub fn status(&self, busy: bool) -> ItemStatus {
        match self.trouble {
            Trouble::Missing => return ItemStatus::Missing,
            Trouble::Interrupted => return ItemStatus::NeedsRecovery,
            Trouble::Preparing => return ItemStatus::Preparing,
            _ if busy => return ItemStatus::Busy,
            Trouble::Changed => return ItemStatus::ChangedLocally,
            Trouble::None => {}
        }
        // The first offered version that is not known to be older.
        let offered = self
            .versions
            .iter()
            .find(|v| !v.is_current && !v.peers.is_empty() && !matches!(v.relationship, Relationship::Older(_)));
        match offered {
            Some(version) => ItemStatus::OtherVersionAvailable {
                version: version.label(),
                relationship: version.relationship,
                download_bytes: version.download_bytes,
            },
            None => ItemStatus::Ready,
        }
    }

    pub fn current(&self) -> Option<&VersionInfo> {
        self.versions.iter().find(|v| v.is_current)
    }
}

pub fn device(n: u8) -> DeviceId {
    DeviceId([n; 32])
}

pub fn peer(n: u8) -> PeerRef {
    let (name, presence) = match n {
        1 => ("Robin", Presence::Direct),
        2 => ("Alex", Presence::Relayed),
        3 => ("Sam", Presence::Offline),
        _ => ("Priya", Presence::Offline),
    };
    PeerRef { id: device(n), name: name.into(), presence }
}

pub fn build(item: u8, version: u8) -> BuildId {
    let mut bytes = [0; 32];
    bytes[0] = item;
    bytes[1] = version;
    BuildId(bytes)
}

fn date(month: u8, day: u8) -> CalendarDate {
    CalendarDate::new(2026, month, day).expect("sample dates are valid")
}

fn resolved<T>(value: T, confidence: Confidence) -> Resolved<T> {
    Resolved { value, confidence, source: MetadataSource::Release, contributor: None }
}

/// A version kept or offered by nobody yet; the callers adjust what differs.
pub fn version(item: u8, n: u8, title: Option<&str>, full_size: u64) -> VersionInfo {
    // "V1.4.2" is a number, anything else a name that somebody gave it.
    let number = title.and_then(|title| title.strip_prefix('V'));
    let named = title.filter(|_| number.is_none());
    VersionInfo {
        build: build(item, n),
        title: title.map(Into::into),
        number: number.map(|text| resolved(text.into(), Confidence::Detected)),
        custom_name: named.map(|text| resolved(text.into(), Confidence::UserConfirmed)),
        notes: None,
        dates: VersionDates {
            released: None,
            shared: None,
            first_seen: NOW - i64::from(n) * 9 * DAY,
            installed: None,
            scanned: None,
        },
        conflicts: Vec::new(),
        is_current: false,
        relationship: Relationship::Unknown,
        order_from: None,
        channel: None,
        peers: Vec::new(),
        availability: Availability::Offline,
        pinned: false,
        full_size,
        file_count: 1_204,
        kept_bytes: 0,
        download_bytes: Some(0),
    }
}

fn current(mut v: VersionInfo) -> VersionInfo {
    v.is_current = true;
    v.relationship = Relationship::Same;
    v.availability = Availability::Installed;
    v.dates.installed = Some(NOW - 26 * DAY);
    v.dates.scanned = Some(NOW - 2 * DAY);
    v
}

fn released(mut v: VersionInfo, month: u8, day: u8, confidence: Confidence) -> VersionInfo {
    v.dates.released = Some(resolved(date(month, day), confidence));
    v
}

fn offered(mut v: VersionInfo, peers: &[u8], download: u64) -> VersionInfo {
    v.peers = peers.iter().map(|n| peer(*n)).collect();
    v.availability = Availability::NeedsDownload;
    v.download_bytes = Some(download);
    // It is known here since somebody shared it.
    v.dates.first_seen = NOW - 3600 * i64::from(peers.len() as u8 + 2);
    v.dates.shared = Some(v.dates.first_seen);
    v
}

/// The order comes from Robin, who has released them.
fn related(mut v: VersionInfo, relationship: Relationship) -> VersionInfo {
    v.relationship = relationship;
    v.order_from = matches!(relationship, Relationship::Newer(_) | Relationship::Older(_)).then(|| peer(1).name);
    v
}

/// A delivery a week for almost two years before the installed one. The last few
/// are kept.
fn with_history(mut versions: Vec<VersionInfo>) -> Vec<VersionInfo> {
    let latest = versions[0].dates.released.as_ref().expect("the installed one is dated").value.to_unix();
    versions.extend((1..100).map(|week: u8| {
        let name = format!("Delivery {}", 100 - week);
        let size = 1_240 * GB - u64::from(week) * 7 * GB;
        let day = CalendarDate::from_unix(latest - i64::from(week) * 7 * DAY).expect("sample dates are valid");
        let mut version = version(2, week + 1, Some(&name), size);
        version.dates.released = Some(resolved(day, Confidence::Official));
        version = related(version, Relationship::Older(RelationBasis::ReleaseHistory));
        if week > 3 {
            return offered(version, &[1], 40 * GB);
        }
        (version.kept_bytes, version.pinned) = (GB, true);
        version
    }));
    versions
}

fn meridian_versions() -> Vec<VersionInfo> {
    let gb48 = 48 * GB;
    let newer = Relationship::Newer(RelationBasis::ReleaseHistory);
    let older = Relationship::Older(RelationBasis::ReleaseHistory);
    let mut latest = related(
        offered(
            released(version(0, 1, Some("V1.4.2"), gb48 + 600 * MB), 12, 28, Confidence::Official),
            &[1, 2],
            19 * GB / 10,
        ),
        newer,
    );
    latest.number = Some(resolved("1.4.2".into(), Confidence::Official));
    latest.channel = Some(Channel::Stable);
    latest.notes =
        Some(resolved("Fixes the crash on the harbour map and improves loading times.".into(), Confidence::Official));

    let december = offered(
        released(version(0, 2, Some("December Update"), gb48 + 2 * GB), 12, 20, Confidence::UserConfirmed),
        &[2],
        34 * GB / 10,
    );

    let mut experimental = related(
        offered(version(0, 3, Some("Experimental Multiplayer Build"), gb48 + 5 * GB), &[3], 8 * GB),
        Relationship::Divergent,
    );
    experimental.availability = Availability::Unavailable;
    experimental.channel = Some(Channel::Nightly);

    let unknown = offered(version(0, 4, None, gb48 + GB), &[2], 5 * GB);

    let mut kept = related(released(version(0, 5, Some("V1.4.0"), gb48 - GB), 10, 14, Confidence::Official), older);
    kept.kept_bytes = 2 * GB;
    kept.pinned = true;

    let mut disputed =
        related(released(version(0, 6, Some("V1.3.9"), gb48 - 3 * GB), 9, 2, Confidence::UserConfirmed), older);
    disputed.kept_bytes = 4 * GB;
    let claim = |value, contributor: &str, confidence| ClaimOption {
        value: VersionFact::ReleaseDate(value),
        contributor: contributor.into(),
        source: MetadataSource::Person,
        confidence,
    };
    disputed.conflicts = vec![VersionConflict {
        field: Field::ReleaseDate,
        options: vec![
            claim(date(9, 2), "You", Confidence::UserConfirmed),
            claim(date(9, 9), "Alex", Confidence::UserConfirmed),
        ],
    }];

    let installed = current(released(version(0, 0, Some("V1.4.1"), gb48), 11, 30, Confidence::Official));
    vec![latest, december, installed, unknown, experimental, kept, disputed]
}

/// What Robin offers while the app is open.
pub fn spring_refresh() -> VersionInfo {
    let offer = released(version(8, 1, Some("Spring refresh"), 3 * GB + 400 * MB), 12, 28, Confidence::Official);
    related(offered(offer, &[1], 380 * MB), Relationship::Newer(RelationBasis::ReleaseHistory))
}

fn package(n: u128, name: &str, replaced: u64, stored: u64, fit: PackageFit) -> PackageInfo {
    PackageInfo {
        id: id(n),
        name: name.into(),
        version: None,
        notes: String::new(),
        added: replaced / 3,
        replaced,
        removed: 0,
        stored_bytes: stored,
        fit,
        used_by: Vec::new(),
    }
}

fn meridian_addons() -> (Vec<PackageInfo>, Vec<ProfileInfo>) {
    let mut packages = vec![
        package(400, "HD Texture Pack", 212, 6 * GB, PackageFit::Fits),
        package(401, "Better Lighting", 34, 180 * MB, PackageFit::Fits),
        package(402, "Old HUD", 9, 14 * MB, PackageFit::DoesNotFit { examples: vec![path("ui/hud.pak")], count: 3 }),
        package(403, "Unlocker", 2, MB, PackageFit::Protected { examples: vec![path("bin/anticheat.sys")] }),
    ];
    packages[0].version = Some("2.1".into());
    let ids: Vec<_> = packages.iter().map(|p| p.id).collect();
    let entry = |package, enabled, off| ProfilePackage { package, enabled, switched_off_by_update: off };
    let textures = ProfileInfo {
        id: id(500),
        name: "HD textures".into(),
        is_active: true,
        packages: vec![entry(ids[0], true, false), entry(ids[1], true, false), entry(ids[2], false, true)],
        needs_apply: false,
        overlaps: Vec::new(),
    };
    let photo = ProfileInfo {
        id: id(501),
        name: "Photo mode".into(),
        is_active: false,
        packages: vec![entry(ids[1], true, false), entry(ids[3], false, false)],
        needs_apply: false,
        overlaps: Vec::new(),
    };
    (packages, vec![textures, photo])
}

struct Spec {
    id: u128,
    name: &'static str,
    path: &'static str,
    size: u64,
    files: u64,
    trouble: Trouble,
    changed_days_ago: i64,
}

fn item(spec: Spec, versions: Vec<VersionInfo>) -> Item {
    let version = versions.iter().find(|v| v.is_current).map(VersionInfo::label);
    let history_bytes = versions.iter().map(|v| v.kept_bytes).sum();
    Item {
        info: LibraryItem {
            id: id(spec.id),
            name: spec.name.into(),
            path: PathBuf::from(spec.path),
            status: ItemStatus::Ready,
            version,
            size: spec.size,
            file_count: spec.files,
            history_bytes,
            active_profile: None,
            shared_with: 0,
            origin: None,
            active_job: None,
            last_changed: NOW - spec.changed_days_ago * DAY,
        },
        trouble: spec.trouble,
        versions,
        profiles: Vec::new(),
        packages: Vec::new(),
        applied: Vec::new(),
        retention: RetentionPolicy::LatestOnly,
        audiences: Vec::new(),
        following: None,
        patterns: Vec::new(),
        last_checked: Some(NOW - 5 * DAY),
        damaged: false,
        uploads_allowed: false,
        blocked_by: None,
        wrote: None,
    }
}

/// The library, in the order `--item` counts.
pub fn items(groups: &[GroupInfo]) -> Vec<Item> {
    let single = |index: u8, title: Option<&str>, size| {
        vec![current(released(
            version(index, 0, title, size),
            11 - index % 3,
            5 + index * 3 % 25,
            Confidence::Detected,
        ))]
    };
    let crew = Audience::Group { id: groups[0].id, name: groups[0].name.clone() };

    let mut meridian = item(
        Spec {
            id: 100,
            name: "Project Meridian",
            path: "D:\\Games\\Project Meridian",
            size: 48 * GB,
            files: 1_204,
            trouble: Trouble::None,
            changed_days_ago: 2,
        },
        meridian_versions(),
    );
    (meridian.packages, meridian.profiles) = meridian_addons();
    // Also works out the overlaps and which profile uses what.
    meridian.apply_addons();
    meridian.refresh_addons();
    meridian.retention = RetentionPolicy::KeepLast(3);
    meridian.audiences = vec![crew.clone(), Audience::Friend { id: device(1), name: "Robin".into() }];
    meridian.uploads_allowed = true;
    meridian.following = Some(Following { publisher: device(1), mode: FollowMode::Notify });

    let mut hollow = item(
        Spec {
            id: 101,
            name: "Hollow Reach",
            path: "C:\\Program Files (x86)\\Steam\\steamapps\\common\\Hollow Reach",
            size: 86 * GB,
            files: 8_932,
            trouble: Trouble::Changed,
            changed_days_ago: 0,
        },
        single(1, Some("Build 2231"), 86 * GB),
    );
    hollow.info.origin = Some("Steam".into());

    let mut nebula = item(
        Spec {
            id: 102,
            name: "Nebula Cinematic Asset Library",
            path: "E:\\Production\\Nebula",
            size: 1_240 * GB,
            files: 214_880,
            trouble: Trouble::None,
            changed_days_ago: 11,
        },
        with_history(single(2, Some("Autumn delivery"), 1_240 * GB)),
    );
    nebula.audiences = vec![crew.clone()];
    nebula.uploads_allowed = true;

    let mut reference = single(3, Some("Final cut 3"), 14 * GB);
    reference.push(related(
        offered(version(3, 1, Some("Final cut 2"), 14 * GB), &[2], 2 * GB),
        Relationship::Older(RelationBasis::Person),
    ));
    reference.iter_mut().for_each(|version| version.file_count = 1);
    let mut single_file = item(
        Spec {
            id: 103,
            name: "studio-reference.mkv",
            path: "D:\\Video\\studio-reference.mkv",
            size: 14 * GB,
            files: 1,
            trouble: Trouble::None,
            changed_days_ago: 40,
        },
        reference,
    );

    single_file.damaged = true;
    single_file.blocked_by = Some("VLC media player");

    let mut archive = vec![current(version(4, 0, None, 320 * GB))];
    archive.push(offered(version(4, 1, Some("Sam's colour-graded copy"), 322 * GB), &[3], 9 * GB));
    let long_name = item(
        Spec {
            id: 104,
            name: "Final_Final_v7 Archive of everything we shot in Lisbon, Porto and the Algarve during spring (do not delete)",
            path: "F:\\Backups\\2026\\Spring\\Portugal trip\\Final_Final_v7 Archive of everything we shot",
            size: 320 * GB,
            files: 41_377,
            trouble: Trouble::None,
            changed_days_ago: 180,
        },
        archive,
    );

    let missing = item(
        Spec {
            id: 105,
            name: "Team Templates",
            path: "G:\\Shared\\Team Templates",
            size: 240 * MB,
            files: 318,
            trouble: Trouble::Missing,
            changed_days_ago: 65,
        },
        single(5, Some("Q4 set"), 240 * MB),
    );

    let mut skyline = item(
        Spec {
            id: 106,
            name: "Skyline Racers",
            path: "D:\\Steam\\steamapps\\common\\Skyline Racers",
            size: 64 * GB,
            files: 3_410,
            trouble: Trouble::Interrupted,
            changed_days_ago: 1,
        },
        single(6, Some("Season 3"), 64 * GB),
    );

    // A game of Steam that is as it was recorded: a copy can be tried on it.
    skyline.info.origin = Some("Steam".into());

    let recordings = item(
        Spec {
            id: 107,
            name: "Field Recordings",
            path: "D:\\Audio\\Field Recordings",
            size: 9 * GB,
            files: 2_051,
            trouble: Trouble::Preparing,
            changed_days_ago: 0,
        },
        Vec::new(),
    );

    let design = item(
        Spec {
            id: 108,
            name: "Brand Design Kit",
            path: "C:\\Users\\Public\\Documents\\Brand Design Kit",
            size: 3 * GB + 140 * MB,
            files: 912,
            trouble: Trouble::None,
            changed_days_ago: 20,
        },
        single(8, Some("Winter refresh"), 3 * GB),
    );

    let mut sandbox = single(9, Some("Milestone 11"), 28 * GB);
    sandbox.push(related(
        offered(released(version(9, 1, Some("Milestone 12"), 29 * GB), 12, 22, Confidence::Official), &[1, 2], 6 * GB),
        Relationship::Newer(RelationBasis::ReleaseHistory),
    ));
    let sandbox = item(
        Spec {
            id: 109,
            name: "Orbital Sandbox",
            path: "D:\\Games\\Orbital Sandbox",
            size: 28 * GB,
            files: 5_127,
            trouble: Trouble::None,
            changed_days_ago: 6,
        },
        sandbox,
    );

    vec![meridian, hollow, nebula, single_file, long_name, missing, skyline, recordings, design, sandbox]
}

/// A few of them on an ordinary day, the one worked on last with an update.
pub fn calm_items(groups: &[GroupInfo]) -> Vec<Item> {
    const DAYS_AGO: [(&str, i64); 5] = [
        ("Project Meridian", 0),
        ("Orbital Sandbox", 2),
        ("Skyline Racers", 6),
        ("Nebula Cinematic Asset Library", 11),
        ("Brand Design Kit", 20),
    ];
    let mut all = items(groups);
    let calm = |(name, days): (&str, i64)| {
        let mut item = all.swap_remove(all.iter().position(|item| item.info.name == name)?);
        item.trouble = Trouble::None;
        item.info.last_changed = NOW - days * DAY;
        Some(item)
    };
    let mut calm: Vec<Item> = DAYS_AGO.into_iter().filter_map(calm).collect();
    // A game that saved while it was played, which is nothing wrong either.
    if let Some(racers) = calm.iter_mut().find(|item| item.info.name == "Skyline Racers") {
        (racers.trouble, racers.wrote) = (Trouble::Changed, Some(&SAVES));
        racers.info.origin = Some("Steam".into());
    }
    // Changed here and nothing to leave out: the page only says what differs.
    let templates = items(groups).into_iter().find(|item| item.info.name == "Team Templates");
    calm.extend(templates.map(|mut templates| {
        (templates.trouble, templates.wrote) = (Trouble::Changed, Some(&EDITED));
        templates.info.last_changed = NOW - 30 * DAY;
        templates
    }));
    calm
}

pub fn groups() -> Vec<GroupInfo> {
    let member = |n: u8, role, is_me| GroupMember {
        device: device(n),
        name: if is_me { "You".into() } else { peer(n).name },
        role,
        presence: if is_me { Presence::Direct } else { peer(n).presence },
        is_me,
    };
    vec![
        GroupInfo {
            id: id(201),
            name: "Friday Crew".into(),
            my_role: Role::Owner,
            members: vec![
                member(9, Role::Owner, true),
                member(1, Role::Publisher, false),
                member(2, Role::Member, false),
                member(3, Role::Member, false),
            ],
            shared_items: vec!["Project Meridian".into(), "Nebula Cinematic Asset Library".into()],
        },
        GroupInfo {
            id: id(202),
            name: "Modding Lab".into(),
            my_role: Role::Member,
            members: vec![member(2, Role::Owner, false), member(9, Role::Member, true)],
            shared_items: vec!["Voxel Workshop".into()],
        },
    ]
}

pub fn friends() -> Vec<Friend> {
    (1..=4)
        .map(|n| {
            let peer = peer(n);
            Friend {
                id: peer.id,
                name: peer.name,
                presence: peer.presence,
                blocked: n == 4,
                shared_items: [2, 1, 1, 0][usize::from(n - 1)],
                last_seen: (peer.presence == Presence::Offline).then(|| NOW - i64::from(n) * DAY),
            }
        })
        .collect()
}

pub fn shared_items(groups: &[GroupInfo]) -> Vec<SharedItem> {
    let lab = Audience::Group { id: groups[1].id, name: groups[1].name.clone() };
    let workshop = vec![
        offered(released(version(20, 1, Some("0.9 preview"), 18 * GB), 12, 18, Confidence::Official), &[2], 18 * GB),
        // The same content from two people is one version.
        offered(released(version(22, 1, Some("0.8"), 17 * GB), 11, 2, Confidence::Official), &[2, 3], 17 * GB),
    ];
    let photos = vec![offered(version(21, 1, None, 42 * GB), &[3], 42 * GB)];
    vec![
        SharedItem {
            collection: id(301),
            name: "Voxel Workshop".into(),
            via: vec![lab],
            versions: workshop,
            suggested_match: Some(PathBuf::from("D:\\Games\\Voxel Workshop")),
        },
        SharedItem {
            collection: id(302),
            name: "Sam's Photo Archive".into(),
            via: vec![Audience::Friend { id: device(3), name: "Sam".into() }],
            versions: photos,
            suggested_match: None,
        },
    ]
}
