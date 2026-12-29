//! Distinct identifiers for distinct concepts (spec 4.1).

use crate::hash::bytes32_traits;

macro_rules! uuid_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub uuid::Uuid);

        impl $name {
            #[allow(clippy::new_without_default)]
            pub fn new() -> Self {
                Self(uuid::Uuid::new_v4())
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }
        impl std::str::FromStr for $name {
            type Err = uuid::Error;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                s.parse().map(Self)
            }
        }
    };
}

uuid_id!(
    /// A shared logical collection. Random, stable, chosen by its creator.
    CollectionId
);
uuid_id!(
    /// One local registered root on one device.
    InstallationId
);
uuid_id!(
    /// A published release record that refers to a build.
    ReleaseId
);
uuid_id!(
    /// An alternative configuration relative to a base build.
    ProfileId
);
uuid_id!(
    /// A stored set of file changes that profiles can use.
    PackageId
);
uuid_id!(
    /// One offer of a version, to friends and groups.
    OfferId
);
uuid_id!(
    /// A private sharing group.
    GroupId
);
uuid_id!(
    /// A directory update transaction.
    TransactionId
);
uuid_id!(
    /// A background job (scan, update, transfer) visible to the user.
    JobId
);

/// Content-derived identity of a build. See [`crate::Manifest::build_id`].
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BuildId(pub [u8; 32]);
bytes32_traits!(BuildId);

/// An invitation made on this device: the hash of its secret, which is what
/// may be kept and shown of it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InvitationId(pub [u8; 32]);
bytes32_traits!(InvitationId);

/// A device's Ed25519 public key.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceId(pub [u8; 32]);
bytes32_traits!(DeviceId);
