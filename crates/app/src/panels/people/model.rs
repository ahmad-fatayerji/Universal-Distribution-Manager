//! What the panel shows, read in the background.

use std::collections::HashMap;
use std::sync::Arc;

use udm_api::{
    Audience, Backend, CollectionId, DeviceId, ErrorKind, FollowMode, Following, Friend, GroupInfo, ItemDetail, Result,
    Role, SharedItem, format,
};

use super::words;

pub struct People {
    pub friends: Vec<Friend>,
    pub groups: Vec<GroupInfo>,
}

pub fn load_people(backend: &dyn Backend) -> Result<Arc<People>> {
    Ok(Arc::new(People { friends: backend.friends()?, groups: backend.groups()? }))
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
        match backend.item(item.id) {
            Ok(detail) => folders.push(shared_folder(detail, &friends, &groups)),
            // Taken out of the library since it was listed.
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(Arc::new(folders))
}

pub fn shared_folder(detail: ItemDetail, friends: &[Friend], groups: &[GroupInfo]) -> SharedFolder {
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

/// "Friday Crew and Robin"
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
        let given = (!given.is_empty()).then(|| format!("Gets {} from you", words::name_list(given)));
        let offered = (!offered.is_empty()).then(|| format!("Offers {}", words::name_list(offered)));
        given.into_iter().chain(offered).collect::<Vec<_>>().join(" · ")
    };
    names.into_iter().map(|(id, both)| (id, line(both))).collect()
}

#[cfg(test)]
mod tests {
    use udm_api::{Audience, Backend as _, CollectionId, DeviceId, SharedItem};

    use super::{SharedFolder, exchanges, offer_line};
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    #[test]
    fn an_offer_says_who_has_what() {
        let mut offers = DemoBackend::manual(DemoState::Full).shared_items().expect("offers");
        assert_eq!(offer_line(&offers[0]), "From Modding Lab · 2 versions · up to 18 GB");
        assert_eq!(offer_line(&offers[1]), "From Sam · Unknown version · 42 GB");
        offers[1].versions.clear();
        assert_eq!(offer_line(&offers[1]), "From Sam · No version right now");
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
        assert_eq!(lines[&sam], "Gets Photos and Maps from you · Offers Mods");
        assert_eq!(lines[&alex], "Gets Maps from you");
    }
}
