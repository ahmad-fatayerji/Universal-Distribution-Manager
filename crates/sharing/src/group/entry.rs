//! One entry on its own: its format, its signature and the rules that need no
//! knowledge of the group.

use parking_lot::Mutex;
use udm_core::release::SignedBytes;
use udm_core::version::VersionFact;
use udm_core::{ContentHash, Error, Result};

use super::{Action, Entry, MAX_PARENTS, Role};
use crate::Identity;
use crate::invite::{JoinProof, join_record};
use crate::signed::{RecordType, require_signer};

const ENTRY: RecordType =
    RecordType { magic: *b"UDMGENTR", context: "udm group entry v1", max_bytes: 4 * 1024, what: "a group entry" };
/// How many entries a core checks at a time, about half a millisecond of work.
const SHARE: usize = 16;

/// An entry whose signature and form are known to be good, but not its place
/// in a log.
#[derive(Clone)]
pub(super) struct Checked {
    pub signed: SignedBytes,
    /// Of the payload, so that a second valid signature is not a second entry.
    pub hash: ContentHash,
    pub entry: Entry,
    /// The acceptance inside a `Join`, verified.
    pub join: Option<JoinProof>,
}

impl Checked {
    pub fn sign(identity: &Identity, entry: &Entry) -> Result<SignedBytes> {
        ENTRY.sign(identity, entry)
    }

    pub fn open(signed: SignedBytes) -> Result<Self> {
        let entry: Entry = ENTRY.open(&signed)?;
        require_signer(&signed, entry.author, ENTRY.what)?;
        let sorted = entry.parents.windows(2).all(|pair| pair[0] < pair[1]);
        let founding = matches!(entry.action, Action::Genesis { .. });
        if !sorted || entry.parents.len() > MAX_PARENTS || entry.parents.is_empty() != founding {
            return Err(Error::malformed("a group entry names the entries before it wrongly"));
        }
        let mut join = None;
        match &entry.action {
            Action::Genesis { name } | Action::Rename { name } | Action::ShareCollection { name, .. } => {
                let name = VersionFact::Name(name.clone());
                name.validate().map_err(|_| Error::malformed("the name is empty, too long or unprintable"))?;
            }
            Action::CreateInvite { role, expires_unix, .. } => {
                if *role == Role::Owner || *expires_unix <= entry.at_unix {
                    return Err(Error::malformed("this invitation cannot be created"));
                }
            }
            Action::TransferOwnership { to } if *to == entry.author => {
                return Err(Error::malformed("the group already belongs to this device"));
            }
            Action::Join { proof } => join = Some(join_record(proof, Some(entry.group))?),
            _ => {}
        }
        let hash = ContentHash::of(&signed.payload);
        Ok(Self { signed, hash, entry, join })
    }

    /// Opens many, on all cores when that is worth it. In no particular order.
    pub fn open_all(batch: Vec<(ContentHash, SignedBytes)>) -> Vec<(ContentHash, Result<Self>)> {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let workers = cores.min(batch.len() / SHARE);
        // Handed out bit by bit, as cores differ in speed and may be busy.
        let queue = Mutex::new(batch.into_iter());
        let work = || {
            let mut done = Vec::new();
            loop {
                let share: Vec<_> = queue.lock().by_ref().take(SHARE).collect();
                if share.is_empty() {
                    return done;
                }
                done.extend(share.into_iter().map(|(hash, signed)| (hash, Self::open(signed))));
            }
        };
        if workers < 2 {
            return work();
        }
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();
            handles.into_iter().flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
        })
    }
}
