//! The flows that change files, and the pieces they share.

pub mod choose;
pub mod file_list;
pub mod on_page;
pub mod parts;
pub mod pick;
pub mod request;
pub mod run;
#[cfg(test)]
mod tests;

pub mod add_folder;
pub mod change;
pub mod import_addon;
pub mod invitation;
pub mod people;
pub mod progress;
pub mod recovery;
