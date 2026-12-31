//! Application facade (`AppService`): wires the registry, event bus, query cache, queue,
//! settings, history and job logs together and exposes one cloneable handle for the
//! desktop/Tauri layer and integration tests.
//!
//! # Lifecycle
//!
//! 1. [`AppService::builder`] / [`AppService::new`] loads settings, opens the history
//!    database and the log directory, and creates all components. No background task is
//!    started, so subscribing to [`AppService::subscribe`] right after construction is
//!    guaranteed to observe everything that happens from [`AppService::start`] onwards.
//! 2. [`AppService::start`] marks unfinished history rows as `Interrupted(AppRestart)`,
//!    spawns the background provider health check and the debounced query refresh task.
//!    It is idempotent.
//! 3. [`AppService::shutdown`] interrupts active jobs (`Interrupted(AppExit)`), persists
//!    them, stops provider workers, stops the elevated helper (if one was launched) and
//!    background tasks, and checkpoints the database. After shutdown, mutating methods
//!    return [`AppError::Shutdown`].

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use wingui_core::{
    BatchId, InstalledPackage, JobId, PackageDetails, PackageProvider, PackageRef, ProviderId,
    ProviderStatus, SearchQuery, SearchResult, SourceInfo, UpgradeCandidate,
};

use crate::elevation::{
    default_helper_transport, ElevationBroker, ElevationConfig, HelperState, HelperTransport,
};
use crate::error::AppError;
use crate::events::{
    AppEvent, DataScope, EventBus, EventEnvelope, ProviderSnapshot, DEFAULT_EVENT_CAPACITY,
};
use crate::history::{HistoryPage, HistoryQuery, HistoryStore};
use crate::jobs::{
    BatchSnapshot, InterruptReason, JobQueue, JobSnapshot, QueueConfig, SubmitRequest, SubmitResult,
};
use crate::logs::LogStore;
use crate::query::{QueryConfig, QueryService};
use crate::registry::ProviderRegistry;
use crate::settings::{Settings, SettingsStore};

/// Runtime configuration: storage locations, event buffer size and queue/query timings.
///
/// [`AppConfig::new`] derives all paths from one data directory:
///
/// * `db_path` = `<data_dir>/jobs.sqlite3`
/// * `log_dir` = `<data_dir>/logs/jobs` (job log files)
/// * `settings_path` = `<data_dir>/settings.json`
#[derive(Debug, Clone)]
pub struct AppConfig {
    /// Root data directory.
    pub data_dir: PathBuf,
    /// SQLite history database file.
    pub db_path: PathBuf,
    /// Directory for per-job log files.
    pub log_dir: PathBuf,
    /// Settings JSON file.
    pub settings_path: PathBuf,
    /// Broadcast channel capacity for [`EventBus`] (minimum 1).
    pub event_capacity: usize,
    /// Job queue tunables (progress coalescing interval, progress channel capacity).
    pub queue: QueueConfig,
    /// Query cache tunables (stale-after, refresh debounce).
    pub query: QueryConfig,
}

impl AppConfig {
    /// Builds a configuration rooted at `data_dir` with default timings.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        Self {
            db_path: data_dir.join("jobs.sqlite3"),
            log_dir: data_dir.join("logs").join("jobs"),
            settings_path: data_dir.join("settings.json"),
            data_dir,
            event_capacity: DEFAULT_EVENT_CAPACITY,
            queue: QueueConfig::default(),
            query: QueryConfig::default(),
        }
    }

    /// Overrides the history database path.
    pub fn with_db_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.db_path = path.into();
        self
    }

    /// Overrides the job log directory.
    pub fn with_log_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.log_dir = dir.into();
        self
    }

    /// Overrides the settings file path.
    pub fn with_settings_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.settings_path = path.into();
        self
    }

    /// Overrides the progress coalescing interval.
    pub fn with_progress_interval(mut self, interval: std::time::Duration) -> Self {
        self.queue.progress_emit_interval = interval;
        self
    }

    /// Overrides the post-mutation refresh debounce.
    pub fn with_refresh_debounce(mut self, debounce: std::time::Duration) -> Self {
        self.query.debounce = debounce;
        self
    }

    /// Overrides the cache lifetime of `installed` / `upgrades`.
    pub fn with_cache_stale_after(mut self, stale_after: std::time::Duration) -> Self {
        self.query.stale_after = stale_after;
        self
    }

    /// Overrides the event broadcast capacity.
    pub fn with_event_capacity(mut self, capacity: usize) -> Self {
        self.event_capacity = capacity;
        self
    }
}

/// Summary of one history/log retention pass (`AppService::prune_history_now`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PruneOutcome {
    /// Number of terminal job history rows deleted.
    pub history_deleted: usize,
    /// Number of job log files deleted.
    pub logs_deleted: usize,
}

/// Consistent snapshot of the whole application state, returned by
/// [`AppService::snapshot`] (initial sync for the UI and the answer to `ResyncRequired`).
///
/// `seq` is the sequence number of the last event included in this snapshot; any event
/// with a greater `seq` must be applied on top of it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AppSnapshot {
    /// Last emitted event sequence number (`0` if no event has been emitted yet).
    pub seq: u64,
    /// Registered providers with cached status and capabilities (registration order).
    pub providers: Vec<ProviderSnapshot>,
    /// Active jobs in submission order.
    pub active_jobs: Vec<JobSnapshot>,
    /// Batches created in this session (including finished ones).
    pub batches: Vec<BatchSnapshot>,
    /// Current state of the elevated helper connection.
    pub helper_state: HelperState,
    /// Current settings.
    pub settings: Settings,
}

/// Builder for [`AppService`] (convenient for tests and the desktop bootstrap).
pub struct AppServiceBuilder {
    config: AppConfig,
    providers: Vec<Arc<dyn PackageProvider>>,
    helper_transport: Option<Arc<dyn HelperTransport>>,
    elevation: Option<ElevationConfig>,
}

impl AppServiceBuilder {
    /// Starts a builder with storage rooted at `data_dir` and default timings.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            config: AppConfig::new(data_dir),
            providers: Vec::new(),
            helper_transport: None,
            elevation: None,
        }
    }

    /// Uses a fully prepared [`AppConfig`].
    pub fn config(mut self, config: AppConfig) -> Self {
        self.config = config;
        self
    }

    /// Registers one provider (in call order).
    pub fn with_provider(mut self, provider: Arc<dyn PackageProvider>) -> Self {
        self.providers.push(provider);
        self
    }

    /// Registers several providers (in iteration order).
    pub fn with_providers(
        mut self,
        providers: impl IntoIterator<Item = Arc<dyn PackageProvider>>,
    ) -> Self {
        self.providers.extend(providers);
        self
    }

    /// Sets the minimum interval between progress-driven `JobUpdated` events.
    pub fn with_progress_interval(mut self, interval: std::time::Duration) -> Self {
        self.config.queue.progress_emit_interval = interval;
        self
    }

    /// Sets the progress channel capacity.
    pub fn with_progress_channel_capacity(mut self, capacity: usize) -> Self {
        self.config.queue.progress_channel_capacity = capacity;
        self
    }

    /// Sets the post-mutation refresh debounce.
    pub fn with_refresh_debounce(mut self, debounce: std::time::Duration) -> Self {
        self.config.query.debounce = debounce;
        self
    }

    /// Sets the cache lifetime of `installed` / `upgrades`.
    pub fn with_cache_stale_after(mut self, stale_after: std::time::Duration) -> Self {
        self.config.query.stale_after = stale_after;
        self
    }

    /// Sets the event broadcast capacity.
    pub fn with_event_capacity(mut self, capacity: usize) -> Self {
        self.config.event_capacity = capacity;
        self
    }

    /// Replaces the helper transport (tests use a fake transport; production uses
    /// [`default_helper_transport`]).
    pub fn with_helper_transport(mut self, transport: Arc<dyn HelperTransport>) -> Self {
        self.helper_transport = Some(transport);
        self
    }

    /// Overrides the elevation broker tunables.
    pub fn with_elevation_config(mut self, elevation: ElevationConfig) -> Self {
        self.elevation = Some(elevation);
        self
    }

    /// Builds the service without starting background tasks (call
    /// [`AppService::start`] afterwards).
    pub fn build(self) -> Result<AppService, AppError> {
        AppService::with_elevation(
            self.config,
            self.providers,
            self.helper_transport,
            self.elevation,
        )
    }
}

struct RefreshTask {
    cancel: CancellationToken,
    join: JoinHandle<()>,
}

#[derive(Default)]
struct Lifecycle {
    start_lock: tokio::sync::Mutex<()>,
    started: AtomicBool,
    shutdown: AtomicBool,
    refresh_task: Mutex<Option<RefreshTask>>,
    status_task: Mutex<Option<JoinHandle<()>>>,
}

struct AppInner {
    config: AppConfig,
    bus: Arc<EventBus>,
    registry: Arc<ProviderRegistry>,
    query: Arc<QueryService>,
    queue: Arc<JobQueue>,
    settings: Arc<SettingsStore>,
    history: Arc<HistoryStore>,
    logs: Arc<LogStore>,
    elevation: Arc<ElevationBroker>,
    lifecycle: Lifecycle,
}

/// Cloneable facade over the runtime. All clones share the same state.
#[derive(Clone)]
pub struct AppService {
    inner: Arc<AppInner>,
}

impl AppService {
    /// Starts building a service rooted at `data_dir`.
    pub fn builder(data_dir: impl Into<PathBuf>) -> AppServiceBuilder {
        AppServiceBuilder::new(data_dir)
    }

    /// Constructs the service with the given configuration and providers.
    ///
    /// Loads/creates settings, opens the history database and creates the job log
    /// directory. Background tasks are not started until [`AppService::start`].
    pub fn new(
        config: AppConfig,
        providers: Vec<Arc<dyn PackageProvider>>,
    ) -> Result<Self, AppError> {
        Self::with_elevation(config, providers, None, None)
    }

    fn with_elevation(
        config: AppConfig,
        providers: Vec<Arc<dyn PackageProvider>>,
        helper_transport: Option<Arc<dyn HelperTransport>>,
        elevation_config: Option<ElevationConfig>,
    ) -> Result<Self, AppError> {
        std::fs::create_dir_all(&config.data_dir)?;
        let bus = Arc::new(EventBus::new(config.event_capacity.max(1)));
        let registry = Arc::new(ProviderRegistry::new(Arc::clone(&bus)));
        for provider in providers {
            registry.register(provider)?;
        }
        let settings = Arc::new(SettingsStore::load(&config.settings_path)?);
        let history = Arc::new(HistoryStore::open(&config.db_path)?);
        let logs = Arc::new(LogStore::new(&config.log_dir)?);
        let query = Arc::new(QueryService::new(
            Arc::clone(&registry),
            Arc::clone(&bus),
            config.query.clone(),
        ));
        let elevation = Arc::new(ElevationBroker::new(
            helper_transport.unwrap_or_else(default_helper_transport),
            Arc::clone(&bus),
            elevation_config.unwrap_or_default(),
        ));
        // The queue reads `Settings.install` on every `UpgradeAll` submission.
        let queue = Arc::new(
            JobQueue::new(
                Arc::clone(&registry),
                Arc::clone(&bus),
                Arc::clone(&history),
                Arc::clone(&logs),
                Arc::clone(&query),
                config.queue.clone(),
            )
            .with_settings(Arc::clone(&settings))
            .with_elevation(Arc::clone(&elevation)),
        );
        Ok(Self {
            inner: Arc::new(AppInner {
                config,
                bus,
                registry,
                query,
                queue,
                settings,
                history,
                logs,
                elevation,
                lifecycle: Lifecycle::default(),
            }),
        })
    }

    /// Effective configuration.
    pub fn config(&self) -> &AppConfig {
        &self.inner.config
    }

    /// Subscribes to the event stream.
    ///
    /// Events emitted after this call are buffered in the returned receiver. Subscribe
    /// right after construction and before [`AppService::start`] to observe the
    /// background health check and everything that follows.
    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.inner.bus.subscribe()
    }

    /// Shared event bus (for the IPC pump: on `RecvError::Lagged` call
    /// [`EventBus::emit_resync_required`] or [`AppService::resync_required`]).
    pub fn events(&self) -> Arc<EventBus> {
        Arc::clone(&self.inner.bus)
    }

    /// Emits [`AppEvent::ResyncRequired`] and returns its sequence number.
    pub fn resync_required(&self) -> u64 {
        self.inner.bus.emit_resync_required()
    }

    /// Provider registry (for advanced wiring in later milestones).
    pub fn registry(&self) -> Arc<ProviderRegistry> {
        Arc::clone(&self.inner.registry)
    }

    /// Query service (for advanced wiring in later milestones).
    pub fn query(&self) -> Arc<QueryService> {
        Arc::clone(&self.inner.query)
    }

    /// `true` after [`AppService::start`] succeeded.
    pub fn is_started(&self) -> bool {
        self.inner.lifecycle.started.load(Ordering::SeqCst)
    }

    /// `true` after [`AppService::shutdown`] was called.
    pub fn is_shutdown(&self) -> bool {
        self.inner.lifecycle.shutdown.load(Ordering::SeqCst)
    }

    /// Starts background work: recovers unfinished history rows as
    /// `Interrupted(AppRestart)` (emitting [`AppEvent::DataChanged`] with
    /// [`DataScope::History`] when any row was rewritten), starts the debounced query
    /// refresh task and kicks off the provider health check in the background.
    ///
    /// Idempotent; returns [`AppError::Shutdown`] if the service was already shut down.
    /// Requires a Tokio runtime.
    pub async fn start(&self) -> Result<(), AppError> {
        let lifecycle = &self.inner.lifecycle;
        let _guard = lifecycle.start_lock.lock().await;
        if lifecycle.shutdown.load(Ordering::SeqCst) {
            return Err(AppError::Shutdown);
        }
        if lifecycle.started.load(Ordering::SeqCst) {
            return Ok(());
        }
        tracing::info!(
            providers = self.inner.registry.len(),
            "starting application service"
        );

        let history = Arc::clone(&self.inner.history);
        let recovered = tokio::task::spawn_blocking(move || {
            history.mark_unfinished_interrupted(InterruptReason::AppRestart)
        })
        .await
        .map_err(|error| AppError::Storage(format!("history task failed: {error}")))??;
        if !recovered.is_empty() {
            tracing::info!(
                count = recovered.len(),
                "marked unfinished jobs from a previous session as interrupted"
            );
            // Persisted history rows changed during recovery; let subscribed UIs refetch.
            self.inner.bus.emit(AppEvent::DataChanged {
                scope: DataScope::History,
            });
        }

        // Apply the persisted retention policy after recovery. Pruning never touches active
        // jobs or their logs and failures here must not prevent the service from starting.
        let prune_service = self.clone();
        match tokio::task::spawn_blocking(move || prune_service.prune_history_now()).await {
            Ok(Ok(outcome)) => {
                if outcome.history_deleted > 0 || outcome.logs_deleted > 0 {
                    tracing::info!(
                        history_deleted = outcome.history_deleted,
                        logs_deleted = outcome.logs_deleted,
                        "pruned old job history and job logs on startup"
                    );
                }
                if outcome.history_deleted > 0 {
                    self.inner.bus.emit(AppEvent::DataChanged {
                        scope: DataScope::History,
                    });
                }
            }
            Ok(Err(error)) => {
                tracing::warn!(
                    code = error.code(),
                    error = %error,
                    "failed to prune old job history/logs on startup"
                );
            }
            Err(error) => {
                tracing::warn!(error = %error, "history/log prune task failed on startup");
            }
        }

        let cancel = CancellationToken::new();
        let query = Arc::clone(&self.inner.query);
        let task_cancel = cancel.clone();
        let join = tokio::spawn(async move {
            query.run_refresh_task(task_cancel).await;
        });
        *lifecycle
            .refresh_task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(RefreshTask { cancel, join });

        let registry = Arc::clone(&self.inner.registry);
        let status_join = tokio::spawn(async move {
            registry.refresh_all_statuses().await;
        });
        *lifecycle
            .status_task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(status_join);

        lifecycle.started.store(true, Ordering::SeqCst);
        tracing::info!("application service started");
        Ok(())
    }

    /// Stops the service: active jobs become `Interrupted(AppExit)` (and are persisted),
    /// workers and background tasks are stopped/aborted, the database WAL is
    /// checkpointed. Idempotent; safe to call even if `start` was never called.
    pub async fn shutdown(&self) {
        let lifecycle = &self.inner.lifecycle;
        if lifecycle.shutdown.swap(true, Ordering::SeqCst) {
            return;
        }
        tracing::info!("shutting down application service");
        self.inner.queue.shutdown(InterruptReason::AppExit).await;
        // After the queue stopped/cancelled elevated workers: stop or terminate the helper
        // so no helper process outlives the application.
        self.inner.elevation.shutdown().await;

        let refresh_task = lifecycle
            .refresh_task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(RefreshTask { cancel, mut join }) = refresh_task {
            cancel.cancel();
            match tokio::time::timeout(std::time::Duration::from_millis(200), &mut join).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    if !error.is_cancelled() {
                        tracing::warn!(error = %error, "query refresh task failed");
                    }
                }
                Err(_) => {
                    // A refresh against a slow provider is still in flight: abort it so no
                    // background task outlives the service.
                    join.abort();
                    let _ = join.await;
                }
            }
        }
        let status_task = lifecycle
            .status_task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(join) = status_task {
            join.abort();
            let _ = join.await;
        }

        let history = Arc::clone(&self.inner.history);
        match tokio::task::spawn_blocking(move || history.checkpoint()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::warn!(error = %error, "failed to checkpoint history database")
            }
            Err(error) => tracing::warn!(error = %error, "history checkpoint task failed"),
        }
    }

    /// Consistent snapshot for initial UI sync and resynchronization after lag.
    pub fn snapshot(&self) -> AppSnapshot {
        AppSnapshot {
            seq: self.inner.bus.last_seq(),
            providers: self.inner.registry.snapshots(),
            active_jobs: self.inner.queue.list_jobs(),
            batches: self.inner.queue.list_batches(),
            helper_state: self.inner.elevation.state(),
            settings: self.inner.settings.get(),
        }
    }

    // ----- elevated helper --------------------------------------------------------------

    /// Current state of the elevated helper connection (`inactive` until the first
    /// machine-scope job launches it).
    pub fn helper_state(&self) -> HelperState {
        self.inner.elevation.state()
    }

    /// Stops the elevated helper: sends `Shutdown`, waits briefly for the process to exit
    /// and terminates it otherwise. Returns [`AppError::Conflict`] while an elevated job
    /// is active. Stopping an idle/inactive helper is a no-op returning `inactive`.
    pub async fn helper_stop(&self) -> Result<HelperState, AppError> {
        self.inner.elevation.stop().await?;
        Ok(self.helper_state())
    }

    /// Stops the elevated helper (alias of the stop half of a restart); the next elevated
    /// job launches a fresh helper and shows UAC again. Returns [`AppError::Conflict`]
    /// while an elevated job is active.
    pub async fn helper_restart(&self) -> Result<HelperState, AppError> {
        self.inner.elevation.restart().await?;
        Ok(self.helper_state())
    }

    // ----- catalog / read operations --------------------------------------------------

    /// Searches packages through a provider (not cached).
    pub async fn search(
        &self,
        provider: &ProviderId,
        query: SearchQuery,
    ) -> Result<SearchResult, AppError> {
        let provider = self.inner.registry.get(provider)?;
        Ok(provider.search(query).await?)
    }

    /// Returns package details through the provider owning `package.provider` (not cached).
    pub async fn details(&self, package: &PackageRef) -> Result<PackageDetails, AppError> {
        package.validate()?;
        let provider = self.inner.registry.get(&package.provider)?;
        Ok(provider.details(package).await?)
    }

    /// Lists the configured package sources of a provider (read-only, not cached).
    ///
    /// Unknown provider ids yield [`AppError::ProviderNotFound`]; provider failures are
    /// wrapped in [`AppError::Provider`].
    pub async fn list_sources(&self, provider: &ProviderId) -> Result<Vec<SourceInfo>, AppError> {
        let provider = self.inner.registry.get(provider)?;
        Ok(provider.sources().await?)
    }

    /// Installed packages across all providers (cached; `force` bypasses the cache).
    pub async fn installed(&self, force: bool) -> Result<Vec<InstalledPackage>, AppError> {
        self.inner.query.installed(force).await
    }

    /// Available upgrades across all providers (cached; `force` bypasses the cache).
    pub async fn upgrades(&self, force: bool) -> Result<Vec<UpgradeCandidate>, AppError> {
        self.inner.query.upgrades(force).await
    }

    /// Runs the provider health check and caches/publishes the result.
    pub async fn refresh_provider_status(
        &self,
        provider: &ProviderId,
    ) -> Result<ProviderStatus, AppError> {
        self.inner.registry.refresh_status(provider).await
    }

    // ----- job operations -------------------------------------------------------------

    /// Submits a single job or an `UpgradeAll` batch. See [`crate::JobQueue`] docs for
    /// deduplication, conflict and batch rules.
    pub async fn submit(&self, request: SubmitRequest) -> Result<SubmitResult, AppError> {
        if self.is_shutdown() {
            return Err(AppError::Shutdown);
        }
        self.inner.queue.submit(request).await
    }

    /// Cancels a job (see [`crate::JobQueue::cancel_job`]).
    pub async fn cancel_job(&self, id: JobId) -> Result<JobSnapshot, AppError> {
        self.inner.queue.cancel_job(id).await
    }

    /// Cancels all unfinished jobs of a batch (see [`crate::JobQueue::cancel_batch`]).
    pub async fn cancel_batch(&self, id: BatchId) -> Result<BatchSnapshot, AppError> {
        self.inner.queue.cancel_batch(id).await
    }

    /// Retries a failed job with a retryable error (see [`crate::JobQueue::retry_job`]).
    pub async fn retry_job(&self, id: JobId) -> Result<SubmitResult, AppError> {
        if self.is_shutdown() {
            return Err(AppError::Shutdown);
        }
        self.inner.queue.retry_job(id).await
    }

    /// Active jobs in submission order.
    pub fn list_jobs(&self) -> Vec<JobSnapshot> {
        self.inner.queue.list_jobs()
    }

    /// Snapshot of one job (active, recently finished, or from history).
    pub async fn get_job(&self, id: JobId) -> Result<JobSnapshot, AppError> {
        self.inner.queue.get_job(id).await
    }

    /// Snapshot of a batch created in this session.
    pub fn get_batch(&self, id: BatchId) -> Result<BatchSnapshot, AppError> {
        self.inner.queue.get_batch(id)
    }

    /// All batches created in this session, in creation order.
    pub fn list_batches(&self) -> Vec<BatchSnapshot> {
        self.inner.queue.list_batches()
    }

    /// Waits until no active jobs remain (returns immediately when idle).
    pub async fn wait_idle(&self) {
        self.inner.queue.wait_idle().await;
    }

    /// Pages persisted job history.
    pub async fn list_history(&self, query: HistoryQuery) -> Result<HistoryPage, AppError> {
        self.inner.queue.list_history(query).await
    }

    /// Returns the job log of `id` (whole file or at most `tail_bytes` from the end).
    ///
    /// A job that has not produced any log yet yields `Ok("")`; unknown ids also yield an
    /// empty string so log polling never fails on a stale job id.
    pub async fn get_job_log(
        &self,
        id: JobId,
        tail_bytes: Option<usize>,
    ) -> Result<String, AppError> {
        self.inner.logs.read_tail(&id, tail_bytes)
    }

    // ----- retention / diagnostics ------------------------------------------------------

    /// Current history database schema version (`PRAGMA user_version`).
    pub fn history_schema_version(&self) -> Result<u32, AppError> {
        self.inner.history.schema_version()
    }

    /// Applies the current `Settings.history` retention policy immediately: terminal history
    /// rows older than `retention_days` or beyond `max_entries` are deleted, their job log
    /// files are removed, and job log files older than `log_retention_days` are pruned.
    ///
    /// Active/unfinished jobs and their logs are never touched. Safe to call at any time;
    /// `AppService::start` and `update_settings` call it automatically (prune errors during
    /// startup/settings update are logged and do not fail the operation).
    pub fn prune_history_now(&self) -> Result<PruneOutcome, AppError> {
        let history_settings = self.inner.settings.get().history;
        let active: HashSet<JobId> = self
            .inner
            .queue
            .list_jobs()
            .into_iter()
            .map(|job| job.id)
            .collect();
        let report = self.inner.history.prune_detailed(
            history_settings.retention_days,
            history_settings.max_entries,
        )?;
        let mut logs_deleted = 0usize;
        for id in &report.deleted_ids {
            if active.contains(id) {
                continue;
            }
            if self.inner.logs.remove_job_log(id)? {
                logs_deleted += 1;
            }
        }
        logs_deleted += self
            .inner
            .logs
            .prune_excluding(history_settings.log_retention_days, &active)?;
        Ok(PruneOutcome {
            history_deleted: report.deleted,
            logs_deleted,
        })
    }

    // ----- settings -------------------------------------------------------------------

    /// Warning produced if the settings file was corrupt at load time.
    pub fn settings_load_warning(&self) -> Option<String> {
        self.inner.settings.load_warning().map(ToOwned::to_owned)
    }

    /// Returns the current settings.
    pub fn get_settings(&self) -> Settings {
        self.inner.settings.get()
    }

    /// Validates, persists and applies new settings, then emits
    /// [`AppEvent::SettingsChanged`]. On failure the in-memory settings and the file stay
    /// unchanged.
    ///
    /// When the history retention settings changed, the new policy is applied immediately
    /// (`prune_history_now`); pruning failures are logged as warnings and never fail the
    /// settings update.
    pub fn update_settings(&self, settings: Settings) -> Result<Settings, AppError> {
        let previous = self.inner.settings.get();
        let updated = self.inner.settings.update(settings)?;
        self.inner
            .bus
            .emit(AppEvent::SettingsChanged(updated.clone()));
        if previous.history != updated.history {
            match self.prune_history_now() {
                Ok(outcome) => {
                    if outcome.history_deleted > 0 || outcome.logs_deleted > 0 {
                        tracing::info!(
                            history_deleted = outcome.history_deleted,
                            logs_deleted = outcome.logs_deleted,
                            "applied history retention settings"
                        );
                    }
                    if outcome.history_deleted > 0 {
                        self.inner.bus.emit(AppEvent::DataChanged {
                            scope: DataScope::History,
                        });
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        code = error.code(),
                        error = %error,
                        "failed to prune history/logs after settings update"
                    );
                }
            }
        }
        Ok(updated)
    }
}
