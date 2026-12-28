//! The UDM desktop app. It talks to the engine only through `udm_api::Backend`.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod backend;
mod cli;
mod demo;
mod dialogs;
mod flows;
mod instance;
mod motion;
mod nav;
mod pages;
mod panels;
mod shell;
mod store;
mod system;
mod theme;
mod ui;

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

use clap::Parser as _;

fn main() {
    let cli = cli::Cli::parse();
    app::run(cli);
}
