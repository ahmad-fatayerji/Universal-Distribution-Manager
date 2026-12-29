//! Offers of a version to friends and groups, what friends have, and how large a
//! patch would be.
//!
//! An offer adds to sharing: it gives the people it is made to access to that
//! one version, and tells the sender what became of it. Getting an offered
//! version goes the usual ways, [`Backend::link_shared_item`] and
//! [`UpdateSource::Version`], and the state follows from what happens there.

use std::path::PathBuf;

use crate::*;

/// Longest text of an offer, in characters.
pub const MAX_OFFER_TEXT: usize = 280;

/// "Offer this version". The version has to be complete on this PC.
#[derive(Debug, Clone)]
pub struct OfferRequest {
    pub item: CollectionId,
    pub build: BuildId,
    pub audience: Vec<Audience>,
    /// Also for whoever uses this invitation for a friend, which must still be
    /// open. The offer ends with it unless somebody did.
    pub invitation: Option<InvitationId>,
    /// The versions it is newer than, as the user has confirmed. Empty when that is
    /// not known: whoever gets it is told so.
    pub follows: Vec<BuildId>,
    /// A few words for them. Cut to [`MAX_OFFER_TEXT`] characters.
    pub text: Option<String>,
    /// As in [`ShareRequest::allow_uploads`]: without it nothing is offered, and
    /// it turns sharing on.
    pub allow_uploads: bool,
}

/// An offer made from this PC.
#[derive(Debug, Clone)]
pub struct Offer {
    pub id: OfferId,
    pub item: CollectionId,
    pub name: String,
    pub version: VersionLabel,
    /// Others can get it from this PC now. Not so once the version was removed
    /// to free up space, or when its folder is gone. Those it is offered to
    /// are not shown it meanwhile.
    pub available: bool,
    pub audience: Vec<Audience>,
    /// The unused invitation it waits for. Once somebody used it, they are in
    /// `audience`.
    pub invitation: Option<InvitationId>,
    pub text: Option<String>,
    pub made: UnixTime,
    /// Everyone it is for: the friends, and whoever is in the groups now. Of
    /// two offers of one folder only the newer counts for somebody whom both
    /// are for, and lists them.
    pub people: Vec<OfferedTo>,
}

impl Offer {
    /// Everyone has the version or said not now. Such an offer is kept for two
    /// more weeks and then goes by itself.
    pub fn is_answered(&self) -> bool {
        self.invitation.is_none()
            && !self.people.is_empty()
            && self.people.iter().all(|person| matches!(person.state, OfferState::HasIt | OfferState::NotNow))
    }
}

/// What one person did with an offer. Only that person's device says so; it is
/// for showing and nothing else.
#[derive(Debug, Clone)]
pub struct OfferedTo {
    pub who: PeerRef,
    pub state: OfferState,
    /// When their device last said something about it.
    pub heard: Option<UnixTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferState {
    /// Their device has not been reached since the offer was made.
    NotReached,
    /// It has arrived.
    Offered,
    Getting {
        done_bytes: u64,
        total_bytes: u64,
    },
    HasIt,
    NotNow,
    /// Their app is too old to answer. They can still get the version.
    AppTooOld,
}

/// An offer somebody made to this PC.
#[derive(Debug, Clone)]
pub struct IncomingOffer {
    /// Names this offer on this PC, for [`Backend::answer_offer`].
    pub id: OfferId,
    pub from: PeerRef,
    pub item: CollectionId,
    pub name: String,
    pub folder: OfferedFolder,
    /// What is said about the version. `download_bytes` is what getting it
    /// would download, where that is known.
    pub version: VersionInfo,
    pub text: Option<String>,
    /// When it arrived here.
    pub received: UnixTime,
    pub state: IncomingState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfferedFolder {
    /// The library has this folder. Get the version with
    /// [`UpdateSource::Version`].
    Here,
    /// A folder of the library looks like it. Only a suggestion for
    /// [`Backend::link_shared_item`].
    LooksLike(PathBuf),
    NotHere,
}

/// Follows from what happens on this PC, and is not always what the sender is
/// told: see [`Settings::tell_installed_version`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncomingState {
    Open,
    Getting,
    /// The version is installed, or was since the offer came.
    HasIt,
    NotNow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferAnswer {
    /// The sender learns this and nothing else: there is no reason to give. It
    /// ends by getting the version after all.
    NotNow,
}

/// The version a friend or group member has of a folder that the two share.
#[derive(Debug, Clone)]
pub struct FriendVersion {
    pub who: PeerRef,
    pub version: VersionLabel,
    /// When their device last said so.
    pub heard: UnixTime,
    /// What they would download to get the version installed here. `None`
    /// unless both file lists are on this PC.
    pub download_bytes: Option<u64>,
}

/// How large a patch between two versions would be, worked out from their file
/// lists without reading a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchEstimate {
    /// About how large the patch will be: the content of the new version that
    /// the old one does not have, and the new file list. Content that can be
    /// compressed, or that differs only a little, makes it smaller.
    pub estimated_bytes: u64,
    pub changed_files: u64,
    pub added_files: u64,
    pub removed_files: u64,
    /// Size of the complete new version.
    pub full_size: u64,
}
