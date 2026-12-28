//! What the application does: check, download and hand over to the updater.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use semver::Version;
use udm_core::{Error, ErrorKind, OpContext, Result};

use crate::UPDATER_EXE;
use crate::fetch::UpdateSource;
use crate::install::{Layout, write_durably};
use crate::release::{Channel, MAX_RELEASE_BYTES, ReleaseKeys, ReleaseManifest, open_release};

/// Result of asking for a newer release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    /// This build has no release key, so it never downloads anything.
    NotConfigured,
    UpToDate,
    Available(Box<AvailableUpdate>),
}

/// A release whose manifest signature has been verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableUpdate {
    pub manifest: ReleaseManifest,
    /// Installing it goes back to an older version.
    pub downgrade: bool,
    /// This version was installed before, did not start and was undone. Offer
    /// it to the user, but do not install it automatically again.
    pub failed_before: bool,
    bytes: Vec<u8>,
    signature: Vec<u8>,
}

/// A downloaded and verified release, ready to be installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdate {
    pub version: Version,
    pub downgrade: bool,
    pub artifact: PathBuf,
}

struct Offer {
    manifest: ReleaseManifest,
    bytes: Vec<u8>,
    signature: Vec<u8>,
}

/// The application side of self-updating.
pub struct Updater {
    keys: ReleaseKeys,
    source: UpdateSource,
    layout: Layout,
    current: Version,
}

impl Updater {
    /// `install` is the folder holding the application's executables and
    /// `current` the running version.
    pub fn new(keys: ReleaseKeys, source: UpdateSource, layout: Layout, current: Version) -> Self {
        Self { keys, source, layout, current }
    }

    /// What a channel publishes, verified.
    fn offer(&self, channel: Channel) -> Result<Offer> {
        let file = self.source.description(channel, MAX_RELEASE_BYTES)?;
        let sealed = open_release(&self.keys, &file)?;
        if sealed.manifest.channel != channel {
            return Err(Error::new(ErrorKind::Unauthorized, "the release belongs to a different channel"));
        }
        let (bytes, signature) = (sealed.bytes.to_vec(), sealed.signature.to_vec());
        Ok(Offer { manifest: sealed.manifest, bytes, signature })
    }

    /// Fetches and verifies the newest release of the channel. Who follows early
    /// versions is offered the newer of the early and the finished one, and one
    /// of the two may not exist yet. Who does not, but has an early version, is
    /// up to date until one is finished. A release older than the installed one,
    /// or older than one seen before (a replayed manifest), is refused unless
    /// `allow_downgrade`.
    pub fn check(&self, channel: Channel, allow_downgrade: bool, ctx: &OpContext) -> Result<CheckOutcome> {
        if self.keys.is_empty() {
            return Ok(CheckOutcome::NotConfigured);
        }
        let followed: &[Channel] = match channel {
            Channel::Stable => &[Channel::Stable],
            Channel::Beta => &[Channel::Stable, Channel::Beta],
        };
        let mut offers = Vec::new();
        let (mut missing, mut unreachable) = (None, None);
        for &from in followed {
            ctx.check()?;
            match self.offer(from) {
                Ok(offer) => offers.push(offer),
                Err(error) if error.kind() == ErrorKind::NotFound => missing = Some(error),
                Err(error) if error.kind() == ErrorKind::Network => unreachable = Some(error),
                Err(error) => return Err(error),
            }
        }

        let mut newest: Option<Offer> = None;
        let mut refused = None;
        for offer in offers {
            let Offer { manifest: ReleaseManifest { channel, version, .. }, .. } = &offer;
            let seen = self.highest_seen(*channel);
            if !allow_downgrade {
                let older = if self.current.cmp_precedence(version).is_gt() {
                    Some("the offered release is older than the installed version")
                } else if seen.as_ref().is_some_and(|seen| seen.cmp_precedence(version).is_gt()) {
                    Some("the offered release is older than one offered before")
                } else {
                    None
                };
                if let Some(why) = older {
                    refused = Some(Error::new(ErrorKind::Conflict, why));
                    continue;
                }
            }
            if seen.as_ref().is_none_or(|seen| version.cmp_precedence(seen).is_gt()) {
                self.remember(*channel, version)?;
            }
            if newest.as_ref().is_none_or(|best| version.cmp_precedence(&best.manifest.version).is_gt()) {
                newest = Some(offer);
            }
        }

        // What could not be asked may hold something newer: only an update that
        // was found counts then, never "there is none".
        let newer = |offer: &Offer| !offer.manifest.version.cmp_precedence(&self.current).is_eq();
        let Some(Offer { manifest, bytes, signature }) = newest.filter(|offer| unreachable.is_none() || newer(offer))
        else {
            let none_finished_yet = channel == Channel::Stable && !self.current.pre.is_empty();
            return match unreachable.or(refused).or(missing.filter(|_| !none_finished_yet)) {
                Some(error) => Err(error),
                None => Ok(CheckOutcome::UpToDate),
            };
        };
        let version = &manifest.version;
        if version.cmp_precedence(&self.current).is_eq() {
            return Ok(CheckOutcome::UpToDate);
        }
        manifest.check_minimum(&self.current)?;
        let downgrade = !version.cmp_precedence(&self.current).is_gt();
        let failed_before = self.layout.failed_version().as_ref() == Some(version);
        let update = AvailableUpdate { manifest, downgrade, failed_before, bytes, signature };
        Ok(CheckOutcome::Available(Box::new(update)))
    }

    /// Downloads the artifact, resuming an earlier attempt, and stages it with
    /// its signed manifest. Nothing is staged unless size and hashes match.
    pub fn download(&self, update: &AvailableUpdate, ctx: &OpContext) -> Result<StagedUpdate> {
        if self.keys.is_empty() {
            return Err(Error::new(ErrorKind::Unauthorized, "this build cannot verify updates"));
        }
        let _lock = self.layout.lock()?;
        // Manifest and artifact must never be a mixture of two releases.
        self.layout.clear_staged()?;
        let artifact = self.source.artifact(&update.manifest, &self.layout.downloads(), ctx)?;
        write_durably(&self.layout.signature(), &update.signature)?;
        write_durably(&self.layout.manifest(), &update.bytes)?;
        Ok(StagedUpdate { version: update.manifest.version.clone(), downgrade: update.downgrade, artifact })
    }

    /// The command that installs a staged update. Spawn it and exit: it waits
    /// for this program to close. It runs a copy of the *installed* updater, so
    /// that the installed one can be replaced too.
    pub fn handoff(&self, staged: &StagedUpdate) -> Result<Command> {
        let mut command = updater_copy(&self.layout)?;
        command.arg("apply").arg("--install").arg(self.layout.install());
        if staged.downgrade {
            command.arg("--allow-downgrade");
        }
        Ok(command)
    }

    fn highest_seen(&self, channel: Channel) -> Option<Version> {
        self.seen().remove(channel.name())
    }

    fn seen(&self) -> BTreeMap<String, Version> {
        let bytes = fs::read(self.layout.seen()).unwrap_or_default();
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    fn remember(&self, channel: Channel, version: &Version) -> Result<()> {
        let mut seen = self.seen();
        seen.insert(channel.name().into(), version.clone());
        let bytes = serde_json::to_vec(&seen).map_err(|e| Error::internal(e.to_string()))?;
        fs::create_dir_all(self.layout.work()).map_err(Error::io("could not create", self.layout.work()))?;
        write_durably(&self.layout.seen(), &bytes)
    }
}

fn updater_copy(layout: &Layout) -> Result<Command> {
    let installed = layout.install().join(UPDATER_EXE);
    let copy = layout.work().join(UPDATER_EXE);
    fs::create_dir_all(layout.work()).map_err(Error::io("could not create", layout.work()))?;
    fs::copy(&installed, &copy).map_err(Error::io("could not prepare the updater from", &installed))?;
    let mut command = Command::new(copy);
    command.current_dir(layout.work());
    Ok(command)
}

/// The command that restores a working installation after an update was
/// interrupted halfway. Spawn it and exit.
pub fn recovery_command(layout: &Layout) -> Result<Command> {
    let mut command = updater_copy(layout)?;
    command.arg("recover").arg("--install").arg(layout.install());
    Ok(command)
}
