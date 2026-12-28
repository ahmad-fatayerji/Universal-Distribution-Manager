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
use crate::release::{Channel, MAX_MANIFEST_BYTES, MAX_SIGNATURE_BYTES, ReleaseKeys, ReleaseManifest, verify_manifest};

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

    /// Fetches and verifies the channel's release manifest. A release older
    /// than the installed one, or older than one seen before (a replayed
    /// manifest), is refused unless `allow_downgrade`.
    pub fn check(&self, channel: Channel, allow_downgrade: bool, ctx: &OpContext) -> Result<CheckOutcome> {
        if self.keys.is_empty() {
            return Ok(CheckOutcome::NotConfigured);
        }
        ctx.check()?;
        let bytes = self.source.small(&channel.manifest_name(), MAX_MANIFEST_BYTES)?;
        let signature = self.source.small(&channel.signature_name(), MAX_SIGNATURE_BYTES)?;
        let manifest = verify_manifest(&self.keys, &bytes, &signature)?;
        if manifest.channel != channel {
            return Err(Error::new(ErrorKind::Unauthorized, "the release belongs to a different channel"));
        }
        let version = &manifest.version;
        let seen = self.highest_seen(channel);
        let newer_than = |other: &Version| version.cmp_precedence(other).is_gt();
        if !allow_downgrade {
            if self.current.cmp_precedence(version).is_gt() {
                return Err(Error::new(ErrorKind::Conflict, "the offered release is older than the installed version"));
            }
            if seen.as_ref().is_some_and(|seen| seen.cmp_precedence(version).is_gt()) {
                return Err(Error::new(ErrorKind::Conflict, "the offered release is older than one offered before"));
            }
        }
        if seen.as_ref().is_none_or(newer_than) {
            self.remember(channel, version)?;
        }
        if version.cmp_precedence(&self.current).is_eq() {
            return Ok(CheckOutcome::UpToDate);
        }
        manifest.check_minimum(&self.current)?;
        let downgrade = !newer_than(&self.current);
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
        let artifact = self.source.artifact(&update.manifest.artifact, &self.layout.downloads(), ctx)?;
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
