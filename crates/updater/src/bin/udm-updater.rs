//! Installs a staged update after the application has closed.
//!
//! `udm-updater apply --install <folder> [--allow-downgrade]`
//! `udm-updater recover --install <folder>`
//!
//! It runs without a window and records what happened in `updater.log` in the
//! working folder beside the installation.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use semver::Version;
use udm_core::{CalendarDate, Error, ErrorKind, OpContext, Result};
use udm_updater::{APP_EXE, Applied, ApplyRequest, Layout, ReleaseKeys, Running, apply, recover};

const CLOSE_PATIENCE: Duration = Duration::from_secs(120);
/// Long, because a new version may first have to convert a large database. A
/// version that crashes is noticed at once.
const START_PATIENCE: Duration = Duration::from_secs(300);

struct Arguments {
    action: String,
    install: PathBuf,
    allow_downgrade: bool,
}

fn parse(mut arguments: impl Iterator<Item = OsString>) -> Result<Arguments> {
    let usage = || Error::malformed("usage: udm-updater apply|recover --install <folder> [--allow-downgrade]");
    let action = arguments.next().and_then(|a| a.into_string().ok()).ok_or_else(usage)?;
    if !matches!(action.as_str(), "apply" | "recover") {
        return Err(usage());
    }
    let mut install = None;
    let mut allow_downgrade = false;
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--install") => install = arguments.next().map(PathBuf::from),
            Some("--allow-downgrade") => allow_downgrade = true,
            _ => return Err(usage()),
        }
    }
    let install = install.filter(|p| p.is_absolute()).ok_or_else(usage)?;
    Ok(Arguments { action, install, allow_downgrade })
}

fn run(arguments: &Arguments, layout: &Layout) -> Result<String> {
    let ctx = OpContext::detached();
    // This program is a copy of the installed updater, so its version is the
    // installed version.
    let current = Version::parse(env!("CARGO_PKG_VERSION")).map_err(|e| Error::internal(e.to_string()))?;
    let program = layout.install().join(APP_EXE);
    let start = |path: &Path| Command::new(path).current_dir(layout.install()).spawn();
    // A program that is still open cannot be written to; it is not started twice.
    let restart = || {
        // The probe's handle must be gone before the program can be started.
        let closed = OpenOptions::new().write(true).open(&program).is_ok();
        if closed { start(&program).map(drop).map_err(Error::io("could not start", &program)) } else { Ok(()) }
    };
    if arguments.action == "recover" {
        let outcome = recover(layout, Some(&current), CLOSE_PATIENCE, &ctx);
        restart_after(&outcome, restart)?;
        return Ok(format!("recovery finished, anything to do: {}", outcome?));
    }
    let request = ApplyRequest {
        layout,
        keys: &ReleaseKeys::embedded(),
        current: &current,
        allow_downgrade: arguments.allow_downgrade,
        close_patience: CLOSE_PATIENCE,
        start_patience: START_PATIENCE,
    };
    let outcome = apply(&request, |path| Ok(Box::new(start(path)?) as Box<dyn Running>), &ctx);
    // Whenever the new version is not running, bring the old one back up.
    if !matches!(outcome, Ok(Applied::Updated)) {
        restart_after(&outcome, restart)?;
    }
    Ok(format!("update to be installed over {current}: {:?}", outcome?))
}

/// Starts the application again, unless another updater is at work and will do
/// that. The reason why an update failed matters more than a failed start.
fn restart_after<T>(outcome: &Result<T>, restart: impl FnOnce() -> Result<()>) -> Result<()> {
    match outcome {
        Ok(_) => restart(),
        Err(error) if error.kind() == ErrorKind::Busy => Ok(()),
        Err(_) => {
            let _ = restart();
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    let outcome = parse(std::env::args_os().skip(1)).and_then(|arguments| {
        let layout = Layout::new(&arguments.install)?;
        let outcome = run(&arguments, &layout);
        let line = match &outcome {
            Ok(message) => message.clone(),
            Err(error) => format!("failed: {error}"),
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
        let day = i64::try_from(now).ok().and_then(CalendarDate::from_unix).map(CalendarDate::iso).unwrap_or_default();
        // The log is a convenience; failing to write it changes nothing.
        if let Ok(mut log) = OpenOptions::new().append(true).create(true).open(layout.work().join("updater.log")) {
            let _ = writeln!(log, "{day} {line}");
        }
        outcome
    });
    if outcome.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
