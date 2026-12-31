//! Managed Tauri state shared by all commands.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use wingui_runtime::AppService;

use crate::bootstrap::RuntimeMode;

/// State managed by Tauri and injected into commands as `State<'_, DesktopState>`.
///
/// `AppService` is a cheap cloneable handle (an `Arc` inside), so commands borrow it without
/// any additional locking.
pub struct DesktopState {
    svc: AppService,
    data_dir: PathBuf,
    runtime_mode: RuntimeMode,
    ui_ready: AtomicBool,
}

impl DesktopState {
    /// Creates the state for a running service.
    pub fn new(svc: AppService, data_dir: PathBuf, runtime_mode: RuntimeMode) -> Self {
        Self {
            svc,
            data_dir,
            runtime_mode,
            ui_ready: AtomicBool::new(false),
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
}
