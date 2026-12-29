//! Which folders others can get from here, read in the background.

use std::sync::Arc;

use udm_api::{Audience, Backend, CollectionId, ErrorKind, Friend, GroupInfo, Result};

/// A folder in the library that somebody can get from here, whatever its version.
pub struct SharedFolder {
    pub id: CollectionId,
    pub name: String,
    pub audiences: Vec<Audience>,
}

impl SharedFolder {
    /// Whether this friend can get it, from here or as somebody of a group.
    pub fn is_for(&self, friend: &Friend, groups: &[GroupInfo]) -> bool {
        self.audiences.iter().any(|to| match to {
            Audience::Friend { id, .. } => *id == friend.id,
            Audience::Group { id, .. } => {
                let group = groups.iter().find(|group| group.id == *id);
                group.is_some_and(|group| group.members.iter().any(|member| member.device == friend.id))
            }
        })
    }
}

pub fn load_folders(backend: &dyn Backend) -> Result<Arc<Vec<SharedFolder>>> {
    let mut folders = Vec::new();
    // The library only counts who a folder is shared with; the names are in its details.
    for item in backend.library()?.into_iter().filter(|item| item.shared_with > 0) {
        match backend.item(item.id) {
            Ok(detail) => {
                folders.push(SharedFolder { id: item.id, name: detail.item.name, audiences: detail.shared_with });
            }
            // Taken out of the library since it was listed.
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(Arc::new(folders))
}

#[cfg(test)]
mod tests {
    use udm_api::{Audience, Backend as _, CollectionId};

    use super::SharedFolder;
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    #[test]
    fn a_folder_is_also_for_those_who_get_it_through_a_group() {
        let backend = DemoBackend::manual(DemoState::Full);
        let (friends, groups) = (backend.friends().expect("friends"), backend.groups().expect("groups"));
        let group = &groups[0];
        let folder = |audiences| SharedFolder { id: CollectionId::new(), name: "Photos".into(), audiences };
        let of_group = folder(vec![Audience::Group { id: group.id, name: group.name.clone() }]);
        for friend in &friends {
            let is_member = group.members.iter().any(|member| member.device == friend.id);
            assert_eq!(of_group.is_for(friend, &groups), is_member, "{}", friend.name);
            assert!(folder(vec![Audience::Friend { id: friend.id, name: friend.name.clone() }]).is_for(friend, &[]));
            assert!(!folder(Vec::new()).is_for(friend, &groups));
        }
    }
}
