//! `SettingsStore`: defaults, persistence, corrupt-file handling, validation and atomic
//! replacement without leftover temp files.

use std::fs;
use std::path::{Path, PathBuf};

use wingui_core::{InstallMode, InstallScope};
use wingui_runtime::{
    AppError, Language, LogLevel, Settings, SettingsStore, Theme, SETTINGS_SCHEMA_VERSION,
};
use wingui_testkit::tempdir;

fn custom_settings() -> Settings {
    let mut settings = Settings::default();
    settings.install.default_scope = InstallScope::User;
    settings.install.default_mode = InstallMode::Silent;
    settings.install.accept_package_agreements = true;
    settings.install.accept_source_agreements = true;
    settings.install.auto_refresh_sources = true;
    settings.install.skip_dependencies = true;
    settings.ui.theme = Theme::Dark;
    settings.ui.language = Language::En;
    settings.ui.close_to_tray = false;
    settings.ui.notifications = false;
    settings.history.retention_days = 30;
    settings.history.max_entries = 500;
    settings.history.log_retention_days = 7;
    settings.advanced.log_level = LogLevel::Debug;
    settings
}

fn file_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn corrupt_backups(dir: &Path) -> Vec<PathBuf> {
    let mut backups: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("settings.json.corrupt-"))
        })
        .collect();
    backups.sort();
    backups
}

#[test]
fn missing_file_creates_defaults_on_disk() {
    let dir = tempdir();
    let path = dir.path().join("settings.json");
    assert!(!path.exists());

    let store = SettingsStore::load(&path).unwrap();
    assert_eq!(store.get(), Settings::default());
    assert_eq!(store.get().schema_version, SETTINGS_SCHEMA_VERSION);
    assert!(store.load_warning().is_none());
    assert_eq!(store.path(), path.as_path());
    assert!(path.exists());

    let raw = fs::read_to_string(&path).unwrap();
    assert!(raw.ends_with('\n'));
    let on_disk: Settings = serde_json::from_str(&raw).unwrap();
    assert_eq!(on_disk, Settings::default());
    assert_eq!(on_disk.ui.theme, Theme::System);
    assert_eq!(on_disk.ui.language, Language::Ru);
    assert_eq!(on_disk.history.retention_days, 90);
    assert_eq!(on_disk.history.max_entries, 10_000);
    assert_eq!(on_disk.history.log_retention_days, 30);
    assert_eq!(on_disk.advanced.log_level, LogLevel::Info);

    // No temp file is left behind.
    assert_eq!(file_names(dir.path()), vec!["settings.json".to_owned()]);

    // Loading an existing valid file does not rewrite it.
    let before = fs::read(&path).unwrap();
    let reloaded = SettingsStore::load(&path).unwrap();
    assert_eq!(reloaded.get(), Settings::default());
    assert!(reloaded.load_warning().is_none());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn update_persists_and_a_new_store_reads_the_saved_value() {
    let dir = tempdir();
    let path = dir.path().join("settings.json");
    let store = SettingsStore::load(&path).unwrap();

    let new_settings = custom_settings();
    let updated = store.update(new_settings.clone()).unwrap();
    assert_eq!(updated, new_settings);
    assert_eq!(store.get(), new_settings);

    let on_disk: Settings = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(on_disk, new_settings);

    // A fresh store (as after an app restart) reads the persisted settings.
    let reloaded = SettingsStore::load(&path).unwrap();
    assert_eq!(reloaded.get(), new_settings);
    assert!(reloaded.load_warning().is_none());

    // Partial files keep loading: missing fields fall back to defaults, present ones win.
    fs::write(
        &path,
        r#"{"ui":{"theme":"light"},"history":{"max_entries":250}}"#,
    )
    .unwrap();
    let partial = SettingsStore::load(&path).unwrap();
    assert!(partial.load_warning().is_none());
    assert_eq!(partial.get().ui.theme, Theme::Light);
    assert_eq!(partial.get().ui.language, Language::Ru);
    assert_eq!(partial.get().history.max_entries, 250);
    assert_eq!(partial.get().history.retention_days, 90);
}

#[test]
fn corrupt_json_is_not_overwritten_but_backed_up_with_a_warning() {
    let dir = tempdir();
    let path = dir.path().join("settings.json");
    let corrupt = "{ \"schema_version\": 1, \"ui\": { this is not valid json";
    fs::write(&path, corrupt).unwrap();

    let store = SettingsStore::load(&path).unwrap();
    assert_eq!(store.get(), Settings::default());
    let warning = store
        .load_warning()
        .expect("corrupt load must produce a warning");
    assert!(
        warning.contains("corrupt") || warning.contains("invalid"),
        "{warning}"
    );
    assert!(warning.contains("settings.json.corrupt-"), "{warning}");

    // The original corrupt file is left untouched (not overwritten with defaults)...
    assert_eq!(fs::read_to_string(&path).unwrap(), corrupt);

    // ...and a backup copy with identical content exists next to it.
    let backups = corrupt_backups(dir.path());
    assert_eq!(
        backups.len(),
        1,
        "expected exactly one backup, got {backups:?}"
    );
    assert_eq!(fs::read_to_string(&backups[0]).unwrap(), corrupt);
    let backup_name = backups[0].file_name().unwrap().to_string_lossy();
    assert!(
        backup_name.starts_with("settings.json.corrupt-"),
        "{backup_name}"
    );

    // No stray temp files.
    assert!(!dir.path().join("settings.json.tmp").exists());

    // An explicit update replaces the corrupt file atomically; the backup remains intact.
    let updated = store.update(custom_settings()).unwrap();
    assert_eq!(updated, custom_settings());
    let on_disk: Settings = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(on_disk, custom_settings());
    assert_eq!(fs::read_to_string(&backups[0]).unwrap(), corrupt);

    // The warning belongs to the store instance that loaded the corrupt file.
    let clean = SettingsStore::load(&path).unwrap();
    assert!(clean.load_warning().is_none());
    assert_eq!(clean.get(), custom_settings());
}

#[test]
fn valid_json_with_invalid_values_is_treated_as_corrupt() {
    let dir = tempdir();
    let path = dir.path().join("settings.json");
    // Syntactically valid JSON, but retention_days violates the 1..=3650 rule.
    let invalid = r#"{"schema_version":1,"history":{"retention_days":0}}"#;
    fs::write(&path, invalid).unwrap();

    let store = SettingsStore::load(&path).unwrap();
    assert_eq!(store.get(), Settings::default());
    let warning = store
        .load_warning()
        .expect("invalid values must produce a warning");
    assert!(warning.contains("retention_days"), "{warning}");
    assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
    assert_eq!(corrupt_backups(dir.path()).len(), 1);

    // A file from a newer schema version is also preserved and not loaded silently.
    let future = r#"{"schema_version":99,"ui":{"theme":"dark"}}"#;
    fs::write(&path, future).unwrap();
    let store = SettingsStore::load(&path).unwrap();
    assert_eq!(store.get(), Settings::default());
    let warning = store.load_warning().unwrap();
    assert!(warning.contains("schema_version"), "{warning}");
    assert_eq!(fs::read_to_string(&path).unwrap(), future);
    assert_eq!(corrupt_backups(dir.path()).len(), 2);
}

#[test]
fn corrupt_unknown_enum_value_is_backed_up() {
    let dir = tempdir();
    let path = dir.path().join("settings.json");
    let invalid = r#"{"ui":{"theme":"neon"}}"#;
    fs::write(&path, invalid).unwrap();
    let store = SettingsStore::load(&path).unwrap();
    assert_eq!(store.get(), Settings::default());
    assert!(store.load_warning().is_some());
    assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
    assert_eq!(corrupt_backups(dir.path()).len(), 1);
}

#[test]
fn invalid_updates_are_rejected_and_neither_memory_nor_file_change() {
    let dir = tempdir();
    let path = dir.path().join("settings.json");
    let store = SettingsStore::load(&path).unwrap();
    let valid = custom_settings();
    store.update(valid.clone()).unwrap();
    let file_before = fs::read(&path).unwrap();

    let invalid_cases: Vec<(&str, Settings)> = vec![
        ("retention_days 0", {
            let mut s = valid.clone();
            s.history.retention_days = 0;
            s
        }),
        ("retention_days 3651", {
            let mut s = valid.clone();
            s.history.retention_days = 3_651;
            s
        }),
        ("log_retention_days 0", {
            let mut s = valid.clone();
            s.history.log_retention_days = 0;
            s
        }),
        ("log_retention_days 9999", {
            let mut s = valid.clone();
            s.history.log_retention_days = 9_999;
            s
        }),
        ("max_entries 99", {
            let mut s = valid.clone();
            s.history.max_entries = 99;
            s
        }),
        ("max_entries 1000001", {
            let mut s = valid.clone();
            s.history.max_entries = 1_000_001;
            s
        }),
        ("schema_version 2", {
            let mut s = valid.clone();
            s.schema_version = 2;
            s
        }),
    ];

    for (label, candidate) in invalid_cases {
        let error = store.update(candidate).unwrap_err();
        assert!(
            matches!(error, AppError::InvalidRequest(_)),
            "{label}: expected InvalidRequest, got {error:?}"
        );
        assert_eq!(error.code(), "invalid_request");
        assert_eq!(
            store.get(),
            valid,
            "{label}: in-memory settings must not change"
        );
        assert_eq!(
            fs::read(&path).unwrap(),
            file_before,
            "{label}: settings file must not change"
        );
        assert!(
            !dir.path().join("settings.json.tmp").exists(),
            "{label}: no temp file may remain"
        );
    }

    // Boundary values are accepted.
    let mut boundary = valid.clone();
    boundary.history.retention_days = 1;
    boundary.history.log_retention_days = 3_650;
    boundary.history.max_entries = 100;
    store.update(boundary.clone()).unwrap();
    assert_eq!(SettingsStore::load(&path).unwrap().get(), boundary);
    let mut upper = valid.clone();
    upper.history.retention_days = 3_650;
    upper.history.log_retention_days = 1;
    upper.history.max_entries = 1_000_000;
    store.update(upper.clone()).unwrap();
    assert_eq!(SettingsStore::load(&path).unwrap().get(), upper);
}

#[test]
fn repeated_updates_replace_the_file_atomically_without_leaving_temp_files() {
    let dir = tempdir();
    let path = dir.path().join("settings.json");
    let store = SettingsStore::load(&path).unwrap();

    for days in [10u32, 20, 30, 40, 50, 60] {
        let mut settings = Settings::default();
        settings.history.retention_days = days;
        settings.ui.theme = if days % 20 == 0 {
            Theme::Dark
        } else {
            Theme::Light
        };
        store.update(settings.clone()).unwrap();

        // After every write the directory contains only the settings file: the temp file
        // was renamed over the destination, never left behind.
        assert_eq!(file_names(dir.path()), vec!["settings.json".to_owned()]);
        let on_disk: Settings = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(on_disk, settings);
        assert_eq!(store.get(), settings);
        assert_eq!(SettingsStore::load(&path).unwrap().get(), settings);
    }

    // No lock/backup files were created by normal operation.
    assert!(!dir.path().join("settings.json.tmp").exists());
    assert!(corrupt_backups(dir.path()).is_empty());
}

#[test]
fn settings_validate_accepts_defaults_and_rejects_bad_values() {
    Settings::default().validate().unwrap();
    assert!(Settings {
        schema_version: 0,
        ..Settings::default()
    }
    .validate()
    .is_err());
    let mut settings = Settings::default();
    settings.history.retention_days = 3_651;
    assert!(settings.validate().is_err());
    let mut settings = Settings::default();
    settings.history.max_entries = 1_000_001;
    assert!(settings.validate().is_err());
}
