//! The command line: the same use cases as the desktop app, for scripts and for
//! people who prefer a terminal. See [`args::Cli`] for the commands and
//! [`report::exit`] for the exit codes.

mod args;
mod commands;
mod find;
mod report;
mod session;

use std::process::ExitCode;
use std::sync::Arc;

use clap::Parser;
use udm_engine::{Engine, EngineConfig};

use crate::args::Cli;
use crate::report::Failed;
use crate::session::Session;

fn configuration(cli: &Cli) -> udm_core::Result<EngineConfig> {
    let mut config = match &cli.data {
        Some(folder) => EngineConfig::in_folder(folder)?,
        None => EngineConfig::standard()?,
    };
    // Every command ends by itself: nothing is watched, and the network starts
    // only if a command needs it.
    config.background = false;
    if cli.ephemeral_identity {
        config.keys = Arc::new(udm_sharing::MemoryKeyStore::default());
    }
    Ok(config)
}

fn run(cli: Cli) -> Result<report::Report, Failed> {
    udm_platform::catch_interrupts()?;
    let config = configuration(&cli)?;
    let engine = Engine::open(config.clone()).map_err(|error| match error.kind() {
        udm_core::ErrorKind::Busy => Failed::AppOpen,
        _ => Failed::from(error),
    })?;
    // Only now: before, it could be the log of the app that is open. Losing it
    // is no reason not to work.
    if let Err(error) = udm_engine::start_logging(&config) {
        report::tell(&format!("warning: {error}"));
    }
    let session = Session::new(engine.clone(), cli.json);
    let result = session.wait_for_earlier_work().and_then(|()| {
        let report = commands::run(&session, cli.command)?;
        commands::finish_copies(&session)?;
        Ok(report)
    });
    engine.close();
    result
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let json = cli.json;
    match run(cli) {
        Ok(report) => ExitCode::from(report.print(json)),
        Err(failed) => ExitCode::from(failed.print(json)),
    }
}
