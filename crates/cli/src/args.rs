//! What can be typed.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

/// Differential distribution and version management for large folders.
///
/// An item is given by its name, its id or its folder; a version by its number
/// or name, the start of its id, or `current`.
///
/// Exit codes: 0 done, 1 failed, 2 wrong usage, 3 not found, 4 busy (for
/// example the app is open), 5 nothing was changed because --yes is missing,
/// 6 refused, 7 cancelled, 8 an interrupted update has to be dealt with first,
/// 9 "check" found differences.
#[derive(Debug, Parser)]
#[command(name = "udm-cli", version, max_term_width = 100)]
pub struct Cli {
    /// Use a data folder of its own instead of the app's.
    #[arg(long, global = true, value_name = "FOLDER")]
    pub data: Option<PathBuf>,
    /// Print results as JSON.
    #[arg(long, global = true)]
    pub json: bool,
    /// Use a device identity that lasts for this command only.
    #[arg(long, global = true, hide = true)]
    pub ephemeral_identity: bool,
    #[command(subcommand)]
    pub command: Command,
}

/// Confirms something that changes or deletes.
#[derive(Debug, Args)]
pub struct Confirm {
    /// Do it. Without this, only what would happen is shown.
    #[arg(long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct InstallChoices {
    #[command(flatten)]
    pub confirm: Confirm,
    /// Keep the installed version, to return to it without a download.
    #[arg(long, conflicts_with = "discard_previous")]
    pub keep_previous: bool,
    /// Do not keep the installed version.
    #[arg(long)]
    pub discard_previous: bool,
    /// What to do with files you changed that the update would replace.
    #[arg(long, value_enum, default_value_t = Conflicts::Stop)]
    pub conflicts: Conflicts,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Conflicts {
    /// Change nothing.
    Stop,
    /// Install and keep your files beside the new ones.
    KeepCopies,
    /// Replace your files.
    Overwrite,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List the items of the library.
    List,
    /// Find installed games.
    Discover,
    /// Add a folder or file. Nothing is moved or copied.
    Add {
        path: PathBuf,
        #[arg(long)]
        name: Option<String>,
        /// Leave out files that match, for example "saves/**".
        #[arg(long = "exclude", value_name = "PATTERN")]
        exclude: Vec<String>,
    },
    /// Forget an item and what is kept of it. Its files stay.
    Remove {
        item: String,
        #[command(flatten)]
        confirm: Confirm,
    },
    /// Record what is in the folder now as a version.
    Scan { item: String },
    /// Read every file and compare it with the installed version.
    Check { item: String },
    /// Show one item with its versions.
    Show { item: String },
    /// Give an item another name.
    Rename { item: String, name: String },
    /// List the versions of an item.
    Versions { item: String },
    /// Describe, compare and keep versions.
    #[command(subcommand)]
    Version(VersionCommand),
    /// Change the folder to another version.
    Switch {
        item: String,
        version: String,
        #[command(flatten)]
        choices: InstallChoices,
    },
    /// Undo changes to the files of the installed version.
    Restore {
        item: String,
        #[command(flatten)]
        choices: InstallChoices,
    },
    /// Work with add-ons.
    #[command(subcommand)]
    Addon(AddonCommand),
    /// Work with profiles.
    #[command(subcommand)]
    Profile(ProfileCommand),
    /// Create, inspect and apply offline patches.
    #[command(subcommand)]
    Patch(PatchCommand),
    /// Write an item's version information to a file for a publisher.
    ExportList { item: String, output: PathBuf },
    /// Say what to keep of an item: how many earlier versions, and whether a
    /// copy of the installed one. Without either, show what is kept.
    Keep {
        item: String,
        /// latest, previous, last:N, all, pinned, list or budget:SIZE (such as
        /// budget:20GB).
        policy: Option<String>,
        /// Keep a copy of the installed version, so that you can go back after
        /// its launcher or another program updates it.
        #[arg(long, value_enum)]
        copy: Option<Toggle>,
    },
    /// Show what takes how much space.
    Storage,
    /// Free up space.
    CleanUp {
        item: Option<String>,
        #[command(flatten)]
        confirm: Confirm,
    },
    /// List interrupted updates, or finish or undo one.
    Recover {
        id: Option<String>,
        /// Finish the update.
        #[arg(long = "continue", requires = "id", conflicts_with = "restore")]
        finish: bool,
        /// Restore the previous files.
        #[arg(long, requires = "id")]
        restore: bool,
    },
    /// Sharing with friends and groups.
    #[command(subcommand)]
    Share(ShareCommand),
    /// Show or change settings.
    #[command(subcommand)]
    Settings(SettingsCommand),
    /// Write a report for a fault, without paths, names or keys.
    Diagnostics { output: PathBuf },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Toggle {
    On,
    Off,
}

#[derive(Debug, Subcommand)]
pub enum VersionCommand {
    /// Set the number, name, release date or notes of a version.
    Set {
        item: String,
        version: String,
        #[arg(long)]
        number: Option<String>,
        #[arg(long)]
        name: Option<String>,
        /// Year-month-day, such as 2026-12-28.
        #[arg(long, value_name = "DATE")]
        released: Option<String>,
        #[arg(long)]
        notes: Option<String>,
    },
    /// Say how one version relates to another.
    Relate { item: String, version: String, relation: Relation, other: String },
    /// Keep a version whatever the setting says. It is kept when this app
    /// replaces it; when another program does, only with a safety copy
    /// (`keep ITEM --copy on`).
    Pin { item: String, version: String },
    /// Let the setting decide about a version again.
    Unpin { item: String, version: String },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Relation {
    Newer,
    Older,
    Alternative,
    Different,
    Clear,
}

#[derive(Debug, Subcommand)]
pub enum AddonCommand {
    List {
        item: String,
    },
    /// Import from a folder of changed files, a modified copy, an add-on file,
    /// or what is different in the item's own folder.
    Import {
        item: String,
        #[arg(long)]
        name: String,
        #[arg(long, value_name = "FOLDER", group = "source")]
        folder: Option<PathBuf>,
        #[arg(long, value_name = "FOLDER", group = "source")]
        copy: Option<PathBuf>,
        #[arg(long, value_name = "FILE", group = "source")]
        file: Option<PathBuf>,
        #[arg(long, group = "source")]
        current_changes: bool,
    },
    Export {
        item: String,
        addon: String,
        output: PathBuf,
    },
    Delete {
        item: String,
        addon: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    List {
        item: String,
    },
    Create {
        item: String,
        name: String,
        #[arg(long = "addon")]
        addons: Vec<String>,
    },
    /// Set the add-ons in order; later ones win. Append ":off" to leave one off.
    Set {
        item: String,
        profile: String,
        #[arg(long = "addon")]
        addons: Vec<String>,
    },
    Duplicate {
        item: String,
        profile: String,
        name: String,
    },
    Rename {
        item: String,
        profile: String,
        name: String,
    },
    Delete {
        item: String,
        profile: String,
    },
    /// Apply a profile, or "original" for the files without add-ons.
    Switch {
        item: String,
        profile: String,
        #[command(flatten)]
        choices: InstallChoices,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Preset {
    Fast,
    Balanced,
    Smallest,
}

#[derive(Debug, clap::Args)]
pub struct NewPatch {
    /// The folder with the new version.
    #[arg(long, value_name = "FOLDER", group = "target", required_unless_present = "new_version")]
    pub new: Option<PathBuf>,
    /// The item whose version is the new one; --item if not given.
    #[arg(long, value_name = "ITEM", requires = "new_version")]
    pub new_item: Option<String>,
    /// A version that the app knows as the new one.
    #[arg(long, value_name = "VERSION", group = "target")]
    pub new_version: Option<String>,
    /// The folder with the old version.
    #[arg(long, value_name = "FOLDER", group = "base", required_unless_present_any = ["list", "version"])]
    pub old: Option<PathBuf>,
    /// Version information exported by whoever has the old version.
    #[arg(long, value_name = "FILE", group = "base")]
    pub list: Option<PathBuf>,
    /// A version of this item that the app knows as the old one.
    #[arg(long)]
    pub item: Option<String>,
    #[arg(long, group = "base", requires = "item")]
    pub version: Option<String>,
    #[arg(long, short)]
    pub output: PathBuf,
    #[arg(long, value_enum, default_value_t = Preset::Balanced)]
    pub preset: Preset,
    #[arg(long)]
    pub label: Option<String>,
    #[arg(long, default_value = "")]
    pub notes: String,
}

#[derive(Debug, Subcommand)]
pub enum PatchCommand {
    /// Create a patch between two versions that are on this computer.
    Create(Box<NewPatch>),
    Inspect {
        file: PathBuf,
    },
    /// Apply a patch to a folder, which need not be in the library.
    Apply {
        file: PathBuf,
        #[arg(long, value_name = "FOLDER")]
        to: PathBuf,
        #[command(flatten)]
        choices: InstallChoices,
    },
}

#[derive(Debug, Subcommand)]
pub enum ShareCommand {
    /// Show this device, friends, groups and what they share.
    Status,
}

#[derive(Debug, Subcommand)]
pub enum SettingsCommand {
    Show,
    /// Change one setting, for example "upload-limit 500" (KB/s) or "none".
    Set {
        key: String,
        value: String,
    },
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::Cli;

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }
}
