use std::path::PathBuf;

use crate::*;

#[derive(Debug, Clone)]
pub struct MyDevice {
    pub id: DeviceId,
    pub display_name: String,
    pub connection: ConnectionState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    /// Sharing is turned off or was never used. Everything local still works.
    Off,
    Connecting,
    Online,
    /// Reachable only on this network.
    LocalOnly,
}

#[derive(Debug, Clone)]
pub struct Friend {
    pub id: DeviceId,
    pub name: String,
    pub presence: Presence,
    pub blocked: bool,
    pub shared_items: u32,
    pub last_seen: Option<UnixTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Presence {
    Direct,
    Relayed,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum Role {
    /// Can download.
    Member,
    /// Can also publish.
    Publisher,
    /// Can also invite, remove and change roles.
    Admin,
    Owner,
}

#[derive(Debug, Clone)]
pub struct GroupInfo {
    pub id: GroupId,
    pub name: String,
    pub my_role: Role,
    pub members: Vec<GroupMember>,
    pub shared_items: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GroupMember {
    pub device: DeviceId,
    pub name: String,
    pub role: Role,
    pub presence: Presence,
    pub is_me: bool,
}

/// Longest message, in bytes, in which an invitation is looked for.
pub const MAX_INVITATION_MESSAGE: usize = 64 * 1024;

#[derive(Clone)]
pub struct Invitation {
    pub id: InvitationId,
    /// Text to send. Treat it like a password until it is used or expires.
    pub text: String,
    pub expires: UnixTime,
}

/// Without the text: whoever reads it could use it.
impl std::fmt::Debug for Invitation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Invitation").field("id", &self.id).field("expires", &self.expires).finish_non_exhaustive()
    }
}

/// An invitation made on this PC that has not expired. A used one goes with the
/// friend it brought when they are removed.
#[derive(Debug, Clone)]
pub struct IssuedInvitation {
    pub id: InvitationId,
    /// The group it leads into; `None` for a friend.
    pub group: Option<(GroupId, String)>,
    /// What it gives in the group.
    pub role: Role,
    pub expires: UnixTime,
    /// `None` while it is open. Only an open one can be copied again or
    /// withdrawn.
    pub used_by: Option<PeerRef>,
}

#[derive(Debug, Clone)]
pub struct InvitationInfo {
    /// What the invitation says, or what this PC calls them if it knows them.
    pub from: String,
    pub from_device: DeviceId,
    pub group: Option<String>,
    pub role: Role,
    pub expires: UnixTime,
    pub is_expired: bool,
    /// Anything but [`InvitationStanding::Acceptable`] cannot be accepted.
    pub standing: InvitationStanding,
}

/// What an invitation is to this PC, known without contacting anyone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvitationStanding {
    /// It can be accepted, unless it has expired.
    Acceptable,
    /// It was made on this PC.
    Own,
    /// For a friendship with somebody who is a friend already.
    Friend,
    /// Into a group this PC is in already.
    Member,
    /// From somebody who is blocked.
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Audience {
    Friend { id: DeviceId, name: String },
    Group { id: GroupId, name: String },
}

/// Everything the share dialog needs, filled in as far as possible, so that
/// sharing usually takes one confirmation.
#[derive(Debug, Clone)]
pub struct SharePreview {
    pub item: CollectionId,
    pub name: String,
    pub version: VersionInfo,
    /// Best automatic suggestion for the release date with its provenance. An
    /// [`Confidence::Estimate`] must be confirmed before it is shared as a date.
    pub suggested_date: Option<udm_core::version::Resolved<CalendarDate>>,
    pub suggested_predecessor: Option<Predecessor>,
    pub scope: FileScope,
    /// Compared with what was last shared from here; `None` the first time.
    pub changed_files: Option<u64>,
    pub changed_bytes: Option<u64>,
    /// File names that look private (saves, credentials, logs) and deserve a
    /// second look before sharing.
    pub sensitive: Vec<RelPath>,
    /// Friends and groups that may receive this item.
    pub audiences: Vec<Audience>,
    /// Those of them that have access already.
    pub shared_with: Vec<Audience>,
    /// The user has agreed to uploads of this item before.
    pub uploads_allowed: bool,
}

/// The version that another one follows, or probably follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Predecessor {
    pub version: VersionLabel,
    /// Why it is known to come before. `None` for a suggestion that nobody has
    /// confirmed yet.
    pub known: Option<udm_core::version::RelationBasis>,
}

/// "Share my version". Any member with permission can do this; there is no
/// fixed publisher.
#[derive(Debug, Clone)]
pub struct ShareRequest {
    pub item: CollectionId,
    pub audience: Vec<Audience>,
    pub version: VersionEdit,
    /// Confirmed predecessors. Leave empty when not known.
    pub follows: Vec<BuildId>,
    pub channel: Channel,
    /// The user confirmed that others may download from this device. Also turns
    /// on [`Settings::sharing_enabled`]. Without it nothing is shared.
    pub allow_uploads: bool,
}

/// Something friends or groups offer that is not linked to a local folder yet.
/// Once linked, its versions appear in the item's own version list.
#[derive(Debug, Clone)]
pub struct SharedItem {
    pub collection: CollectionId,
    pub name: String,
    pub via: Vec<Audience>,
    /// One entry per distinct build, however many people have it.
    pub versions: Vec<VersionInfo>,
    /// A local folder that looks like the same thing. Only a suggestion.
    pub suggested_match: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum LinkTarget {
    /// An existing copy, in the library or not.
    ExistingFolder(PathBuf),
    /// Download everything into a new, empty folder.
    NewFolder(PathBuf),
}
