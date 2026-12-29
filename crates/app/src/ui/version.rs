use udm_api::Channel;

/// How finished a version is meant to be, in the words used everywhere.
pub const CHANNELS: [(Channel, &str); 3] =
    [(Channel::Stable, "Stable"), (Channel::Development, "Development"), (Channel::Nightly, "Nightly")];
