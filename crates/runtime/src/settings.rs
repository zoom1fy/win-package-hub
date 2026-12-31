//! Application settings: versioned JSON document with validation and atomic writes.
//!
//! # Loading
//!
//! * missing file → defaults are saved to disk and returned;
//! * valid file → parsed, validated and returned;
//! * corrupt file (invalid JSON or failed validation) → the file is **left untouched**,
//!   a copy is saved next to it as `<name>.corrupt-<timestamp>` and the store falls back
//!   to defaults with [`SettingsStore::load_warning`] set. The corrupt file keeps its
//!   original content until settings are explicitly updated.
//!
//! # Saving
//!
//! [`SettingsStore::update`] validates the new value, writes it to `<name>.tmp` in the
//! same directory, flushes it (`sync_all`) and atomically replaces the target file
//! (`MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` on Windows,
//! `rename` elsewhere). Only after the replacement succeeds is the in-memory value
//! updated, so a failed write never leaves the store out of sync with the disk.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use wingui_core::{InstallMode, InstallScope};

use crate::error::AppError;

/// Schema version written to `settings.json`.
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;

/// Lower bound for `history.retention_days` and `history.log_retention_days`.
pub const MIN_RETENTION_DAYS: u32 = 1;
/// Upper bound for `history.retention_days` and `history.log_retention_days`.
pub const MAX_RETENTION_DAYS: u32 = 3_650;
/// Lower bound for `history.max_entries`.
pub const MIN_HISTORY_ENTRIES: u32 = 100;
/// Upper bound for `history.max_entries`.
pub const MAX_HISTORY_ENTRIES: u32 = 1_000_000;

/// UI colour theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    /// Follow the operating system theme.
    #[default]
    System,
    /// Light theme.
    Light,
    /// Dark theme.
    Dark,
}

/// UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    /// Russian.
    #[default]
    Ru,
    /// English.
    En,
}

/// Application log verbosity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    /// Errors only.
    Error,
    /// Errors and warnings.
    Warn,
    /// Normal verbosity.
    #[default]
    Info,
    /// Verbose diagnostics.
    Debug,
    /// Everything, including protocol traces.
    Trace,
}

impl LogLevel {
    /// Lowercase tracing filter directive (`"info"`, `"debug"`, ...).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }
}

/// Install-related defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstallSettings {
    /// Default install scope offered in the install dialog (`any`, `user`, `machine`).
    pub default_scope: InstallScope,
    /// Default install mode (`default`, `silent`, `interactive`).
    pub default_mode: InstallMode,
    /// Pre-accept package agreements on behalf of the user (`--accept-package-agreements`).
    pub accept_package_agreements: bool,
    /// Pre-accept source agreements.
    pub accept_source_agreements: bool,
    /// Refresh sources automatically when needed (reserved; sources API lands in T5.1).
    pub auto_refresh_sources: bool,
    /// Skip installer dependencies by default.
    pub skip_dependencies: bool,
}

impl Default for InstallSettings {
    fn default() -> Self {
        Self {
            default_scope: InstallScope::Any,
            default_mode: InstallMode::Default,
            accept_package_agreements: false,
            accept_source_agreements: false,
            auto_refresh_sources: false,
            skip_dependencies: false,
        }
    }
}

/// UI preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    /// Colour theme.
    pub theme: Theme,
    /// Interface language.
    pub language: Language,
    /// Hide to the system tray on window close instead of exiting.
    pub close_to_tray: bool,
    /// Show desktop notifications for finished jobs.
    pub notifications: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            language: Language::Ru,
            close_to_tray: true,
            notifications: true,
        }
    }
}

/// Retention policy for job history and job logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistorySettings {
    /// Delete history entries older than this many days (`1..=3650`).
    pub retention_days: u32,
    /// Keep at most this many history entries (`100..=1_000_000`).
    pub max_entries: u32,
    /// Delete job log files older than this many days (`1..=3650`).
    pub log_retention_days: u32,
}

impl Default for HistorySettings {
    fn default() -> Self {
        Self {
            retention_days: 90,
            max_entries: 10_000,
            log_retention_days: 30,
        }
    }
}

/// Diagnostics preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AdvancedSettings {
    /// Application log verbosity.
    pub log_level: LogLevel,
}

impl Default for AdvancedSettings {
    fn default() -> Self {
        Self {
            log_level: LogLevel::Info,
        }
    }
}

/// Complete application settings document (`settings.json`).
///
/// Missing fields fall back to defaults so older/partial files keep loading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Schema version of this document (must equal [`SETTINGS_SCHEMA_VERSION`]).
    pub schema_version: u32,
    /// Install defaults.
    pub install: InstallSettings,
    /// UI preferences.
    pub ui: UiSettings,
    /// History and log retention.
    pub history: HistorySettings,
    /// Diagnostics preferences.
    pub advanced: AdvancedSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            install: InstallSettings::default(),
            ui: UiSettings::default(),
            history: HistorySettings::default(),
            advanced: AdvancedSettings::default(),
        }
    }
}

impl Settings {
    /// Validates all settings constraints.
    ///
    /// Returns [`AppError::InvalidRequest`] describing the first violated rule.
    pub fn validate(&self) -> Result<(), AppError> {
        if self.schema_version != SETTINGS_SCHEMA_VERSION {
            return Err(AppError::InvalidRequest(format!(
                "unsupported settings schema_version {} (expected {SETTINGS_SCHEMA_VERSION})",
                self.schema_version
            )));
        }
        if !(MIN_RETENTION_DAYS..=MAX_RETENTION_DAYS).contains(&self.history.retention_days) {
            return Err(AppError::InvalidRequest(format!(
                "history.retention_days must be between {MIN_RETENTION_DAYS} and {MAX_RETENTION_DAYS}, got {}",
                self.history.retention_days
            )));
        }
        if !(MIN_RETENTION_DAYS..=MAX_RETENTION_DAYS).contains(&self.history.log_retention_days) {
            return Err(AppError::InvalidRequest(format!(
                "history.log_retention_days must be between {MIN_RETENTION_DAYS} and {MAX_RETENTION_DAYS}, got {}",
                self.history.log_retention_days
            )));
        }
        if !(MIN_HISTORY_ENTRIES..=MAX_HISTORY_ENTRIES).contains(&self.history.max_entries) {
            return Err(AppError::InvalidRequest(format!(
                "history.max_entries must be between {MIN_HISTORY_ENTRIES} and {MAX_HISTORY_ENTRIES}, got {}",
                self.history.max_entries
            )));
        }
        Ok(())
    }
}

/// Persistent settings store with an in-memory cache.
///
/// All methods take `&self`; writes are serialized by an internal mutex.
pub struct SettingsStore {
    path: PathBuf,
    current: RwLock<Settings>,
    write_lock: Mutex<()>,
    load_warning: Option<String>,
}

impl SettingsStore {
    /// Loads settings from `path`, creating defaults when the file does not exist.
    ///
    /// Corrupt content never fails the load and never deletes the user's data: the
    /// original file is left untouched, a backup copy `<name>.corrupt-<timestamp>` is
    /// written next to it and a store with defaults plus [`SettingsStore::load_warning`]
    /// is returned. Only I/O errors that prevent reading the file (other than
    /// "not found") or saving fresh defaults are returned as errors.
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, AppError> {
        let path = path.into();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(AppError::Io(error)),
        };

        let (settings, warning) = match bytes {
            None => {
                let defaults = Settings::default();
                atomic_write(&path, &serialize_settings(&defaults)?)?;
                (defaults, None)
            }
            Some(bytes) => match parse_and_validate(&bytes) {
                Ok(settings) => (settings, None),
                Err(reason) => {
                    let warning = match backup_corrupt(&path, &bytes) {
                        Ok(backup) => {
                            format!(
                                "settings file {} is invalid ({reason}); using defaults; corrupt file saved as {}",
                                path.display(),
                                backup.display()
                            )
                        }
                        Err(error) => {
                            format!(
                                "settings file {} is invalid ({reason}); using defaults; failed to back up corrupt file: {error}",
                                path.display()
                            )
                        }
                    };
                    tracing::warn!("{warning}");
                    (Settings::default(), Some(warning))
                }
            },
        };

        Ok(Self {
            path,
            current: RwLock::new(settings),
            write_lock: Mutex::new(()),
            load_warning: warning,
        })
    }

    /// Path of the settings file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Warning produced while loading a corrupt settings file, if any.
    pub fn load_warning(&self) -> Option<&str> {
        self.load_warning.as_deref()
    }

    /// Returns a copy of the current settings.
    pub fn get(&self) -> Settings {
        self.read_current().clone()
    }

    /// Validates, atomically persists and applies new settings.
    ///
    /// On validation or write failure the in-memory settings stay unchanged and the
    /// previous file content is preserved (the temp file is removed).
    pub fn update(&self, settings: Settings) -> Result<Settings, AppError> {
        settings.validate()?;
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let bytes = serialize_settings(&settings)?;
        atomic_write(&self.path, &bytes)?;
        *self
            .current
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = settings.clone();
        Ok(settings)
    }

    fn read_current(&self) -> std::sync::RwLockReadGuard<'_, Settings> {
        self.current
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn parse_and_validate(bytes: &[u8]) -> Result<Settings, String> {
    let settings: Settings = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    settings.validate().map_err(|error| error.to_string())?;
    Ok(settings)
}

fn serialize_settings(settings: &Settings) -> Result<Vec<u8>, AppError> {
    let mut bytes = serde_json::to_vec_pretty(settings)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Writes a copy of the corrupt settings file as `<name>.corrupt-<timestamp>` in the same
/// directory and returns the backup path.
fn backup_corrupt(path: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("settings.json");
    let stamp = Utc::now().format("%Y%m%dT%H%M%S%.3fZ");
    let mut last_error = None;
    for attempt in 0..100u32 {
        let suffix = if attempt == 0 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let candidate = parent.join(format!("{file_name}.corrupt-{stamp}{suffix}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                file.write_all(bytes)?;
                file.sync_all()?;
                return Ok(candidate);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_error = Some(error);
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error.unwrap_or_else(|| std::io::Error::other("could not allocate backup file name")))
}

/// Atomically replaces `path` with `bytes`: write + sync `<name>.tmp`, then rename over
/// the destination in one filesystem operation.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| AppError::InvalidRequest("target path has no file name".into()))?;
    let tmp_path = parent.join(format!("{file_name}.tmp"));

    let result = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        replace_file(&tmp_path, path)
    })();

    if let Err(error) = result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(AppError::Io(error));
    }
    Ok(())
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    let from_wide = wide(from);
    let to_wide = wide(to);
    // SAFETY: both buffers are NUL-terminated UTF-16 strings that stay alive for the
    // duration of the call; MoveFileExW only reads them.
    let ok = unsafe {
        MoveFileExW(
            from_wide.as_ptr(),
            to_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_round_trip() {
        let settings = Settings::default();
        settings.validate().unwrap();
        assert_eq!(settings.schema_version, SETTINGS_SCHEMA_VERSION);
        let json = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, settings);
        assert_eq!(LogLevel::Debug.as_str(), "debug");
    }

    #[test]
    fn partial_json_falls_back_to_defaults() {
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings, Settings::default());
        let settings: Settings =
            serde_json::from_str(r#"{"ui":{"theme":"dark"},"history":{"retention_days":30}}"#)
                .unwrap();
        assert_eq!(settings.ui.theme, Theme::Dark);
        assert_eq!(settings.ui.language, Language::Ru);
        assert_eq!(settings.history.retention_days, 30);
        assert_eq!(settings.history.max_entries, 10_000);
        settings.validate().unwrap();
    }

    #[test]
    fn validation_rejects_out_of_range_values() {
        let mut settings = Settings::default();
        settings.history.retention_days = 0;
        assert!(matches!(
            settings.validate(),
            Err(AppError::InvalidRequest(_))
        ));
        settings = Settings::default();
        settings.history.retention_days = 3_651;
        assert!(settings.validate().is_err());
        settings = Settings::default();
        settings.history.log_retention_days = 0;
        assert!(settings.validate().is_err());
        settings = Settings::default();
        settings.history.max_entries = 99;
        assert!(settings.validate().is_err());
        settings = Settings::default();
        settings.history.max_entries = 1_000_001;
        assert!(settings.validate().is_err());
        settings = Settings::default();
        settings.schema_version = 2;
        assert!(settings.validate().is_err());
    }

    #[test]
    fn enums_serialize_as_snake_case() {
        let mut settings = Settings::default();
        settings.ui.theme = Theme::Dark;
        settings.ui.language = Language::En;
        settings.advanced.log_level = LogLevel::Debug;
        settings.install.default_scope = InstallScope::Machine;
        settings.install.default_mode = InstallMode::Silent;
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["ui"]["theme"], "dark");
        assert_eq!(json["ui"]["language"], "en");
        assert_eq!(json["advanced"]["log_level"], "debug");
        assert_eq!(json["install"]["default_scope"], "machine");
        assert_eq!(json["install"]["default_mode"], "silent");
    }

    #[test]
    fn unknown_enum_value_is_rejected() {
        let err = serde_json::from_str::<Settings>(r#"{"ui":{"theme":"neon"}}"#).unwrap_err();
        assert!(!err.to_string().is_empty());
    }
}
