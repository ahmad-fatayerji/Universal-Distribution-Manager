//! One module for each group of commands; this one hands them out.

mod addons;
mod install;
mod library;
mod patch;
mod settings;
mod storage;
mod versions;
mod words;

use crate::args::{Command, ShareCommand};
use crate::report::{Failed, Report};
use crate::session::Session;

pub use storage::finish_copies;

pub fn run(session: &Session, command: Command) -> Result<Report, Failed> {
    match command {
        Command::List => library::list(session),
        Command::Discover => library::discover(session),
        Command::Add { path, name, exclude } => library::add(session, path, name, exclude),
        Command::Remove { item, confirm } => library::remove(session, &item, confirm.yes),
        Command::Scan { item } => library::scan(session, &item),
        Command::Check { item } => library::check(session, &item),
        Command::Show { item } => library::show(session, &item),
        Command::Rename { item, name } => library::rename(session, &item, &name),
        Command::Versions { item } => versions::list(session, &item),
        Command::Version(command) => versions::change(session, command),
        Command::Switch { item, version, choices } => install::switch(session, &item, &version, &choices),
        Command::Restore { item, choices } => install::restore(session, &item, &choices),
        Command::Addon(command) => addons::addon(session, command),
        Command::Profile(command) => addons::profile(session, command),
        Command::Patch(command) => patch::run(session, command),
        Command::ExportList { item, output } => patch::export_list(session, &item, &output),
        Command::Keep { item, policy, copy } => storage::keep(session, &item, policy.as_deref(), copy),
        Command::Storage => storage::overview(session),
        Command::CleanUp { item, confirm } => storage::clean_up(session, item.as_deref(), confirm.yes),
        Command::Recover { id, finish, restore } => install::recover(session, id.as_deref(), finish, restore),
        Command::Share(ShareCommand::Status) => settings::share_status(session),
        Command::Settings(command) => settings::run(session, command),
        Command::Diagnostics { output } => settings::diagnostics(session, &output),
    }
}
