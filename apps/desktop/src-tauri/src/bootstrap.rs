//! Process bootstrap: tracing, runtime mode/data directory resolution, [`AppService`]
//! construction, Tauri `setup` hook, background tasks (event pump, desktop notification task,
//! service start, window-show fallback), tray creation and graceful shutdown on application
//! exit.
//!
//! # Environment variables
//!
//! * `WPH_FAKE_PROVIDER` — when set to `1`, `true`, `on` or `yes` (case-insensitive,
//!   surrounding whitespace ignored), the fake provider ([`FakeProvider::demo`] with artificial
//!   delays) is registered for development/demo runs. Any other value (unset, `0`, `false`,
//!   `off`, `no`, ...) selects the real [`WingetProvider`], which is the default.
//! * `WPH_DATA_DIR` — overrides the data directory (`%LOCALAPPDATA%\com.winpackagehub.desktop`
//!   by default); relative values are resolved against the process working directory.
//! * `WPH_LOG` — tracing filter (for example `info`, `debug`, `wingui_desktop_lib=trace`);
//!   falls back to `RUST_LOG`, then to `info`.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use tauri::{AppHandle, Manager};
use tracing_appender::non_blocking::{NonBlockingBuilder, WorkerGuard};
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;
use wingui_runtime::{AppError, AppService};
use wingui_testkit::FakeProvider;
use wingui_winget::WingetProvider;

use crate::commands::{show_main_window, MAIN_WINDOW_LABEL};
use crate::events::spawn_event_pump;
use crate::lifecycle::{create_tray, TRAY_ID};
use crate::notifications::spawn_notification_task;
use crate::state::DesktopState;
use crate::SpectaBuilder;

/// Tracing filter used when neither `WPH_LOG` nor `RUST_LOG` is set.
pub const DEFAULT_LOG_FILTER: &str = "info";
/// Bundle identifier matching `tauri.conf.json` (used for the default data directory).
pub const APP_IDENTIFIER: &str = "com.winpackagehub.desktop";
/// File name prefix of the daily rolling application log (`win-package-hub.log.YYYY-MM-DD` in UTC).
pub const APP_LOG_FILE_PREFIX: &str = "win-package-hub.log";
/// Application log files (`<data_dir>/logs/win-package-hub.log.*`) older than this many days are
/// removed at startup.
pub const APP_LOG_RETENTION_DAYS: u32 = 14;

/// Keeps the non-blocking file appender worker alive for the whole process lifetime.
static APP_LOG_GUARD: Mutex<Option<WorkerGuard>> = Mutex::new(None);
/// The panic hook wraps the hook that was installed before us, at most once.
static PANIC_HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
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
/// Default WebView zoom factor (110%): the UI was calibrated a bit too compact.
pub const APP_UI_ZOOM: f64 = 1.1;

/// Which providers [`create_service`] registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuntimeMode {
    /// Real [`WingetProvider`] (default; lazy, no winget access until the background health
    /// check started by [`AppService::start`]).
    Winget,
    /// [`FakeProvider::demo`] with artificial delays (`WPH_FAKE_PROVIDER=1`; no winget access).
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

/// Application log directory (`<data_dir>/logs`); job logs live in its `jobs` subdirectory.
pub fn app_logs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

/// Resolves the data directory before a Tauri app exists: `WPH_DATA_DIR` when set and
/// non-blank, otherwise `%LOCALAPPDATA%\com.winpackagehub.desktop` (the same default Tauri's
/// `app_local_data_dir()` yields on Windows).
pub fn resolve_bootstrap_data_dir() -> PathBuf {
    if let Some(value) = std::env::var_os("WPH_DATA_DIR") {
        if !value.to_string_lossy().trim().is_empty() {
            return PathBuf::from(value);
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if !local.to_string_lossy().trim().is_empty() {
            return PathBuf::from(local).join(APP_IDENTIFIER);
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        if !profile.to_string_lossy().trim().is_empty() {
            return PathBuf::from(profile)
                .join("AppData")
                .join("Local")
                .join(APP_IDENTIFIER);
        }
    }
    std::env::temp_dir().join(APP_IDENTIFIER)
}

fn tracing_filter() -> EnvFilter {
    EnvFilter::try_from_env("WPH_LOG")
        .or_else(|_| EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER))
}

/// Initializes tracing from `WPH_LOG` / `RUST_LOG` (default `info`) and installs the
/// panic hook.
///
/// Logs go to `<data_dir>/logs/win-package-hub.log.YYYY-MM-DD` (daily rolling, UTC) through a
/// non-blocking writer. In debug builds a console layer on stdout is kept; in release the
/// console layer writes to stderr (which is normally detached for the Windows GUI binary).
/// If the log directory/file cannot be created, the error is written to stderr and tracing
/// falls back to the console layer only.
///
/// Never panics: if a global subscriber is already installed, the tracing setup is a no-op.
pub fn init_tracing() {
    install_panic_hook();
    let log_dir = app_logs_dir(&resolve_bootstrap_data_dir());
    init_tracing_in(&log_dir);
}

/// Same as [`init_tracing`], but with an explicit log directory (used by tests/bootstrap
/// when the data directory is already known).
pub(crate) fn init_tracing_in(log_dir: &Path) {
    install_panic_hook();
    let filter = tracing_filter();
    let log_dir = log_dir.to_path_buf();
    let prepared = (|| {
        std::fs::create_dir_all(&log_dir).map_err(|error| {
            eprintln!(
                "win-package-hub: cannot create log directory {}: {error}; logging to console only",
                log_dir.display()
            );
            error
        })?;
        let appender = RollingFileAppender::builder()
            .rotation(Rotation::DAILY)
            .filename_prefix(APP_LOG_FILE_PREFIX)
            .build(&log_dir)
            .map_err(|error| {
                eprintln!(
                    "win-package-hub: cannot open log file in {}: {error}; logging to console only",
                    log_dir.display()
                );
                io::Error::other(error.to_string())
            })?;
        let (non_blocking, guard) = NonBlockingBuilder::default()
            .lossy(false)
            .thread_name("win-package-hub-log")
            .finish(appender);
        Ok::<_, io::Error>((non_blocking, guard))
    })();

    let (non_blocking, guard) = match prepared {
        Ok(prepared) => prepared,
        Err(_) => {
            init_console_only(tracing_filter());
            return;
        }
    };
    let file_layer = tracing_subscriber::fmt::layer()
        .with_target(true)
        .with_ansi(false)
        .with_writer(non_blocking.clone());

    #[cfg(debug_assertions)]
    let result = {
        let console_layer = tracing_subscriber::fmt::layer()
            .with_target(true)
            .with_writer(std::io::stdout);
        tracing_subscriber::registry()
            .with(filter)
            .with(console_layer)
            .with(file_layer)
            .try_init()
    };
    #[cfg(not(debug_assertions))]
    let result = {
        let console_layer = tracing_subscriber::fmt::layer()
            .with_target(true)
            .with_ansi(false)
            .with_writer(std::io::stderr);
        tracing_subscriber::registry()
            .with(filter)
            .with(console_layer)
            .with(file_layer)
            .try_init()
    };

    match result {
        Ok(()) => {
            let mut slot = APP_LOG_GUARD
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *slot = Some(guard);
        }
        Err(_) => {
            // A global subscriber is already installed; drop the unused worker guard.
            drop(non_blocking);
            drop(guard);
        }
    }
}

fn init_console_only(filter: EnvFilter) {
    #[cfg(debug_assertions)]
    let result = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();
    #[cfg(not(debug_assertions))]
    let result = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .try_init();
    let _ = result;
}

/// Flushes and stops the non-blocking file logging worker (called on graceful exit after
/// the final shutdown log lines were emitted). Idempotent.
pub fn flush_app_logs() {
    let guard = APP_LOG_GUARD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    drop(guard);
}

/// Prunes application log files (`win-package-hub.log*`) in `logs_dir` whose last modification time
/// is older than `days` days. Returns the number of removed files. Non-log files and
/// subdirectories are ignored; a missing directory counts as zero files.
pub fn prune_old_app_logs(logs_dir: &Path, days: u32) -> io::Result<usize> {
    let seconds = u64::from(days.max(1)) * 24 * 60 * 60;
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(seconds))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    prune_old_app_logs_before(logs_dir, cutoff)
}

/// Prunes application log files last modified before `cutoff`.
pub fn prune_old_app_logs_before(logs_dir: &Path, cutoff: SystemTime) -> io::Result<usize> {
    let entries = match std::fs::read_dir(logs_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut removed = 0usize;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let is_app_log = name == APP_LOG_FILE_PREFIX
            || name
                .strip_prefix(APP_LOG_FILE_PREFIX)
                .is_some_and(|rest| rest.starts_with('.'));
        if !is_app_log {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !metadata.is_file() {
            continue;
        }
        let modified = metadata.modified()?;
        if modified < cutoff {
            match std::fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(removed)
}

/// Installs a panic hook that logs the panic (message, location, thread, optional
/// backtrace) through `tracing` and then delegates to the previously installed hook.
/// Idempotent and safe to call from tests.
pub fn install_panic_hook() {
    if PANIC_HOOK_INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            log_panic_info(info);
        }));
        previous(info);
    }));
}

/// Extracts a printable message from a panic payload.
pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

fn panic_backtrace() -> Option<String> {
    let enabled = std::env::var_os("RUST_BACKTRACE")
        .map(|value| {
            let value = value.to_string_lossy();
            !value.is_empty() && value != "0"
        })
        .unwrap_or(false);
    enabled.then(|| std::backtrace::Backtrace::force_capture().to_string())
}

/// Logs one panic through `tracing` without panicking inside the hook.
pub fn log_panic_info(info: &std::panic::PanicHookInfo<'_>) {
    let message = panic_message(info.payload());
    let location = info.location().map(|location| {
        format!(
            "{}:{}:{}",
            location.file(),
            location.line(),
            location.column()
        )
    });
    let thread = std::thread::current().name().map(ToOwned::to_owned);
    let backtrace = panic_backtrace();
    record_panic(
        &message,
        location.as_deref(),
        thread.as_deref(),
        backtrace.as_deref(),
    );
}

fn record_panic(
    message: &str,
    location: Option<&str>,
    thread: Option<&str>,
    backtrace: Option<&str>,
) {
    tracing::error!(
        message = %message,
        location = location.unwrap_or("<unknown>"),
        thread = thread.unwrap_or("<unnamed>"),
        backtrace = backtrace.unwrap_or(""),
        "panic"
    );
}

/// Resolves the runtime mode from the `WPH_FAKE_PROVIDER` value.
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

/// Data directory: `WPH_DATA_DIR` when set and non-blank, otherwise `default_dir`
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

/// Tauri `setup` hook: mounts events, creates the runtime, wires the event pump, the tray icon
/// and the notification task, and starts background work.
///
/// Order matters and follows `docs/ipc.md`:
/// 1. register the specta event types (`mount_events`),
/// 2. build the service (settings, history DB, logs, providers), log the mode and paths,
/// 3. manage [`DesktopState`],
/// 4. subscribe to the event bus (synchronously) and spawn the `app://event` pump,
/// 5. subscribe a second receiver (synchronously) and spawn the desktop notification task,
/// 6. create the tray icon and its menu; if creation fails a warning is logged and the
///    application continues without a tray (close-to-tray is ignored in that case),
/// 7. spawn `AppService::start()` (health check + refresh task + restart recovery),
/// 8. spawn the window-show fallback timer (shows the still hidden window after
///    [`WINDOW_FALLBACK_DELAY`] if the frontend never calls `ui_ready` and the user has not
///    hidden the window to the tray in the meantime).
pub fn setup(
    app: &mut tauri::App,
    specta: &SpectaBuilder,
) -> Result<(), Box<dyn std::error::Error>> {
    specta.mount_events(app)?;
    apply_initial_zoom(app.handle());

    let default_dir = app.path().app_local_data_dir()?;
    let env_dir = std::env::var_os("WPH_DATA_DIR");
    let data_dir = resolve_data_dir(env_dir.as_deref(), &default_dir);
    let mode = resolve_runtime_mode(std::env::var("WPH_FAKE_PROVIDER").ok().as_deref());

    // Rotate out old application log files (daily rolling files older than 14 days).
    let log_dir = app_logs_dir(&data_dir);
    match prune_old_app_logs(&log_dir, APP_LOG_RETENTION_DAYS) {
        Ok(removed) if removed > 0 => tracing::info!(
            removed,
            retention_days = APP_LOG_RETENTION_DAYS,
            log_dir = %log_dir.display(),
            "pruned old application log files"
        ),
        Ok(_) => {}
        Err(error) => tracing::warn!(
            error = %error,
            log_dir = %log_dir.display(),
            "failed to prune old application log files"
        ),
    }

    let svc = create_service(&data_dir, mode)?;
    tracing::info!(
        runtime_mode = mode.as_str(),
        data_dir = %data_dir.display(),
        provider = match mode {
            RuntimeMode::Winget => "winget",
            RuntimeMode::Fake => "fake",
            RuntimeMode::NoProviders => "none",
        },
        "win-package-hub runtime initialized"
    );
    if let Some(warning) = svc.settings_load_warning() {
        tracing::warn!(%warning, "settings were reset after a load problem");
    }

    app.manage(DesktopState::new(svc.clone(), data_dir, mode));

    // Subscribe before `start()` so the pump observes the health check and every later event.
    // The returned join handles are dropped on purpose: the tasks keep running detached until
    // the event bus closes when the service is dropped at exit.
    let _pump = spawn_event_pump(app.handle().clone(), &svc);
    // Desktop notifications use their own subscription so slow notification work can never
    // delay the `app://event` pump (and vice versa).
    let _notifications = spawn_notification_task(app.handle().clone(), &svc);

    match create_tray(app.handle()) {
        Ok(()) => {
            if let Some(state) = app.try_state::<DesktopState>() {
                state.set_tray_available(true);
            }
            tracing::info!(tray_id = TRAY_ID, "system tray icon created");
        }
        Err(error) => {
            tracing::warn!(
                %error,
                "failed to create the system tray icon; continuing without a tray \
                 (close-to-tray is disabled)"
            );
        }
    }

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

/// Applies the default UI scale to the main WebView; a missing window or zoom failure is
/// logged and never prevents the app from starting.
fn apply_initial_zoom(app: &AppHandle) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        tracing::warn!("main window not found; skipping initial UI zoom");
        return;
    };
    if let Err(error) = window.set_zoom(APP_UI_ZOOM) {
        tracing::warn!(%error, zoom = APP_UI_ZOOM, "failed to apply initial UI zoom");
    }
}

/// Spawns the timer that shows the main window if the frontend has not called `ui_ready`
/// within `delay` (for example because the WebView failed to load or a script crashed).
///
/// The fallback is skipped when the frontend already called `ui_ready`, when the user closed
/// the window to the tray before `ui_ready` (the window must not pop back up after the user
/// hid it), or when the application is already exiting.
pub fn spawn_window_fallback(app: AppHandle, delay: Duration) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(delay).await;
        if let Some(state) = app.try_state::<DesktopState>() {
            if state.should_skip_window_fallback() {
                tracing::debug!(
                    ui_ready = state.is_ui_ready(),
                    window_dismissed = state.is_window_dismissed(),
                    exiting = state.is_exiting(),
                    "window fallback skipped"
                );
                return;
            }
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
    flush_app_logs();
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
            resolve_data_dir(Some(OsStr::new(r"D:\win-package-hub-dev")), default),
            PathBuf::from(r"D:\win-package-hub-dev")
        );
        let os: OsString = OsString::from(r"E:\custom dir");
        assert_eq!(
            resolve_data_dir(Some(&os), default),
            PathBuf::from(r"E:\custom dir")
        );
    }

    #[test]
    fn init_tracing_is_idempotent() {
        let dir = wingui_testkit::tempdir();
        let log_dir = app_logs_dir(dir.path());
        install_panic_hook();
        install_panic_hook();
        init_tracing_in(&log_dir);
        init_tracing_in(&log_dir);
        tracing::info!("bootstrap tracing test line");
        flush_app_logs();
        let log_file = std::fs::read_dir(&log_dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(APP_LOG_FILE_PREFIX))
            })
            .expect("daily rolling application log file must be created");
        let content = std::fs::read_to_string(log_file).unwrap();
        assert!(
            content.contains("bootstrap tracing test line"),
            "log content: {content}"
        );
    }

    #[test]
    fn prune_old_app_logs_removes_only_old_app_log_files() {
        let dir = wingui_testkit::tempdir();
        let logs = app_logs_dir(dir.path());
        std::fs::create_dir_all(logs.join("jobs")).unwrap();
        let old = logs.join("win-package-hub.log.2026-01-01");
        let fresh = logs.join("win-package-hub.log.2026-12-30");
        let other = logs.join("notes.txt");
        std::fs::write(&old, "old").unwrap();
        std::fs::write(&fresh, "fresh").unwrap();
        std::fs::write(&other, "keep").unwrap();
        let old_time = SystemTime::now() - Duration::from_secs(30 * 24 * 60 * 60);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(old_time)
            .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&other)
            .unwrap()
            .set_modified(old_time)
            .unwrap();

        let removed = prune_old_app_logs(&logs, APP_LOG_RETENTION_DAYS).unwrap();
        assert_eq!(removed, 1);
        assert!(!old.exists());
        assert!(fresh.exists());
        assert!(other.exists(), "non-log files must be ignored");
        assert!(logs.join("jobs").is_dir(), "subdirectories must be ignored");
        assert_eq!(
            prune_old_app_logs(&logs, APP_LOG_RETENTION_DAYS).unwrap(),
            0
        );
        assert_eq!(
            prune_old_app_logs(&dir.path().join("missing"), 14).unwrap(),
            0
        );
    }

    #[test]
    fn panic_message_extracts_payloads() {
        assert_eq!(panic_message(&"static message"), "static message");
        assert_eq!(
            panic_message(&String::from("owned message")),
            "owned message"
        );
        assert_eq!(panic_message(&42_u32), "non-string panic payload");
    }

    #[derive(Clone, Default)]
    struct CaptureWriter(Arc<Mutex<Vec<u8>>>);

    struct CaptureGuard(Arc<Mutex<Vec<u8>>>);

    impl io::Write for CaptureGuard {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CaptureWriter {
        type Writer = CaptureGuard;

        fn make_writer(&'a self) -> Self::Writer {
            CaptureGuard(Arc::clone(&self.0))
        }
    }

    #[test]
    fn panic_hook_logs_and_delegates_without_aborting() {
        install_panic_hook();
        let result = std::panic::catch_unwind(|| panic!("expected test panic"));
        assert!(result.is_err());
    }

    #[test]
    fn record_panic_logs_all_fields_without_panicking() {
        let capture = CaptureWriter::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(capture.clone())
            .with_max_level(tracing::Level::ERROR)
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            record_panic(
                "boom",
                Some("src/main.rs:10:5"),
                Some("main"),
                Some("backtrace-line"),
            );
        });
        let bytes = capture
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("panic"), "{text}");
        assert!(text.contains("boom"), "{text}");
        assert!(text.contains("src/main.rs:10:5"), "{text}");
        assert!(text.contains("main"), "{text}");
        assert!(text.contains("backtrace-line"), "{text}");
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
