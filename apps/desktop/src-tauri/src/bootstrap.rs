//! Process bootstrap: tracing, runtime mode/data directory resolution, [`AppService`]
//! construction, Tauri `setup` hook, background tasks (event pump, service start, window-show
//! fallback) and graceful shutdown on application exit.
//!
//! # Environment variables
//!
//! * `WINGUI_FAKE_PROVIDER` — when set to `1`, `true`, `on` or `yes` (case-insensitive,
//!   surrounding whitespace ignored), the fake provider ([`FakeProvider::demo`] with artificial
//!   delays) is registered for development/demo runs. Any other value (unset, `0`, `false`,
//!   `off`, `no`, ...) selects the real [`WingetProvider`], which is the default.
//! * `WINGUI_DATA_DIR` — overrides the data directory (`%LOCALAPPDATA%\com.wingui.desktop`
//!   by default); relative values are resolved against the process working directory.
//! * `WINGUI_LOG` — tracing filter (for example `info`, `debug`, `wingui_desktop_lib=trace`);
//!   falls back to `RUST_LOG`, then to `info`.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Manager};
use tracing_subscriber::EnvFilter;
use wingui_runtime::{AppError, AppService};
use wingui_testkit::FakeProvider;
use wingui_winget::WingetProvider;

use crate::commands::show_main_window;
use crate::events::spawn_event_pump;
use crate::state::DesktopState;
use crate::SpectaBuilder;

/// Tracing filter used when neither `WINGUI_LOG` nor `RUST_LOG` is set.
pub const DEFAULT_LOG_FILTER: &str = "info";
/// Delay before the fake provider starts a mutation (visible progress in the fake runtime).
pub const FAKE_MUTATION_DELAY: Duration = Duration::from_millis(250);
/// Delay between the progress steps of a fake mutation.
pub const FAKE_STEP_DELAY: Duration = Duration::from_millis(50);
/// Minimum interval between progress-driven `JobUpdated` events.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(50);
/// Debounce of the post-mutation `installed` / `upgrades` refresh.
pub const REFRESH_DEBOUNCE: Duration = Duration::from_millis(250);
/// Fallback timeout after which the main window is shown even if the frontend never calls
/// `ui_ready`.
pub const WINDOW_FALLBACK_DELAY: Duration = Duration::from_secs(3);

/// Which providers [`create_service`] registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuntimeMode {
    /// Real [`WingetProvider`] (default; lazy, no winget access until the background health
    /// check started by [`AppService::start`]).
    Winget,
    /// [`FakeProvider::demo`] with artificial delays (`WINGUI_FAKE_PROVIDER=1`; no winget access).
    Fake,
    /// No providers registered (kept for tests of the empty-registry path).
    NoProviders,
}

impl RuntimeMode {
    /// Stable lowercase name for logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Winget => "winget",
            Self::Fake => "fake",
            Self::NoProviders => "no-providers",
        }
    }
}

/// Initializes tracing from `WINGUI_LOG` / `RUST_LOG` (default `info`).
///
/// Never panics: if a global subscriber is already installed, the call is a no-op.
pub fn init_tracing() {
    let filter = EnvFilter::try_from_env("WINGUI_LOG")
        .or_else(|_| EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();
}

/// Resolves the runtime mode from the `WINGUI_FAKE_PROVIDER` value.
///
/// The real winget provider is the default. Only an explicit `1`, `true`, `on` or `yes`
/// (case-insensitive, surrounding whitespace ignored) selects the fake provider; any other
/// value (unset, `0`, `false`, `off`, `no`, ...) keeps [`RuntimeMode::Winget`].
pub fn resolve_runtime_mode(value: Option<&str>) -> RuntimeMode {
    let fake = value.is_some_and(|value| {
        let value = value.trim();
        value.eq_ignore_ascii_case("1")
            || value.eq_ignore_ascii_case("true")
            || value.eq_ignore_ascii_case("on")
            || value.eq_ignore_ascii_case("yes")
    });
    if fake {
        RuntimeMode::Fake
    } else {
        RuntimeMode::Winget
    }
}

/// Data directory: `WINGUI_DATA_DIR` when set and non-blank, otherwise `default_dir`
/// (`app_local_data_dir()` in the Tauri app).
pub fn resolve_data_dir(env_override: Option<&OsStr>, default_dir: &Path) -> PathBuf {
    match env_override {
        Some(value) if !value.to_string_lossy().trim().is_empty() => PathBuf::from(value),
        _ => default_dir.to_path_buf(),
    }
}

/// Builds the runtime [`AppService`] for `data_dir`.
///
/// * [`RuntimeMode::Winget`] registers the real [`WingetProvider`]. `WingetProvider::new()`
///   is lazy (no COM/CLI work and no failure without winget); the background health check
///   spawned by [`AppService::start`] reports `Ready` or `Degraded`/`Unavailable` with a
///   reason code, and the UI shows its provider gate accordingly.
/// * [`RuntimeMode::Fake`] registers [`FakeProvider::demo`] with [`FAKE_MUTATION_DELAY`] and
///   [`FAKE_STEP_DELAY`], so install/uninstall/upgrade jobs animate progress for about a
///   second (250 ms start delay + 9 progress steps × 50 ms).
/// * [`RuntimeMode::NoProviders`] registers nothing (empty-registry path, tests).
///
/// Progress coalescing and refresh debounce are tuned for UI-friendly event rates.
pub fn create_service(
    data_dir: impl Into<PathBuf>,
    mode: RuntimeMode,
) -> Result<AppService, AppError> {
    let builder = AppService::builder(data_dir)
        .with_progress_interval(PROGRESS_INTERVAL)
        .with_refresh_debounce(REFRESH_DEBOUNCE);
    let builder = match mode {
        RuntimeMode::Winget => builder.with_provider(Arc::new(WingetProvider::new())),
        RuntimeMode::Fake => {
            let fake = FakeProvider::demo().with_delay(FAKE_MUTATION_DELAY);
            fake.set_step_delay(FAKE_STEP_DELAY);
            builder.with_provider(Arc::new(fake))
        }
        RuntimeMode::NoProviders => builder,
    };
    builder.build()
}

/// Tauri `setup` hook: mounts events, creates the runtime, wires the event pump and starts
/// background work.
///
/// Order matters and follows `docs/ipc.md`:
/// 1. register the specta event types (`mount_events`),
/// 2. build the service (settings, history DB, logs, providers), log the mode and paths,
/// 3. subscribe to the event bus (synchronously) and spawn the `app://event` pump,
/// 4. manage [`DesktopState`],
/// 5. spawn `AppService::start()` (health check + refresh task + restart recovery),
/// 6. spawn the window-show fallback timer (shows the still hidden window after
///    [`WINDOW_FALLBACK_DELAY`] if the frontend never calls `ui_ready`).
pub fn setup(
    app: &mut tauri::App,
    specta: &SpectaBuilder,
) -> Result<(), Box<dyn std::error::Error>> {
    specta.mount_events(app)?;

    let default_dir = app.path().app_local_data_dir()?;
    let env_dir = std::env::var_os("WINGUI_DATA_DIR");
    let data_dir = resolve_data_dir(env_dir.as_deref(), &default_dir);
    let mode = resolve_runtime_mode(std::env::var("WINGUI_FAKE_PROVIDER").ok().as_deref());

    let svc = create_service(&data_dir, mode)?;
    tracing::info!(
        runtime_mode = mode.as_str(),
        data_dir = %data_dir.display(),
        provider = match mode {
            RuntimeMode::Winget => "winget",
            RuntimeMode::Fake => "fake",
            RuntimeMode::NoProviders => "none",
        },
        "wingui runtime initialized"
    );
    if let Some(warning) = svc.settings_load_warning() {
        tracing::warn!(%warning, "settings were reset after a load problem");
    }

    // Subscribe before `start()` so the pump observes the health check and every later event.
    // The returned join handle is dropped on purpose: the task keeps running detached until the
    // event bus closes when the service is dropped at exit.
    let _pump = spawn_event_pump(app.handle().clone(), &svc);
    app.manage(DesktopState::new(svc.clone(), data_dir, mode));

    tauri::async_runtime::spawn(async move {
        if let Err(error) = svc.start().await {
            tracing::error!(
                code = error.code(),
                %error,
                "failed to start the runtime service"
            );
        }
    });
    spawn_window_fallback(app.handle().clone(), WINDOW_FALLBACK_DELAY);
    Ok(())
}

/// Spawns the timer that shows the main window if the frontend has not called `ui_ready`
/// within `delay` (for example because the WebView failed to load or a script crashed).
pub fn spawn_window_fallback(app: AppHandle, delay: Duration) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(delay).await;
        let already_ready = app
            .try_state::<DesktopState>()
            .is_some_and(|state| state.is_ui_ready());
        if already_ready {
            return;
        }
        tracing::warn!(
            delay_ms = delay.as_millis(),
            "frontend did not call ui_ready in time; showing the main window anyway"
        );
        if let Err(error) = show_main_window(&app) {
            tracing::error!(code = %error.code, message = %error.message, "window fallback failed");
        }
    });
}

/// Graceful runtime shutdown, called from the Tauri `RunEvent::Exit` handler.
///
/// Active jobs become `Interrupted(AppExit)` and are persisted, provider workers stop and the
/// history database is checkpointed. Idempotent and safe to call even if setup never managed
/// the state. `AppService::shutdown` is async; this runs on the main thread from the event-loop
/// callback (not inside a Tokio worker), so `tauri::async_runtime::block_on` is safe here.
pub fn shutdown_runtime(app: &AppHandle) {
    let Some(state) = app.try_state::<DesktopState>() else {
        return;
    };
    let svc = state.service().clone();
    tracing::info!("application is exiting; shutting down the runtime");
    tauri::async_runtime::block_on(svc.shutdown());
    tracing::info!("runtime shutdown complete");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn runtime_mode_defaults_to_winget_and_enables_fake_on_truthy_values() {
        assert_eq!(resolve_runtime_mode(None), RuntimeMode::Winget);
        assert_eq!(resolve_runtime_mode(Some("")), RuntimeMode::Winget);
        assert_eq!(resolve_runtime_mode(Some("   ")), RuntimeMode::Winget);
        assert_eq!(resolve_runtime_mode(Some("0")), RuntimeMode::Winget);
        assert_eq!(resolve_runtime_mode(Some(" 0 ")), RuntimeMode::Winget);
        assert_eq!(resolve_runtime_mode(Some("false")), RuntimeMode::Winget);
        assert_eq!(resolve_runtime_mode(Some("OFF")), RuntimeMode::Winget);
        assert_eq!(resolve_runtime_mode(Some("No")), RuntimeMode::Winget);
        assert_eq!(resolve_runtime_mode(Some("off")), RuntimeMode::Winget);
        assert_eq!(
            resolve_runtime_mode(Some("something-else")),
            RuntimeMode::Winget
        );
        assert_eq!(resolve_runtime_mode(Some("2")), RuntimeMode::Winget);

        assert_eq!(resolve_runtime_mode(Some("1")), RuntimeMode::Fake);
        assert_eq!(resolve_runtime_mode(Some(" 1 ")), RuntimeMode::Fake);
        assert_eq!(resolve_runtime_mode(Some("true")), RuntimeMode::Fake);
        assert_eq!(resolve_runtime_mode(Some("TRUE")), RuntimeMode::Fake);
        assert_eq!(resolve_runtime_mode(Some("On")), RuntimeMode::Fake);
        assert_eq!(resolve_runtime_mode(Some("yes")), RuntimeMode::Fake);
        assert_eq!(resolve_runtime_mode(Some(" Yes ")), RuntimeMode::Fake);

        assert_eq!(RuntimeMode::Winget.as_str(), "winget");
        assert_eq!(RuntimeMode::Fake.as_str(), "fake");
        assert_eq!(RuntimeMode::NoProviders.as_str(), "no-providers");
    }

    #[test]
    fn data_dir_prefers_non_blank_override() {
        let default = Path::new(r"C:\default\data");
        assert_eq!(resolve_data_dir(None, default), default.to_path_buf());
        assert_eq!(
            resolve_data_dir(Some(OsStr::new("")), default),
            default.to_path_buf()
        );
        assert_eq!(
            resolve_data_dir(Some(OsStr::new("   ")), default),
            default.to_path_buf()
        );
        assert_eq!(
            resolve_data_dir(Some(OsStr::new(r"D:\wingui-dev")), default),
            PathBuf::from(r"D:\wingui-dev")
        );
        let os: OsString = OsString::from(r"E:\custom dir");
        assert_eq!(
            resolve_data_dir(Some(&os), default),
            PathBuf::from(r"E:\custom dir")
        );
    }

    #[test]
    fn init_tracing_is_idempotent() {
        init_tracing();
        init_tracing();
    }

    #[test]
    fn create_service_winget_fake_and_empty_modes() {
        // Default mode: real winget provider, lazy until the background health check runs.
        let winget_dir = wingui_testkit::tempdir();
        let winget = create_service(winget_dir.path(), RuntimeMode::Winget).unwrap();
        let snapshot = winget.snapshot();
        assert_eq!(snapshot.providers.len(), 1);
        assert_eq!(snapshot.providers[0].id.as_str(), "winget");
        assert_eq!(
            snapshot.providers[0].status,
            wingui_core::ProviderStatus::Checking
        );
        assert!(snapshot.providers[0].capabilities.install);
        assert!(snapshot.providers[0].capabilities.uninstall);
        assert!(snapshot.providers[0].capabilities.upgrade);
        assert_eq!(winget.config().data_dir, winget_dir.path());

        let dir = wingui_testkit::tempdir();
        let svc = create_service(dir.path(), RuntimeMode::Fake).unwrap();
        let snapshot = svc.snapshot();
        assert_eq!(snapshot.providers.len(), 1);
        assert_eq!(snapshot.providers[0].id.as_str(), "fake");
        assert_eq!(svc.config().data_dir, dir.path());
        assert!(dir.path().join("settings.json").exists());
        assert!(dir.path().join("jobs.sqlite3").exists());

        let empty_dir = wingui_testkit::tempdir();
        let empty = create_service(empty_dir.path(), RuntimeMode::NoProviders).unwrap();
        assert!(empty.snapshot().providers.is_empty());
    }
}
