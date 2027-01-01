//! Runtime of `win-package-hub`: provider-agnostic orchestration between the domain contract
//! ([`wingui_core`]) and the desktop shell (Tauri or tests).
//!
//! This crate knows nothing about Tauri, React, COM or winget. It provides:
//!
//! * [`AppError`] — runtime error type (wraps [`wingui_core::ProviderError`]);
//! * [`EventBus`], [`EventEnvelope`], [`AppEvent`], [`DataScope`] — sequenced broadcast
//!   events for the UI (`seq` starts at 1 and is globally monotonic);
//! * [`ProviderRegistry`] — registered providers, cached health status, status events;
//! * [`JobQueue`] — per-provider FIFO workers, deduplication/conflicts, cancellation,
//!   retry, `UpgradeAll` batches, coalesced progress, SQLite history and job logs;
//! * [`QueryService`] — cached `installed` / `upgrades` with single-flight refresh and a
//!   debounced post-mutation refresh that emits [`AppEvent::DataChanged`];
//! * [`SettingsStore`] — versioned `settings.json` with validation and atomic replacement;
//! * [`HistoryStore`] — SQLite job history (`rusqlite` bundled, WAL, `user_version`);
//! * [`LogStore`] — per-job log files with UTF-8-safe tail reads;
//! * [`ElevationBroker`] — launches/connects/handshakes the elevated `win-package-hub-helper.exe`,
//!   proxies progress, logs, heartbeats and cancellation, and exposes [`HelperState`];
//! * [`AppService`] — the facade used by the Tauri layer and integration tests.
//!
//! # Not in this revision
//!
//! * Source management / `SubmitRequest::RefreshSources` — only the read-only source
//!   listing is available ([`PackageProvider::sources`] / [`AppService::list_sources`]);
//!   adding, removing or refreshing sources is owned by T5.1. `Capabilities::source_management`,
//!   [`DataScope::Sources`] and [`JobAction::RefreshSources`] are reserved.
//! * Pin / export / import jobs — reserved in [`JobAction`]; only install, uninstall,
//!   upgrade and `UpgradeAll` can be submitted.
//!
//! # Quick start
//!
//! ```
//! use std::sync::Arc;
//! use wingui_core::{InstallRequest, ProviderId};
//! use wingui_runtime::{AppService, SubmitRequest};
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), wingui_runtime::AppError> {
//! // `wingui-testkit` is a dev-dependency; the desktop app uses the winget provider.
//! let dir = wingui_testkit::tempdir();
//! let fake = Arc::new(wingui_testkit::FakeProvider::demo());
//! let service = AppService::builder(dir.path())
//!     .with_provider(fake.clone())
//!     .with_progress_interval(std::time::Duration::from_millis(10))
//!     .with_refresh_debounce(std::time::Duration::from_millis(20))
//!     .build()?;
//! // Subscribe before start() so no event emitted from now on can be missed.
//! let mut events = service.subscribe();
//! service.start().await?;
//!
//! let package = wingui_core::PackageRef::new(ProviderId::new("fake").unwrap(), "7zip.7zip");
//! let submitted = service
//!     .submit(SubmitRequest::Install(InstallRequest::new(package)))
//!     .await?;
//! assert_eq!(submitted.job.title, "Install 7zip.7zip");
//!
//! // The job is active until the provider finishes; wait for the terminal snapshot.
//! service.wait_idle().await;
//! let done = service.get_job(submitted.job.id).await?;
//! assert!(done.is_terminal());
//!
//! service.shutdown().await;
//! # drop(events); // the event receiver is alive for the whole session
//! # Ok(())
//! # }
//! ```

#![deny(unsafe_code)]
#![warn(missing_docs)]

mod elevation;
mod error;
mod events;
mod history;
mod jobs;
mod logs;
mod query;
mod registry;
mod service;
mod settings;

#[cfg(windows)]
pub use elevation::PipeHelperTransport;
pub use elevation::{
    build_helper_args, build_pipe_name, default_helper_transport, install_op_spec,
    launch_error_code, launch_error_retryable, map_outcome, map_progress_event,
    op_spec_for_request, parse_helper_log_line, resolve_helper_path, uninstall_op_spec,
    upgrade_op_spec, validate_hello_ack, BrokerError, ElevatedAction, ElevationBroker,
    ElevationConfig, HelperConnection, HelperLaunchError, HelperLaunchRequest, HelperProcess,
    HelperReader, HelperState, HelperTransport, HelperTransportError, HelperWriter,
    HELPER_EXE_NAME, HELPER_PATH_ENV,
};
pub use error::AppError;
pub use events::{
    AppEvent, DataScope, EventBus, EventEnvelope, ProviderSnapshot, DEFAULT_EVENT_CAPACITY,
};
pub use history::{
    HistoryPage, HistoryQuery, HistoryStore, JobStateFilter, DEFAULT_HISTORY_LIMIT,
    HISTORY_SCHEMA_VERSION, MAX_HISTORY_LIMIT,
};
pub use jobs::{
    execution_lane_for, BatchKind, BatchSnapshot, BatchState, ExecutionLane, InterruptReason,
    JobAction, JobError, JobProgress, JobQueue, JobRecord, JobRequest, JobSnapshot, JobState,
    QueueConfig, SubmitRequest, SubmitResult,
};
pub use logs::{JobLogHandle, LogStore};
pub use query::{QueryConfig, QueryService, DEFAULT_REFRESH_DEBOUNCE, DEFAULT_STALE_AFTER};
pub use registry::ProviderRegistry;
pub use service::{AppConfig, AppService, AppServiceBuilder, AppSnapshot, PruneOutcome};
pub use settings::{
    AdvancedSettings, HistorySettings, InstallSettings, Language, LogLevel, Settings,
    SettingsStore, Theme, UiSettings, MAX_HISTORY_ENTRIES, MAX_RETENTION_DAYS, MIN_HISTORY_ENTRIES,
    MIN_RETENTION_DAYS, SETTINGS_SCHEMA_VERSION,
};
