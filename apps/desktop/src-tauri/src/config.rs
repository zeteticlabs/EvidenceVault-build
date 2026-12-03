//! What the app remembers between launches, in `settings.json` in the app config folder:
//! settings, whether the first-launch notice was acknowledged, recent case folders with their
//! names, and how many exhibits each case produced here. Paths and names only: never a
//! passphrase, password, key, message or document.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::error::{ApiError, ApiResult};
use crate::types::{RecentVault, Settings};
use crate::util::{create_private_dir, parse_tz};

/// File name inside the config folder.
pub const CONFIG_FILE: &str = "settings.json";
/// Most recent cases remembered.
pub const MAX_RECENTS: usize = 12;
/// Largest auto-lock time accepted (one day).
pub const MAX_AUTO_LOCK_MINUTES: u32 = 24 * 60;
/// Largest ±N context accepted from settings.
pub const MAX_CONTEXT_MESSAGES: u32 = 200;

/// The stored file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// File layout version.
    pub version: u32,
    pub overnight: crate::overnight::OvernightConfig,
    /// The first-launch notice was acknowledged.
    pub disclaimer_acknowledged: bool,
    /// The person's settings.
    pub settings: Settings,
    /// Recent cases, most recent first.
    pub recent_vaults: Vec<RecentVault>,
    /// Exhibits made per case folder.
    pub exhibits_made: BTreeMap<String, u64>,
    /// The optional assistant's switches (missing in older files: off).
    pub assistant: crate::assistant::AssistantConfig,
    /// Settings "Transcribe voice notes" (missing in older files: off).
    pub transcribe: crate::transcription::TranscribeConfig,
}

impl AppConfig {
    /// Reads the file, or starts fresh when it is missing or unreadable (a damaged settings
    /// file must never stop someone from opening their case).
    pub fn load(dir: &Path) -> AppConfig {
        let path = dir.join(CONFIG_FILE);
        let mut config = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<AppConfig>(&bytes).ok())
            .unwrap_or_default();
        config.version = 1;
        if validate_settings(&config.settings).is_err() {
            config.settings = Settings::default();
        }
        config
    }

    /// Writes the file atomically (temp file, then rename).
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        create_private_dir(dir)?;
        let bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        let tmp = dir.join(format!(".{CONFIG_FILE}.tmp"));
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, dir.join(CONFIG_FILE))
    }

    /// Puts a case at the top of the recent list.
    pub fn touch_recent(&mut self, path: &Path, case_name: &str) {
        let key = path.display().to_string();
        self.recent_vaults.retain(|r| r.path != key);
        self.recent_vaults.insert(
            0,
            RecentVault {
                path: key,
                case_name: case_name.to_string(),
                last_opened_utc: Utc::now(),
            },
        );
        self.recent_vaults.truncate(MAX_RECENTS);
    }

    /// Forgets a deleted case.
    pub fn forget(&mut self, path: &Path) {
        let key = path.display().to_string();
        self.recent_vaults.retain(|r| r.path != key);
        self.exhibits_made.remove(&key);
    }
}

/// Checks settings from the UI.
pub fn validate_settings(s: &Settings) -> ApiResult<()> {
    if s.auto_lock_minutes > MAX_AUTO_LOCK_MINUTES {
        return Err(ApiError::invalid(
            "Auto-lock can be at most one day (1440 minutes), or 0 for never.",
        ));
    }
    if s.context_messages > MAX_CONTEXT_MESSAGES {
        return Err(ApiError::invalid(format!(
            "Context can be at most {MAX_CONTEXT_MESSAGES} messages on each side."
        )));
    }
    if s.late_night_start_hour > 23 || s.late_night_end_hour > 23 {
        return Err(ApiError::invalid(
            "Late night starts and ends on an hour from 0 to 23.",
        ));
    }
    parse_tz(&s.default_timezone)?;
    Ok(())
}

/// The folder the config lives in, for messages.
pub fn config_file(dir: &Path) -> PathBuf {
    dir.join(CONFIG_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_recents() {
        let tmp = tempfile::tempdir().expect("tmp");
        let mut c = AppConfig::load(tmp.path());
        assert!(!c.disclaimer_acknowledged);
        c.disclaimer_acknowledged = true;
        c.touch_recent(Path::new("/a"), "A");
        c.touch_recent(Path::new("/b"), "B");
        c.touch_recent(Path::new("/a"), "A");
        c.save(tmp.path()).expect("save");
        let back = AppConfig::load(tmp.path());
        assert!(back.disclaimer_acknowledged);
        let paths: Vec<_> = back.recent_vaults.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(paths, ["/a", "/b"]);
    }

    #[test]
    fn damaged_file_starts_fresh() {
        let tmp = tempfile::tempdir().expect("tmp");
        fs::write(config_file(tmp.path()), b"{not json").expect("write");
        let c = AppConfig::load(tmp.path());
        assert!(!c.disclaimer_acknowledged);
        assert_eq!(c.settings.auto_lock_minutes, 5);
    }

    #[test]
    fn settings_are_checked() {
        let mut s = Settings::default();
        assert!(validate_settings(&s).is_ok());
        s.default_timezone = "Nowhere/Land".into();
        assert!(validate_settings(&s).is_err());
        s = Settings {
            auto_lock_minutes: 99_999,
            ..Settings::default()
        };
        assert!(validate_settings(&s).is_err());
    }
}
