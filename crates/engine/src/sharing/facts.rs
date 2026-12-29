//! Everything the decisions of `udm_sharing::Access` need, as one value that is
//! never changed: peers ask for every block, and that must not mean a database
//! query. It is built anew after every change of friends, groups, audiences or
//! consent.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use udm_core::{BuildId, CollectionId, DeviceId, GroupId, OfferId};
use udm_sharing::{Access, Evidence, Friend, GroupState, VerifiedRelease};

pub(super) struct Facts {
    /// All zero while this device has no identity.
    pub me: DeviceId,
    pub own: BTreeSet<CollectionId>,
    pub groups: Vec<GroupState>,
    /// Collections the user has chosen to share with a group.
    pub uploads: BTreeSet<(GroupId, CollectionId)>,
    /// Those, and the ones the user has taken from a group: whose releases
    /// count.
    pub trusted: BTreeSet<(GroupId, CollectionId)>,
    /// `may_download` is what is shared with each friend, `may_publish` what
    /// their releases count for.
    pub friends: BTreeMap<DeviceId, Friend>,
    pub blocked: BTreeSet<DeviceId>,
    /// The open offer of an item that counts for each device: of several the
    /// newest. Complete, because this is also what the device is told: put
    /// together from here and from the ledger, a message could say something
    /// that was true neither before a change nor after it.
    pub by_offer: BTreeMap<(DeviceId, CollectionId), Offered>,
    /// Sharing is switched on. Without it nothing is served.
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Offered {
    pub id: OfferId,
    /// The one version it gives.
    pub build: BuildId,
    pub text: Arc<str>,
    /// Its place among all that are open: the greater, the newer.
    pub place: usize,
}

/// The device id of a device that has no identity yet.
pub(super) const NOBODY: DeviceId = DeviceId([0; 32]);

impl Default for Facts {
    fn default() -> Self {
        Self {
            me: NOBODY,
            own: BTreeSet::new(),
            groups: Vec::new(),
            uploads: BTreeSet::new(),
            trusted: BTreeSet::new(),
            friends: BTreeMap::new(),
            blocked: BTreeSet::new(),
            by_offer: BTreeMap::new(),
            enabled: false,
        }
    }
}

impl Facts {
    fn decide<T>(&self, accepted: &BTreeSet<(GroupId, CollectionId)>, work: impl FnOnce(&Access) -> T) -> T {
        let groups: Vec<&GroupState> = self.groups.iter().collect();
        work(&Access {
            me: self.me,
            own: &self.own,
            groups: &groups,
            accepted,
            friends: &self.friends,
            blocked: &self.blocked,
        })
    }

    /// May `device` be sent the content and version information of
    /// `collection`?
    pub(super) fn may_download(&self, device: DeviceId, collection: CollectionId) -> bool {
        let offered = || self.is_known(device) && self.by_offer.contains_key(&(device, collection));
        self.enabled && (self.is_shared(device, collection) || offered())
    }

    fn is_shared(&self, device: DeviceId, collection: CollectionId) -> bool {
        self.decide(&self.uploads, |access| access.may_download(device, collection))
    }

    /// The only version `device` may have of an item that is not shared with it
    /// but offered. `None` where everything may be had that sharing gives.
    pub(super) fn only(&self, device: DeviceId, collection: CollectionId) -> Option<BuildId> {
        let offered = self.by_offer.get(&(device, collection))?;
        (!self.is_shared(device, collection)).then_some(offered.build)
    }

    /// The offers that are open to `device`, the newest first.
    pub(super) fn offered_to(&self, device: DeviceId) -> Vec<(CollectionId, &Offered)> {
        let theirs = self.by_offer.iter().filter(|((to, _), _)| *to == device);
        let mut offers: Vec<_> = theirs.map(|((_, collection), offered)| (*collection, offered)).collect();
        offers.sort_by_key(|(_, offered)| std::cmp::Reverse(offered.place));
        offers
    }

    /// Whether the two share an item, so that each may know which version the
    /// other has: this device gives it to `device`, or the user took it from
    /// there and `gives`, which only `device` itself says, is still true.
    pub(super) fn in_common(&self, device: DeviceId, collection: CollectionId, gives: bool) -> bool {
        let taken = || {
            self.friends.get(&device).is_some_and(|friend| friend.may_publish.contains(&collection))
                || self.groups.iter().any(|group| {
                    self.trusted.contains(&(group.id(), collection))
                        && group.shares(collection)
                        && group.role(device).is_some()
                        && group.role(self.me).is_some()
                })
        };
        self.is_known(device) && (self.is_shared(device, collection) || gives && taken())
    }

    /// A group this device belongs to.
    pub(super) fn my_group(&self, id: GroupId) -> Option<&GroupState> {
        self.groups.iter().find(|group| group.id() == id && group.role(self.me).is_some())
    }

    /// Are releases signed by `device` authoritative for `collection`?
    pub(super) fn may_publish(&self, device: DeviceId, collection: CollectionId) -> bool {
        self.decide(&self.trusted, |access| access.may_publish(device, collection))
    }

    /// The claims and the order that a release establishes here.
    pub(super) fn evidence(&self, release: &VerifiedRelease, now_unix: i64) -> Evidence {
        self.decide(&self.trusted, |access| release.evidence(access, now_unix))
    }

    /// A friend, or a member of a group this device has the history of.
    pub(super) fn is_known(&self, device: DeviceId) -> bool {
        !self.blocked.contains(&device)
            && device != self.me
            && (self.friends.contains_key(&device)
                || self.groups.iter().any(|group| group.role(self.me).is_some() && group.role(device).is_some()))
    }

    /// Whether what `device` says about `collection` is of any interest: it is a
    /// friend, or both belong to a group that shares it.
    pub(super) fn concerns(&self, device: DeviceId, collection: CollectionId) -> bool {
        !self.blocked.contains(&device)
            && (self.friends.contains_key(&device)
                || self.groups.iter().any(|group| {
                    group.shares(collection) && group.role(device).is_some() && group.role(self.me).is_some()
                }))
    }

    /// Everything `device` may download from here.
    pub(super) fn shared_with(&self, device: DeviceId) -> Vec<CollectionId> {
        let direct = self.friends.get(&device).into_iter().flat_map(|friend| friend.may_download.iter().copied());
        let grouped = self.uploads.iter().map(|(_, collection)| *collection);
        let offered = self.by_offer.keys().filter(|(to, _)| *to == device).map(|(_, collection)| *collection);
        let all: BTreeSet<CollectionId> = direct.chain(grouped).chain(offered).collect();
        all.into_iter().filter(|collection| self.may_download(device, *collection)).collect()
    }

    /// Who is worth keeping in contact with: friends and the members of groups
    /// this device belongs to.
    pub(super) fn contacts(&self) -> BTreeSet<DeviceId> {
        let mine = self.groups.iter().filter(|group| group.role(self.me).is_some());
        let members = mine.flat_map(|group| group.members().keys().copied());
        let all = self.friends.keys().copied().chain(members);
        all.filter(|device| *device != self.me && !self.blocked.contains(device)).collect()
    }
}
