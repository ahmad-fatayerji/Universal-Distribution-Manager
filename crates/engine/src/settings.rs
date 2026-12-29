//! Reading and saving settings. Everyone else reads them with `Inner::settings`.
//!
//! Saving applies them at once: limits and networking through `sharing`, the
//! update channel through `app_update`, and a new folder for kept versions
//! through a job after which the setting changes.

use std::sync::Arc;

use udm_api::{Event, Settings};
use udm_core::limits::{MAX_CHUNK_AVG, MIN_CHUNK_AVG};
use udm_core::{Error, ErrorKind, Result};

use crate::{Inner, app_update, keeping, sharing};

/// A lower limit would stall every transfer.
const MIN_BYTES_PER_SECOND: u64 = 1024;
const MAX_RELAY_CHARS: usize = 2048;

pub(crate) fn settings(engine: &Inner) -> Result<Settings> {
    engine.settings()
}

fn refuse(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::NotPossible, message)
}

/// Checks what would otherwise fail later, and tidies what was typed.
fn checked(mut settings: Settings) -> Result<Settings> {
    let block = settings.block_kib.saturating_mul(1024);
    if !block.is_power_of_two() || !(MIN_CHUNK_AVG..=MAX_CHUNK_AVG).contains(&block) {
        let (min, max) = (MIN_CHUNK_AVG / 1024, MAX_CHUNK_AVG / 1024);
        return Err(refuse(format!("the block size must be a power of two between {min} and {max} KiB")));
    }
    let limits = [settings.upload_limit, settings.download_limit];
    if limits.into_iter().flatten().any(|limit| limit < MIN_BYTES_PER_SECOND) {
        return Err(refuse("a speed limit must be at least 1 KB per second; leave it empty for no limit"));
    }
    if settings.patch_folder.as_ref().is_some_and(|folder| !folder.is_absolute()) {
        return Err(refuse("the folder for new patches must be a full path"));
    }
    settings.custom_relay = settings.custom_relay.map(|relay| relay.trim().to_owned()).filter(|r| !r.is_empty());
    if let Some(relay) = &settings.custom_relay
        && (relay.len() > MAX_RELAY_CHARS || !udm_network::is_relay_address(relay))
    {
        return Err(refuse("the relay must be a web address that begins with https://"));
    }
    Ok(settings)
}

/// Validates, saves, applies and tells everybody.
pub(crate) fn save_settings(engine: &Arc<Inner>, settings: Settings) -> Result<()> {
    let mut settings = checked(settings)?;
    let before = engine.settings()?;
    let folder = settings.history_folder.take();
    if folder != before.history_folder && !keeping::is_moving_to(engine, folder.as_ref()) {
        keeping::move_history(engine, folder)?;
    }
    engine.db.batch(|| {
        // Only the end of a move changes it, which may be right now.
        settings.history_folder = engine.settings()?.history_folder;
        engine.db.save_settings(&settings)
    })?;
    engine.emit(Event::SettingsChanged);
    app_update::settings_changed(engine, &before, &settings);
    sharing::settings_changed(engine)
}

#[cfg(test)]
mod tests {
    use udm_api::Backend;

    use super::*;
    use crate::testing::TestEngine;

    #[test]
    fn settings_are_checked_saved_and_announced() {
        let mut t = TestEngine::new();
        let mut events = t.engine.subscribe();
        let saved = t.engine.settings().unwrap();
        assert!(!saved.sharing_enabled, "networking is off until the user wants it");
        let refused = [
            Settings { upload_limit: Some(0), ..saved.clone() },
            Settings { download_limit: Some(1023), ..saved.clone() },
            Settings { custom_relay: Some("not an address".into()), ..saved.clone() },
            Settings { custom_relay: Some("ftp://relay.example".into()), ..saved.clone() },
            Settings { history_folder: Some("relative".into()), ..saved.clone() },
            Settings { patch_folder: Some("relative".into()), ..saved.clone() },
        ];
        let blocks = [0, 3, 100, 1 << 20, u32::MAX].map(|block_kib| Settings { block_kib, ..saved.clone() });
        for wrong in refused.into_iter().chain(blocks) {
            let error = t.engine.save_settings(wrong.clone()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::NotPossible, "{wrong:?}");
        }
        assert_eq!(t.engine.settings().unwrap(), saved);
        assert!(events.try_recv().is_err(), "nothing changed");
        let changed = Settings {
            block_kib: 128,
            notify_versions: !saved.notify_versions,
            upload_limit: Some(1 << 20),
            custom_relay: Some("  https://relay.example.org  ".into()),
            ..saved
        };
        t.engine.save_settings(changed.clone()).unwrap();
        assert!(matches!(events.try_recv(), Ok(Event::SettingsChanged)));
        t.reopen();
        let expected = Settings { custom_relay: Some("https://relay.example.org".into()), ..changed };
        assert_eq!(t.engine.settings().unwrap(), expected);
    }
}
