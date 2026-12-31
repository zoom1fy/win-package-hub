//! Managed Tauri state shared by all commands.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use wingui_runtime::AppService;

use crate::bootstrap::RuntimeMode;

/// State managed by Tauri and injected into commands as `State<'_, DesktopState>`.
///
/// `AppService` is a cheap cloneable handle (an `Arc` inside), so commands borrow it without
/// any additional locking. Lifecycle flags (tray availability, close-to-tray, exit
/// confirmation, startup fallback) are lock-free atomics so they can be read from the event
/// loop, tray callbacks and background tasks alike.
pub struct DesktopState {
    svc: AppService,
    data_dir: PathBuf,
    runtime_mode: RuntimeMode,
    ui_ready: AtomicBool,
    exiting: AtomicBool,
    window_dismissed: AtomicBool,
    tray_available: AtomicBool,
    exit_dialog_open: AtomicBool,
}

impl DesktopState {
    /// Creates the state for a running service.
    pub fn new(svc: AppService, data_dir: PathBuf, runtime_mode: RuntimeMode) -> Self {
        Self {
            svc,
            data_dir,
            runtime_mode,
            ui_ready: AtomicBool::new(false),
            exiting: AtomicBool::new(false),
            window_dismissed: AtomicBool::new(false),
            tray_available: AtomicBool::new(false),
            exit_dialog_open: AtomicBool::new(false),
        }
    }

    /// Runtime facade used by every command.
    pub fn service(&self) -> &AppService {
        &self.svc
    }

    /// Data directory the runtime was created with (override or app-local data dir).
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Which provider set the runtime was started with.
    pub fn runtime_mode(&self) -> RuntimeMode {
        self.runtime_mode
    }

    /// Records that the frontend finished its initial sync (`ui_ready`). Returns `true` only for
    /// the first call.
    pub fn mark_ui_ready(&self) -> bool {
        !self.ui_ready.swap(true, Ordering::SeqCst)
    }

    /// `true` once the frontend called `ui_ready`.
    pub fn is_ui_ready(&self) -> bool {
        self.ui_ready.load(Ordering::SeqCst)
    }

    /// Records that the application is exiting (the exit was confirmed or explicitly requested).
    /// Once set, close requests are allowed through instead of hiding to the tray or asking
    /// again.
    pub fn mark_exiting(&self) {
        self.exiting.store(true, Ordering::SeqCst);
    }

    /// `true` once an exit was requested/confirmed.
    pub fn is_exiting(&self) -> bool {
        self.exiting.load(Ordering::SeqCst)
    }

    /// Records that the main window was hidden to the tray (close-to-tray or a tray click).
    /// The startup fallback timer and a late `ui_ready` must not bring the window back after
    /// this; only an explicit user action (tray click, tray menu, second instance) shows it.
    pub fn mark_window_dismissed(&self) {
        self.window_dismissed.store(true, Ordering::SeqCst);
    }

    /// `true` once the main window was hidden to the tray.
    pub fn is_window_dismissed(&self) -> bool {
        self.window_dismissed.load(Ordering::SeqCst)
    }

    /// `true` when the startup fallback must leave the window hidden: the frontend already
    /// called `ui_ready`, the user hid the window to the tray, or the application is exiting.
    pub fn should_skip_window_fallback(&self) -> bool {
        self.is_ui_ready() || self.is_window_dismissed() || self.is_exiting()
    }

    /// Records whether the tray icon was created successfully. Without a tray the
    /// close-to-tray setting is ignored so the window is never hidden with no way to restore it.
    pub fn set_tray_available(&self, available: bool) {
        self.tray_available.store(available, Ordering::SeqCst);
    }

    /// `true` when the tray icon exists.
    pub fn is_tray_available(&self) -> bool {
        self.tray_available.load(Ordering::SeqCst)
    }

    /// Tries to claim the exit confirmation dialog. Returns `true` only when no dialog was open,
    /// so repeated close/exit requests cannot stack native dialogs.
    pub fn begin_exit_dialog(&self) -> bool {
        self.exit_dialog_open
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// Releases the exit confirmation dialog claim (after the dialog was answered).
    pub fn end_exit_dialog(&self) {
        self.exit_dialog_open.store(false, Ordering::SeqCst);
    }

    /// `true` while a native exit confirmation dialog is open.
    pub fn is_exit_dialog_open(&self) -> bool {
        self.exit_dialog_open.load(Ordering::SeqCst)
    }
}
