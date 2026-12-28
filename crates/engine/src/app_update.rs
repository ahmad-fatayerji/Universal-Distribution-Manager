//! Updating the app itself, through `udm-updater`.
//!
//! The app's main function, in this order: open the engine, show the window,
//! [`crate::Engine::confirm_started`]; at the end [`crate::Engine::close`], then
//! run [`crate::Engine::app_handoff`] if there is one, and exit.
//!
//! A build without release keys has no release channel and never opens a
//! connection for it. What was found and downloaded is kept in a small file, so
//! that it is still shown, and installed, after a restart.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use parking_lot::Mutex;
use semver::Version;
use serde::{Deserialize, Serialize};
use udm_api::{
    AppUpdatePolicy, AppUpdateState, AppUpdateStatus, Channel, Event, JobKind, JobOutcome, Settings, UnixTime,
};
use udm_core::{Error, ErrorKind, JobId, OpContext, Result};
use udm_updater::{
    AvailableUpdate, CheckOutcome, Layout, ReleaseKeys, StagedUpdate, Startup, UpdateSource, Updater, recovery_command,
};

use crate::jobs::{self, JobContext, JobSpec};
use crate::{Inner, files, now_unix};

/// Far more than release notes need.
const MAX_RECORD_BYTES: u64 = 1 << 20;

#[derive(Default)]
pub(crate) struct State {
    /// Held while the record is read and written again. A leaf lock: only that
    /// small file is touched under it.
    record: Mutex<()>,
}

/// How this start of the app came about.
#[derive(Debug)]
pub enum AppStart {
    Normal,
    /// The first start after an update to this version.
    Updated,
    /// The version named here did not start, so this one was brought back.
    RolledBack {
        version: String,
    },
    /// An update stopped halfway: close the engine, run this and exit.
    Repair(Command),
}

/// What is remembered between runs.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    last_checked: Option<UnixTime>,
    offered: Option<Release>,
    staged: Option<Staged>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Release {
    version: String,
    notes: String,
    bytes: u64,
    channel: Channel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Staged {
    release: Release,
    downgrade: bool,
    artifact: PathBuf,
    /// The user asked for it; otherwise it was only fetched in advance.
    requested: bool,
}

fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("cargo only builds packages with valid versions")
}

fn not_configured() -> Error {
    Error::new(ErrorKind::NotPossible, "this build of the app has no release channel to update from")
}

fn layout(engine: &Inner) -> Result<Layout> {
    let install = match &engine.config.app_update.install_dir {
        Some(folder) => folder.clone(),
        None => {
            let program = std::env::current_exe().map_err(Error::io("could not find this program", ""))?;
            let folder = program.parent().ok_or_else(not_configured)?;
            folder.to_owned()
        }
    };
    Layout::new(&install)
}

fn keys(engine: &Inner) -> Result<ReleaseKeys> {
    match &engine.config.app_update.release_keys {
        Some(text) => ReleaseKeys::parse(text),
        None => Ok(ReleaseKeys::embedded()),
    }
}

/// `None` in a build without release keys.
fn updater(engine: &Inner) -> Result<Option<Updater>> {
    let keys = keys(engine)?;
    if keys.is_empty() {
        return Ok(None);
    }
    let source = match &engine.config.app_update.source {
        Some(url) => UpdateSource::new(url)?,
        None => UpdateSource::default(),
    };
    Ok(Some(Updater::new(keys, source, layout(engine)?, current())))
}

fn record_path(engine: &Inner) -> PathBuf {
    engine.config.data_dir.join("app-update.json")
}

/// A missing or damaged record only means that nothing is known yet.
fn read_record(engine: &Inner) -> Record {
    files::read_json(&record_path(engine), MAX_RECORD_BYTES).unwrap_or_default()
}

fn change_record(engine: &Inner, change: impl FnOnce(&mut Record)) -> Result<()> {
    {
        let _alone = engine.app_update.record.lock();
        let mut record = read_record(engine);
        change(&mut record);
        files::write_json(&record_path(engine), &record)?;
    }
    engine.emit(Event::AppUpdateChanged);
    Ok(())
}

/// Whether a remembered release is still of interest.
fn applies(release: &Release, channel: Channel) -> bool {
    release.channel == channel && Version::parse(&release.version).is_ok_and(|version| version != current())
}

fn ready(record: &Record, channel: Channel) -> Option<&Staged> {
    record.staged.as_ref().filter(|staged| applies(&staged.release, channel) && staged.artifact.is_file())
}

/// Whether closing the app installs it.
fn is_wanted(staged: &Staged, settings: &Settings) -> bool {
    staged.requested || settings.app_updates == AppUpdatePolicy::Download
}

fn channel_of(channel: Channel) -> udm_updater::Channel {
    match channel {
        Channel::Stable => udm_updater::Channel::Stable,
        Channel::Development => udm_updater::Channel::Beta,
        Channel::Nightly => udm_updater::Channel::Nightly,
    }
}

pub(crate) fn status(engine: &Inner) -> Result<AppUpdateStatus> {
    let version = current().to_string();
    if keys(engine)?.is_empty() {
        return Ok(AppUpdateStatus { current: version, last_checked: None, state: AppUpdateState::NotConfigured });
    }
    let settings = engine.settings()?;
    let channel = settings.app_channel;
    let record = read_record(engine);
    let state = if let Some(staged) = ready(&record, channel).filter(|staged| is_wanted(staged, &settings)) {
        AppUpdateState::ReadyToInstall { version: staged.release.version.clone(), notes: staged.release.notes.clone() }
    } else if let Some(offered) = record.offered.as_ref().filter(|offered| applies(offered, channel)) {
        AppUpdateState::Available {
            version: offered.version.clone(),
            notes: offered.notes.clone(),
            bytes: offered.bytes,
        }
    } else {
        AppUpdateState::UpToDate
    };
    Ok(AppUpdateStatus { current: version, last_checked: record.last_checked, state })
}

/// Asks the release channel and remembers the answer.
fn look(engine: &Inner, updater: &Updater, channel: Channel, ctx: &OpContext) -> Result<Option<Box<AvailableUpdate>>> {
    let found = match updater.check(channel_of(channel), false, ctx) {
        Ok(CheckOutcome::Available(update)) => Some(update),
        Ok(CheckOutcome::UpToDate | CheckOutcome::NotConfigured) => None,
        // What is published is older than what is installed, as after a change
        // from beta to stable, or older than what was published before.
        Err(error) if error.kind() == ErrorKind::Conflict => {
            tracing::warn!(%error, "no newer release");
            None
        }
        // A bad signature is damaged data, not something to ask a friend about.
        Err(error) if error.kind() == ErrorKind::Unauthorized => {
            return Err(Error::new(ErrorKind::Corrupted, error.to_string()));
        }
        // Nothing is published there, which to the user is a failed connection.
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err(Error::new(ErrorKind::Network, error.to_string()));
        }
        Err(error) => return Err(error),
    };
    change_record(engine, |record| {
        record.last_checked = Some(now_unix());
        record.offered = found.as_ref().map(|update| Release {
            version: update.manifest.version.to_string(),
            notes: update.manifest.notes.clone(),
            bytes: update.manifest.artifact.size,
            channel,
        });
        // A download of another release is of no further use.
        let wanted = record.offered.as_ref().map(|offered| &offered.version);
        record.staged.take_if(|staged| Some(&staged.release.version) != wanted);
    })?;
    Ok(found)
}

fn fetch(
    engine: &Inner,
    updater: &Updater,
    update: &AvailableUpdate,
    channel: Channel,
    requested: bool,
    job: &JobContext,
) -> Result<()> {
    let staged = updater.download(update, &job.ctx)?;
    change_record(engine, |record| {
        record.staged = Some(Staged {
            release: Release {
                version: staged.version.to_string(),
                notes: update.manifest.notes.clone(),
                bytes: update.manifest.artifact.size,
                channel,
            },
            downgrade: staged.downgrade,
            artifact: staged.artifact,
            requested,
        });
    })
}

/// Checks, and downloads if the settings ask for that.
fn check_job(engine: &Inner, updater: &Updater, job: &JobContext) -> Result<JobOutcome> {
    let settings = engine.settings()?;
    let channel = settings.app_channel;
    let Some(update) = look(engine, updater, channel, &job.ctx)? else { return Ok(JobOutcome::Done) };
    // One that did not start before is left for the user to decide about.
    let automatic = settings.app_updates == AppUpdatePolicy::Download && !update.failed_before;
    if automatic && ready(&read_record(engine), channel).is_none() {
        fetch(engine, updater, &update, channel, false, job)?;
    }
    Ok(JobOutcome::Done)
}

fn start_job(
    engine: &Arc<Inner>,
    transient: bool,
    work: impl FnOnce(&Arc<Inner>, &Updater, &JobContext) -> Result<JobOutcome> + Send + 'static,
) -> Result<JobId> {
    let updater = updater(engine)?.ok_or_else(not_configured)?;
    // Its working folder, so that two of these never run at the same time.
    let mut spec = JobSpec::new(JobKind::AppUpdate, "App update").folder(layout(engine)?.work());
    if transient {
        spec = spec.transient();
    }
    Ok(jobs::start(engine, spec, move |engine, job| work(engine, &updater, job)))
}

pub(crate) fn check(engine: &Arc<Inner>) -> Result<JobId> {
    start_job(engine, false, |engine, updater, job| check_job(engine, updater, job))
}

/// Downloads the newest release; it is installed when the app closes.
pub(crate) fn install(engine: &Arc<Inner>) -> Result<JobId> {
    start_job(engine, false, |engine, updater, job| {
        let channel = engine.settings()?.app_channel;
        if ready(&read_record(engine), channel).is_some() {
            change_record(engine, |record| record.staged.iter_mut().for_each(|staged| staged.requested = true))?;
            return Ok(JobOutcome::Done);
        }
        let Some(update) = look(engine, updater, channel, &job.ctx)? else {
            return Err(Error::new(ErrorKind::NotPossible, "the app is up to date"));
        };
        fetch(engine, updater, &update, channel, true, job)?;
        Ok(JobOutcome::Done)
    })
}

/// Looks by itself, quietly, if the settings and this build allow it.
fn look_by_itself(engine: &Arc<Inner>) -> Result<()> {
    let wanted = engine.config.background && engine.settings()?.app_updates != AppUpdatePolicy::Never;
    if wanted && !keys(engine)?.is_empty() {
        start_job(engine, true, |engine, updater, job| check_job(engine, updater, job))?;
    }
    Ok(())
}

/// Runs last while the engine opens: starts looking for updates if the settings
/// say so and this build has a release channel. A failure is logged and does not
/// keep the app from opening.
pub(crate) fn on_open(engine: &Arc<Inner>) -> Result<()> {
    look_by_itself(engine)
}

/// Looks again when the channel changed or looking was switched on.
pub(crate) fn settings_changed(engine: &Arc<Inner>, before: &Settings, after: &Settings) {
    let channel = before.app_channel != after.app_channel;
    if channel || before.app_updates != after.app_updates {
        engine.emit(Event::AppUpdateChanged);
    }
    let switched_on = before.app_updates == AppUpdatePolicy::Never && after.app_updates != AppUpdatePolicy::Never;
    if (channel || switched_on)
        && let Err(error) = look_by_itself(engine)
    {
        tracing::warn!(%error, "could not look for an app update");
    }
}

/// Accepts the running version, so that the updater keeps it. This only reads
/// and writes beside the installation, with or without release keys.
pub(crate) fn confirm_started(engine: &Inner) -> Result<AppStart> {
    // A program that cannot update itself was not updated either.
    let Ok(layout) = layout(engine) else { return Ok(AppStart::Normal) };
    Ok(match udm_updater::confirm_started(&layout, &current())? {
        Startup::Normal => AppStart::Normal,
        Startup::Updated => {
            change_record(engine, |record| (record.offered, record.staged) = (None, None))?;
            AppStart::Updated
        }
        Startup::Interrupted => AppStart::Repair(recovery_command(&layout)?),
        Startup::RolledBack(version) => {
            // Not to be installed again unasked.
            change_record(engine, |record| record.staged = None)?;
            AppStart::RolledBack { version: version.to_string() }
        }
    })
}

/// The command that installs a downloaded update, once all jobs have ended.
/// `None` when there is nothing to install.
pub(crate) fn handoff(engine: &Inner) -> Option<Command> {
    let command = || -> Result<Option<Command>> {
        let Some(updater) = updater(engine)? else { return Ok(None) };
        let settings = engine.settings()?;
        let record = read_record(engine);
        let Some(staged) = ready(&record, settings.app_channel) else { return Ok(None) };
        if !is_wanted(staged, &settings) || !engine.jobs.is_idle(None) {
            return Ok(None);
        }
        let version = Version::parse(&staged.release.version).map_err(|e| Error::malformed(e.to_string()))?;
        let update = StagedUpdate { version, downgrade: staged.downgrade, artifact: staged.artifact.clone() };
        updater.handoff(&update).map(Some)
    };
    command().unwrap_or_else(|error| {
        tracing::error!(%error, "the downloaded update cannot be installed");
        None
    })
}
