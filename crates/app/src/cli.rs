//! Command line: normal start, opening a file, and the switches used to put the
//! app into a given state for design work and screenshots.

use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use udm_api::{TextScale, ThemeChoice};

#[derive(Debug, Clone, Parser)]
#[command(name = "udm", about = "Update, share and keep versions of large folders")]
pub struct Cli {
    /// A patch (.udmpatch), add-on (.udmaddon) or file list (.udmlist) to open.
    pub file: Option<PathBuf>,
    /// Use sample data and touch nothing on this computer.
    #[arg(long)]
    pub demo: bool,
    /// library, item, friends, transfers, settings, gallery
    #[arg(long)]
    pub page: Option<PageArg>,
    /// Which library item `--page item` and item dialogs refer to.
    #[arg(long, default_value_t = 0)]
    pub item: usize,
    /// overview, versions, profiles, files; or a settings section.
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
    #[arg(long, default_value = "full")]
    pub demo_state: DemoState,
    /// Open without taking focus.
    #[arg(long)]
    pub background: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PageArg {
    Library,
    Item,
    Friends,
    Transfers,
    Settings,
    Gallery,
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
    #[default]
    Full,
    Empty,
    Loading,
    Error,
    /// The data cannot be opened the first time.
    Unopened,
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
}
