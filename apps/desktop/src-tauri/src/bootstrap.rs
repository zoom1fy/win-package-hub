//! Process bootstrap: tracing, runtime mode/data directory resolution, [`AppService`]
//! construction, Tauri `setup` hook, background tasks (event pump, service start, window-show
//! fallback) and graceful shutdown on application exit.
//!
//! # Environment variables
//!
//! * `WINGUI_FAKE_PROVIDER` — the fake provider is enabled unless this is `0`/`false`/`off`/`no`
//!   (default: enabled, so the shell is usable before the real winget provider lands in T2.2).
//!   When disabled, the service starts with an empty provider registry.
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
    /// [`FakeProvider::demo`] with artificial delays (default; no winget access).
    Fake,
    /// No providers registered (used to verify the empty-registry path; the real winget
    /// provider is wired in T2.2).
    NoProviders,
}

impl RuntimeMode {
    /// Stable lowercase name for logs.
    pub const fn as_str(self) -> &'static str {
        match self {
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
/// The fake provider is the default: only an explicit `0`, `false`, `off` or `no`
/// (case-insensitive, surrounding whitespace ignored) disables it.
pub fn resolve_runtime_mode(value: Option<&str>) -> RuntimeMode {
    let disabled = value.is_some_and(|value| {
        let value = value.trim();
        value.eq_ignore_ascii_case("0")
            || value.eq_ignore_ascii_case("false")
            || value.eq_ignore_ascii_case("off")
            || value.eq_ignore_ascii_case("no")
    });
    if disabled {
        RuntimeMode::NoProviders
    } else {
        RuntimeMode::Fake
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
/// * [`RuntimeMode::Fake`] registers [`FakeProvider::demo`] with [`FAKE_MUTATION_DELAY`] and
///   [`FAKE_STEP_DELAY`], so install/uninstall/upgrade jobs animate progress for about a
///   second (250 ms start delay + 9 progress steps × 50 ms).
/// * [`RuntimeMode::NoProviders`] registers nothing (the real winget provider arrives in T2.2).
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
        "wingui runtime initialized"
    );
    if mode == RuntimeMode::NoProviders {
        tracing::warn!(
            "WINGUI_FAKE_PROVIDER is disabled and no real provider is wired yet; \
             the provider list is empty until T2.2"
        );
    }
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
    fn runtime_mode_defaults_to_fake_and_disables_on_explicit_zero() {
        assert_eq!(resolve_runtime_mode(None), RuntimeMode::Fake);
        assert_eq!(resolve_runtime_mode(Some("")), RuntimeMode::Fake);
        assert_eq!(resolve_runtime_mode(Some("1")), RuntimeMode::Fake);
        assert_eq!(resolve_runtime_mode(Some("yes")), RuntimeMode::Fake);
        assert_eq!(resolve_runtime_mode(Some("0")), RuntimeMode::NoProviders);
        assert_eq!(resolve_runtime_mode(Some(" 0 ")), RuntimeMode::NoProviders);
        assert_eq!(
            resolve_runtime_mode(Some("false")),
            RuntimeMode::NoProviders
        );
        assert_eq!(resolve_runtime_mode(Some("OFF")), RuntimeMode::NoProviders);
        assert_eq!(resolve_runtime_mode(Some("No")), RuntimeMode::NoProviders);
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
    fn create_service_fake_and_empty_modes() {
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
