use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub accent: AccentChoice,
    pub reduce_motion: bool,
    pub text_scale: TextScale,

    /// Where kept versions are stored. `None` uses the default location.
    pub history_folder: Option<PathBuf>,
    /// Where new patches are saved, and the last one was. `None` leaves it to the
    /// app.
    pub patch_folder: Option<PathBuf>,
    pub default_retention: RetentionPolicy,

    /// Turns on networking. Off until the user shares or accepts something.
    pub sharing_enabled: bool,
    /// Bytes per second; `None` is unlimited.
    pub upload_limit: Option<u64>,
    pub download_limit: Option<u64>,
    /// While sharing is on, announce this device on the local network and find
    /// friends there, also without internet access.
    pub local_network_discovery: bool,
    /// Tell friends and group members which version is installed of the
    /// folders shared with them. Nothing is told while sharing is off.
    pub tell_installed_version: bool,
    /// Help when no direct connection is possible.
    pub use_relays: bool,
    pub custom_relay: Option<String>,

    pub app_updates: AppUpdatePolicy,
    /// Which versions of UDM itself are offered: `Stable` only finished ones,
    /// anything else early versions too. `None` until the person chooses, and
    /// then an early version of the app follows early ones and a finished one
    /// does not ([`AppUpdateStatus::early`] says which it is).
    pub app_channel: Option<Channel>,

    pub notify_versions: bool,

    /// What the close button of the window does.
    pub when_closed: WhenClosed,
    /// Where a minimised window goes.
    pub when_minimized: WhenMinimized,
    /// It was said once that UDM goes on in the tray.
    pub tray_told: bool,

    pub preset: Preset,
    /// Average block size in KiB. Advanced.
    pub block_kib: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            accent: AccentChoice::Graphite,
            reduce_motion: false,
            text_scale: TextScale::Normal,
            history_folder: None,
            patch_folder: None,
            default_retention: RetentionPolicy::LatestOnly,
            sharing_enabled: false,
            upload_limit: None,
            download_limit: None,
            local_network_discovery: true,
            tell_installed_version: true,
            use_relays: true,
            custom_relay: None,
            app_updates: AppUpdatePolicy::Notify,
            app_channel: None,
            notify_versions: true,
            when_closed: WhenClosed::Tray,
            when_minimized: WhenMinimized::Taskbar,
            tray_told: false,
            preset: Preset::Balanced,
            block_kib: 64,
        }
    }
}

/// Closing the window leaves UDM running in the tray, or ends it. Without a
/// tray it always ends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WhenClosed {
    #[default]
    Tray,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WhenMinimized {
    #[default]
    Taskbar,
    Tray,
}

/// The colour of what is chosen, sewn and pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AccentChoice {
    /// No colour: black or white, as the theme needs.
    #[default]
    Graphite,
    Teal,
    SlateBlue,
    Moss,
    Amber,
    /// The accent of Windows.
    Windows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TextScale {
    #[default]
    Normal,
    Large,
    Larger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AppUpdatePolicy {
    Never,
    #[default]
    Notify,
    /// Download in the background, install when the user restarts.
    Download,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppUpdateStatus {
    pub current: String,
    pub last_checked: Option<UnixTime>,
    pub state: AppUpdateState,
    /// Whether early versions are followed, as chosen or, without a choice, as
    /// the running version has it. To change it, set [`Settings::app_channel`]
    /// to `Some(Channel::Development)` or `Some(Channel::Stable)`.
    pub early: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppUpdateState {
    /// This build has no release channel configured, e.g. a developer build.
    NotConfigured,
    UpToDate,
    Available {
        version: String,
        notes: String,
        bytes: u64,
    },
    /// Will be applied when the app closes.
    ReadyToInstall {
        version: String,
        notes: String,
    },
}

#[cfg(test)]
mod tests {
    use serde::de::IntoDeserializer as _;
    use serde::de::value::{Error, MapDeserializer};

    use super::*;

    /// As stored before there was a tray: what is not in it takes its start.
    #[test]
    fn older_settings_stay_readable() {
        let stored = [("sharing_enabled", true)];
        let map: MapDeserializer<_, Error> = MapDeserializer::new(stored.into_iter());
        let settings = Settings::deserialize(map.into_deserializer()).expect("readable");
        let wanted = Settings { sharing_enabled: true, ..Settings::default() };
        assert_eq!(settings, wanted);
        assert_eq!(settings.when_closed, WhenClosed::Tray);
        assert_eq!(settings.when_minimized, WhenMinimized::Taskbar);
        assert!(!settings.tray_told);
    }
}
