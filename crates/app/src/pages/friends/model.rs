//! What the page shows: read in the background, then turned into rows.

use std::collections::HashMap;
use std::sync::Arc;

use udm_api::{
    Audience, Backend, CollectionId, DeviceId, FollowMode, Following, Friend, GroupInfo, ItemDetail, MyDevice, Result,
    Role, SharedItem, format,
};

use super::words;

pub struct People {
    pub me: MyDevice,
    pub friends: Vec<Friend>,
    pub groups: Vec<GroupInfo>,
}

pub fn load_people(backend: &dyn Backend) -> Result<Arc<People>> {
    Ok(Arc::new(People { me: backend.my_device()?, friends: backend.friends()?, groups: backend.groups()? }))
}

/// A folder in the library that somebody can receive from here.
pub struct SharedFolder {
    pub id: CollectionId,
    pub name: String,
    pub audiences: Vec<Audience>,
    pub following: Option<Following>,
    /// People whose versions of this folder can be followed.
    pub publishers: Vec<(DeviceId, String)>,
}

pub fn load_folders(backend: &dyn Backend) -> Result<Arc<Vec<SharedFolder>>> {
    let (friends, groups) = (backend.friends()?, backend.groups()?);
    let mut folders = Vec::new();
    // The library only counts who a folder is shared with; the names are in its details.
    for item in backend.library()?.into_iter().filter(|item| item.shared_with > 0) {
        folders.push(shared_folder(backend.item(item.id)?, &friends, &groups));
    }
    Ok(Arc::new(folders))
}

fn shared_folder(detail: ItemDetail, friends: &[Friend], groups: &[GroupInfo]) -> SharedFolder {
    let following = detail.following.filter(|following| following.mode != FollowMode::Off);
    let offering = detail.versions.iter().flat_map(|v| v.peers.iter().map(|peer| (peer.id, peer.name.as_str())));
    // Whoever may share new versions of it, even before the first one.
    let friendly = detail.shared_with.iter().flat_map(|audience| match audience {
        Audience::Friend { id, name } => vec![(*id, name.as_str())],
        Audience::Group { id, .. } => {
            let members = groups.iter().filter(|group| group.id == *id).flat_map(|group| &group.members);
            let publishing = members.filter(|member| member.role >= Role::Publisher && !member.is_me);
            publishing.map(|member| (member.device, member.name.as_str())).collect()
        }
    });
    let followed =
        following.and_then(|f| friends.iter().find(|friend| friend.id == f.publisher)).map(|f| (f.id, f.name.as_str()));
    let mut publishers: Vec<(DeviceId, String)> = Vec::new();
    for (id, name) in offering.chain(friendly).chain(followed) {
        let blocked = friends.iter().any(|f| f.id == id && f.blocked);
        if !blocked && !publishers.iter().any(|(known, _)| *known == id) {
            publishers.push((id, name.to_string()));
        }
    }
    SharedFolder { id: detail.item.id, name: detail.item.name, audiences: detail.shared_with, following, publishers }
}

pub fn audience_name(audience: &Audience) -> &str {
    match audience {
        Audience::Friend { name, .. } | Audience::Group { name, .. } => name,
    }
}

/// "Friday Crew and Ahmad"
pub fn audience_names(audiences: &[Audience]) -> String {
    super::words::name_list(audiences.iter().map(audience_name))
}

/// Who offers a folder and what, as one line: "From Sam · V1.4.2 · 42 GB"
pub fn offer_line(offer: &SharedItem) -> String {
    let via = audience_names(&offer.via);
    match offer.versions.as_slice() {
        [] => format!("From {via} · No version right now"),
        [only] => format!("From {via} · {} · {}", only.label().title(), format::bytes(only.full_size)),
        several => {
            let count = format::plural(several.len() as u64, "version", "versions");
            let largest = several.iter().map(|version| version.full_size).max().unwrap_or(0);
            format!("From {via} · {count} · up to {}", format::bytes(largest))
        }
    }
}

/// What goes back and forth with each friend directly, in one line. Folders
/// shared through a group are listed with the group.
pub fn exchanges(folders: &[SharedFolder], offers: &[SharedItem]) -> HashMap<DeviceId, String> {
    let mut names: HashMap<DeviceId, [Vec<&str>; 2]> = HashMap::new();
    let given = folders.iter().flat_map(|folder| folder.audiences.iter().map(move |to| (to, 0, folder.name.as_str())));
    let offered = offers.iter().flat_map(|offer| offer.via.iter().map(move |from| (from, 1, offer.name.as_str())));
    for (audience, side, name) in given.chain(offered) {
        if let Audience::Friend { id, .. } = audience {
            names.entry(*id).or_default()[side].push(name);
        }
    }
    let line = |[given, offered]: [Vec<&str>; 2]| {
        let given = (!given.is_empty()).then(|| format!("Receives {} from you", words::name_list(given)));
        let offered = (!offered.is_empty()).then(|| format!("Offers {}", words::name_list(offered)));
        given.into_iter().chain(offered).collect::<Vec<_>>().join(" · ")
    };
    names.into_iter().map(|(id, both)| (id, line(both))).collect()
}

/// One line of the page; the numbers are positions in the page's lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Header,
    Loading,
    Failed,
    ThisPc,
    OffersHeading,
    Offer(usize),
    /// Nobody is here yet.
    Welcome,
    FriendsHeading,
    NoFriends,
    Friend(usize),
    GroupsHeading,
    NoGroups,
    Group(usize),
    FoldersHeading,
    FoldersFailed,
    Folder(usize),
}

impl Row {
    /// Rows of the same kind form one surface.
    pub fn joins(self, other: Option<&Self>) -> bool {
        matches!(
            (self, other),
            (Self::Offer(_), Some(Self::Offer(_)))
                | (Self::Friend(_), Some(Self::Friend(_)))
                | (Self::Group(_), Some(Self::Group(_)))
                | (Self::Folder(_), Some(Self::Folder(_)))
        )
    }

    /// Room below the row in design pixels, given what comes next.
    pub fn gap(self, next: Option<&Self>) -> f32 {
        match (self, next) {
            (_, None) => 0.0,
            (Self::Header, _) => 24.0,
            (Self::OffersHeading | Self::FriendsHeading | Self::GroupsHeading | Self::FoldersHeading, _) => 12.0,
            _ if self.joins(next) => 0.0,
            _ => 32.0,
        }
    }
}

/// `folders` is `None` when they could not be read.
pub fn rows(friends: usize, groups: usize, offers: usize, folders: Option<usize>) -> Vec<Row> {
    let mut rows = vec![Row::Header, Row::ThisPc];
    let mut section = |heading: Row, count: usize, none: Option<Row>, row: fn(usize) -> Row| {
        if count > 0 || none.is_some() {
            rows.push(heading);
            rows.extend((0..count).map(row));
            rows.extend(none.filter(|_| count == 0));
        }
    };
    section(Row::OffersHeading, offers, None, Row::Offer);
    if friends > 0 || groups > 0 {
        section(Row::FriendsHeading, friends, Some(Row::NoFriends), Row::Friend);
        section(Row::GroupsHeading, groups, Some(Row::NoGroups), Row::Group);
    }
    section(Row::FoldersHeading, folders.unwrap_or(0), folders.is_none().then_some(Row::FoldersFailed), Row::Folder);
    if friends == 0 && groups == 0 {
        // What there is to receive comes first; then how to find people.
        let at = rows.iter().position(|row| *row == Row::FoldersHeading).unwrap_or(rows.len());
        rows.insert(at, Row::Welcome);
    }
    rows
}

/// Which rows have to be measured anew, and how many there are now.
pub fn changed(old: &[Row], new: &[Row]) -> Option<(std::ops::Range<usize>, usize)> {
    if old == new {
        return None;
    }
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    Some((start..old.len() - end, new.len() - end - start))
}

#[cfg(test)]
mod tests {
    use udm_api::{Audience, Backend as _, CollectionId, DeviceId, SharedItem};

    use super::{Row, SharedFolder, changed, exchanges, offer_line, rows};
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    #[test]
    fn sections_appear_only_with_something_to_say() {
        assert_eq!(rows(0, 0, 0, Some(0)), [Row::Header, Row::ThisPc, Row::Welcome]);
        assert_eq!(
            rows(0, 0, 1, Some(1)),
            [
                Row::Header,
                Row::ThisPc,
                Row::OffersHeading,
                Row::Offer(0),
                Row::Welcome,
                Row::FoldersHeading,
                Row::Folder(0)
            ]
        );
        assert_eq!(
            rows(0, 2, 0, None),
            [
                Row::Header,
                Row::ThisPc,
                Row::FriendsHeading,
                Row::NoFriends,
                Row::GroupsHeading,
                Row::Group(0),
                Row::Group(1),
                Row::FoldersHeading,
                Row::FoldersFailed
            ]
        );
    }

    #[test]
    fn an_offer_says_who_has_what() {
        let mut offers = DemoBackend::manual(DemoState::Full).shared_items().expect("offers");
        assert_eq!(offer_line(&offers[0]), "From Modding Lab · 2 versions · up to 18 GB");
        assert_eq!(offer_line(&offers[1]), "From Sam · Unknown version · 42 GB");
        offers[1].versions.clear();
        assert_eq!(offer_line(&offers[1]), "From Sam · No version right now");
    }

    #[test]
    fn only_rows_that_differ_are_replaced() {
        let old = rows(2, 1, 0, Some(1));
        assert_eq!(changed(&old, &old), None);
        assert_eq!(changed(&old, &rows(3, 1, 0, Some(1))), Some((5..5, 1)));
        assert_eq!(changed(&old, &rows(1, 1, 0, Some(1))), Some((4..5, 0)));
        assert_eq!(changed(&[], &old), Some((0..0, old.len())));
    }

    #[test]
    fn a_friend_is_shown_with_what_is_shared_directly_and_in_which_direction() {
        let (sam, alex) = (DeviceId([1; 32]), DeviceId([2; 32]));
        let friend = |id, name: &str| Audience::Friend { id, name: name.into() };
        let folder = |name: &str, audiences| SharedFolder {
            id: CollectionId::new(),
            name: name.into(),
            audiences,
            following: None,
            publishers: Vec::new(),
        };
        let folders = [
            folder("Photos", vec![friend(sam, "Sam")]),
            folder("Maps", vec![friend(sam, "Sam"), friend(alex, "Alex")]),
        ];
        let offers = [SharedItem {
            collection: CollectionId::new(),
            name: "Mods".into(),
            via: vec![friend(sam, "Sam")],
            versions: Vec::new(),
            suggested_match: None,
        }];
        let lines = exchanges(&folders, &offers);
        assert_eq!(lines[&sam], "Receives Photos and Maps from you · Offers Mods");
        assert_eq!(lines[&alex], "Receives Maps from you");
    }
}
