//! The UDM desktop app. It talks to the engine only through `udm_api::Backend`;
//! `backend.rs` opens the real engine, or the sample one with `--demo`.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod backend;
mod cli;
mod demo;
mod desktop;
mod dialogs;
mod flows;
mod instance;
mod motion;
mod nav;
mod pages;
mod panels;
mod setup;
mod shell;
mod store;
mod system;
mod theme;
mod ui;

#[cfg(test)]
mod real_tests;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

use clap::Parser as _;

fn main() {
    // The released program has no console: what stops it has to be in the log.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        tracing::error!("{panic}");
        report(panic);
    }));
    // A setup file, or uninstalling, shows only that: nothing of the app starts.
    if let Some(code) = setup::intercept() {
        std::process::exit(code);
    }
    let cli = cli::Cli::parse();
    app::run(cli);
}
