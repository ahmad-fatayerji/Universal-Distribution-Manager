//! Command line: normal start, opening a file, and the switches used to put the
//! app into a given state for design work and screenshots.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use udm_api::{TextScale, ThemeChoice};

/// Says the same as `--data` to an app that is started without arguments, as the
/// updater does.
pub const DATA_VARIABLE: &str = "UDM_DATA";

/// Says the same as `--background` to an app that is started without arguments:
/// one that the updater brings back after being quit from the tray stays there.
pub const BACKGROUND_VARIABLE: &str = "UDM_BACKGROUND";

/// The data folder that `value`, taken from the environment, asks for.
pub fn data_from(value: Option<OsString>, demo: bool) -> Option<PathBuf> {
    value.filter(|folder| !demo && !folder.is_empty()).map(PathBuf::from)
}

#[derive(Debug, Clone, Parser)]
#[command(name = "udm", about = "Small patches for big folders")]
pub struct Cli {
    /// A patch (.udmpatch), add-on (.udmaddon) or file list (.udmlist) to open.
    pub file: Option<PathBuf>,
    /// Use sample data and touch nothing on this computer.
    #[arg(long)]
    pub demo: bool,
    /// Keep the app's data in this folder instead of this user's, for example on
    /// a USB drive or to try something out.
    #[arg(long, value_name = "FOLDER", conflicts_with = "demo")]
    pub data: Option<PathBuf>,
    /// home, folder, new-patch, apply-patch, people, activity, settings
    #[arg(long)]
    pub page: Option<PageArg>,
    /// Which folder `--page folder` and folder dialogs refer to.
    #[arg(long, default_value_t = 0)]
    pub item: usize,
    /// versions, profiles (add-ons), files; or a settings section.
    #[arg(long)]
    pub tab: Option<String>,
    /// Opens a dialog at start.
    #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(crate::shell::DIALOG_NAMES))]
    pub dialog: Option<String>,
    #[arg(long)]
    pub theme: Option<ThemeArg>,
    #[arg(long)]
    pub text_scale: Option<ScaleArg>,
    /// Window size as WIDTHxHEIGHT.
    #[arg(long, value_parser = parse_size)]
    pub size: Option<(f32, f32)>,
    #[arg(long, default_value = "calm")]
    pub demo_state: DemoState,
    /// Start in the tray, without a window.
    #[arg(long)]
    pub background: bool,
    /// Open the window without taking the focus.
    #[arg(long)]
    pub no_focus: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PageArg {
    Home,
    Folder,
    NewPatch,
    ApplyPatch,
    People,
    Activity,
    Settings,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ThemeArg {
    System,
    Light,
    Dark,
}

impl From<ThemeArg> for ThemeChoice {
    fn from(value: ThemeArg) -> Self {
        match value {
            ThemeArg::System => Self::System,
            ThemeArg::Light => Self::Light,
            ThemeArg::Dark => Self::Dark,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ScaleArg {
    Normal,
    Large,
    Larger,
}

impl From<ScaleArg> for TextScale {
    fn from(value: ScaleArg) -> Self {
        match value {
            ScaleArg::Normal => Self::Normal,
            ScaleArg::Large => Self::Large,
            ScaleArg::Larger => Self::Larger,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum DemoState {
    /// A few folders on an ordinary day: nothing is wrong and nothing runs.
    #[default]
    Calm,
    /// Everything at once: a folder in every state and a task of every kind.
    Full,
    Empty,
    Loading,
    Error,
    /// The data cannot be opened the first time.
    Unopened,
    /// The full sample world with sharing switched off.
    Private,
    /// Sharing on, with no friends or groups yet.
    Alone,
}

fn parse_size(text: &str) -> Result<(f32, f32), String> {
    let (width, height) = text.split_once(['x', 'X']).ok_or("use WIDTHxHEIGHT, e.g. 1120x760")?;
    let number = |part: &str| part.trim().parse::<f32>().ok().filter(|v| *v >= 100.0 && *v <= 10_000.0);
    match (number(width), number(height)) {
        (Some(width), Some(height)) => Ok((width, height)),
        _ => Err("width and height must be between 100 and 10000".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_parsed_and_bounded() {
        assert_eq!(parse_size("860x560"), Ok((860.0, 560.0)));
        assert!(parse_size("860").is_err());
        assert!(parse_size("0x0").is_err());
    }

    #[test]
    fn sample_data_ignores_a_data_folder_from_the_environment() {
        let folder = || Some(OsString::from("E:/UDM"));
        assert_eq!(data_from(folder(), false), Some(PathBuf::from("E:/UDM")));
        assert_eq!(data_from(folder(), true), None);
        assert_eq!(data_from(Some(OsString::new()), false), None);
    }
}
