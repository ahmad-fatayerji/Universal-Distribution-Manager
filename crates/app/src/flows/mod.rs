//! Multi-step dialogs: the flows that change files.

pub mod file_list;
mod games;
pub mod parts;
mod request;
mod run;
#[cfg(test)]
mod tests;

pub mod add_folder;
pub mod import_addon;
pub mod patch_create;
pub mod patch_open;
pub mod preview;
pub mod progress;
pub mod recovery;
