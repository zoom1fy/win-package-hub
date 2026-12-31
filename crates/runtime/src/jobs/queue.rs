//! Job queue: per-provider FIFO workers, deduplication/conflict detection, cancellation,
//! retry, `UpgradeAll` batches, coalesced progress, persistence and post-mutation refresh.
//!
//! # Concurrency model
//!
//! * Every provider gets one worker task (spawned lazily on first submission) that reads
//!   its job ids from an unbounded FIFO channel. Mutations of one provider therefore run
//!   strictly one after another in submission order; different providers run in parallel.
//! * Shared state lives behind a `std::sync::Mutex` that is never held across an `.await`.
//!   Events produced under the lock are collected in an outbox and emitted after the lock
//!   is released (for submission, the `JobUpdated(Queued)` event is emitted before the
//!   job id is handed to the worker so subscribers always observe queued before running).
//! * Submissions are serialized by an async `submit_lock`, which keeps deduplication and
//!   conflict checks race-free while the new row is persisted to SQLite before the job
//!   becomes visible.
//!
//! # Elevation routing (T4.2)
//!
//! A job runs on [`ExecutionLane::Elevated`] when its request has
//! `scope == InstallScope::Machine` (install, uninstall or upgrade); every other request
//! runs on [`ExecutionLane::Local`]. The lane is chosen at submission and stored in the
//! snapshot. Elevated jobs are not passed to the registered provider: the worker sets
//! `WaitingForElevation`, converts the stored request into a `helper_proto::OpSpec` and
//! executes it through the [`ElevationBroker`]. When the helper replies `Accepted` the job
//! moves to `Running`. Progress/log frames are proxied into the same progress channel and
//! job log as local jobs; cancellation sends `Cancel` to the helper. Broker errors map to
//! job failures (`helper_uac_declined`, `helper_not_found`, `helper_version_mismatch`,
//! `helper_busy`, `helper_timeout`, `helper_protocol_error`, `helper_lost`, ...) or to
//! `Interrupted { HelperLost }` when the helper connection was lost mid-job. A successful
//! elevated job and a `HelperLost` interruption both schedule the post-mutation refresh
//! (the helper may have changed installed packages even if the connection dropped).
//!
//! # Deduplication and conflicts
//!
//! Two jobs refer to the "same package" when their [`PackageRef`] values are equal
//! (provider, package id and source). While an active job (`Queued`,
//! `WaitingForElevation`, `Running`, `Cancelling`) targets a package:
//!
//! * submitting the same action for that package returns the active job
//!   (`deduplicated = true`) regardless of version/scope/other request fields;
//! * submitting a different action returns [`AppError::Conflict`].
//!
//! For [`SubmitRequest::UpgradeAll`] every candidate is checked individually: candidates
//! already covered by an active `Upgrade` are skipped, any other active job on a candidate
//! aborts the whole submission with [`AppError::Conflict`], and if every candidate is
//! already covered the existing job/batch is returned with `deduplicated = true`.
//!
//! # `UpgradeAll` settings
//!
//! Every `UpgradeAll` submission (with or without `targets`) reads the current
//! [`InstallSettings`] once and builds one `UpgradeRequest` per candidate: `mode`,
//! `accept_package_agreements` and `skip_dependencies` come from the settings snapshot,
//! `scope` comes from the candidate's reported install scope (`User → User`,
//! `Machine → Machine`, `Unknown → Any`) and `version` is pinned to the candidate's
//! `available_version`. Settings are never cached by the queue, so a settings update
//! applies to the next batch.
//!
//! # History notifications
//!
//! [`DataScope::History`] is emitted whenever persisted job history rows are created or
//! changed: once per submitted job / once per `UpgradeAll` batch after the rows are
//! inserted, once after each terminal transition (finished, cancelled while queued,
//! interrupted by shutdown) after the database write succeeded, and by
//! `AppService::start` when recovery rewrites unfinished rows. Events are never emitted
//! for rejected submissions, failed persistence or `ResyncRequired`; the runtime does not
//! refetch anything itself in response (the UI simply invalidates its history query).
//!
//! # Progress coalescing
//!
//! Providers send raw [`ProgressEvent`]s into a bounded channel. A per-job consumer task
//! applies every event to the snapshot immediately (bumping `revision`) but emits
//! `JobUpdated` at most once per [`QueueConfig::progress_emit_interval`] (default 100 ms):
//! the first update is emitted immediately, further updates within the interval are
//! coalesced into one trailing emit, and terminal transitions are always emitted
//! immediately with the latest progress included.
//!
//! # Lifecycle
//!
//! Active jobs live in memory; finished jobs are kept in a small in-memory recent cache
//! (so `get_job`/`retry_job` never race the asynchronous SQLite write) and in
//! [`HistoryStore`]. `shutdown` marks every active job `Interrupted { reason }`, persists
//! them, cancels running operations, drops queued work and stops the workers (waiting
//! briefly for cooperative cancellation, then aborting).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::Utc;
use tokio::sync::{mpsc, oneshot, Notify};
use tokio_util::sync::CancellationToken;
use wingui_core::{
    BatchId, InstallScope, JobId, LogSink, LogStream, OpCtx, OpOutcome, PackageRef, ProgressEvent,
    ProviderError, ProviderId, Timestamp, UpgradeCandidate,
};

use crate::elevation::{op_spec_for_request, BrokerError, ElevationBroker};
use crate::error::AppError;
use crate::events::{AppEvent, DataScope, EventBus};
use crate::history::HistoryStore;
use crate::logs::LogStore;
use crate::query::QueryService;
use crate::registry::ProviderRegistry;
use crate::settings::{InstallSettings, SettingsStore};

use super::request::{JobRequest, SubmitRequest, SubmitResult};
pub(crate) use super::types::upgrade_request_for;
use super::types::{
    BatchKind, BatchSnapshot, BatchState, ExecutionLane, InterruptReason, JobAction, JobError,
    JobProgress, JobRecord, JobSnapshot, JobState,
};

/// Number of finished jobs kept in memory for fast `get_job` / `retry_job`.
const RECENT_CAPACITY: usize = 256;
/// How long `shutdown` waits for workers to stop cooperatively before aborting them.
const SHUTDOWN_WORKER_GRACE: Duration = Duration::from_millis(500);

/// Tunables of [`JobQueue`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueConfig {
    /// Minimum interval between two progress-driven `JobUpdated` events of one job
    /// (default 100 ms ≈ 10 Hz). `Duration::ZERO` disables coalescing (every accepted
    /// progress event is emitted).
    pub progress_emit_interval: Duration,
    /// Capacity of the provider → runtime progress channel (clamped to at least 1).
    pub progress_channel_capacity: usize,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            progress_emit_interval: Duration::from_millis(100),
            progress_channel_capacity: 64,
        }
    }
}

struct JobEntry {
    snapshot: JobSnapshot,
    request: JobRequest,
    cancel: CancellationToken,
    log_path: Option<String>,
}

struct RecentEntry {
    snapshot: JobSnapshot,
    request: JobRequest,
}

struct BatchEntry {
    snapshot: BatchSnapshot,
    job_states: HashMap<JobId, JobState>,
}

struct WorkerHandle {
    tx: mpsc::UnboundedSender<JobId>,
    join: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct QueueState {
    jobs: HashMap<JobId, JobEntry>,
    order: VecDeque<JobId>,
    recent: HashMap<JobId, RecentEntry>,
    recent_order: VecDeque<JobId>,
    batches: HashMap<BatchId, BatchEntry>,
    batch_order: Vec<BatchId>,
    workers: HashMap<ProviderId, WorkerHandle>,
    shutting_down: bool,
}

impl QueueState {
    fn remove_active(&mut self, id: JobId) -> Option<JobEntry> {
        let entry = self.jobs.remove(&id)?;
        self.order.retain(|queued| *queued != id);
        Some(entry)
    }

    fn push_recent(&mut self, snapshot: JobSnapshot, request: JobRequest) {
        let id = snapshot.id;
        if self
            .recent
            .insert(id, RecentEntry { snapshot, request })
            .is_none()
        {
            self.recent_order.push_back(id);
            while self.recent_order.len() > RECENT_CAPACITY {
                if let Some(oldest) = self.recent_order.pop_front() {
                    self.recent.remove(&oldest);
                }
            }
        }
    }

    fn update_batch_job(
        &mut self,
        batch_id: BatchId,
        job_id: JobId,
        state: JobState,
        now: Timestamp,
        outbox: &mut Vec<AppEvent>,
    ) {
        if let Some(batch) = self.batches.get_mut(&batch_id) {
            batch.job_states.insert(job_id, state);
            if let Some(snapshot) = recompute_batch(batch, now) {
                outbox.push(AppEvent::BatchUpdated(snapshot));
            }
        }
    }
}

enum ActiveMatch {
    Dedupe(Box<JobSnapshot>),
    Conflict(String),
}

/// A job claimed by its provider worker for execution.
struct ClaimedJob {
    id: JobId,
    action: JobAction,
    request: JobRequest,
    cancel: CancellationToken,
    execution: ExecutionLane,
}

/// Terminal result of a claimed job, before it is applied to the snapshot.
enum JobFinish {
    Success(OpOutcome),
    Cancelled,
    Failed(JobError),
    Interrupted(InterruptReason),
}

/// FIFO job queue with per-provider workers and durable history.
///
/// Wrap in `Arc` (as `AppService` does); submission and retry need an active Tokio
/// runtime because they spawn provider workers.
pub struct JobQueue {
    registry: Arc<ProviderRegistry>,
    bus: Arc<EventBus>,
    history: Arc<HistoryStore>,
    logs: Arc<LogStore>,
    query: Arc<QueryService>,
    /// Settings store read at `UpgradeAll` submit time. `None` (queues built directly
    /// through [`JobQueue::new`]) falls back to [`InstallSettings::default`].
    settings: Option<Arc<SettingsStore>>,
    /// Broker that executes machine-scope jobs; attached by [`AppService`](crate::AppService).
    elevation: Option<Arc<ElevationBroker>>,
    config: QueueConfig,
    state: Mutex<QueueState>,
    submit_lock: tokio::sync::Mutex<()>,
    idle: Notify,
}

impl JobQueue {
    /// Creates an empty queue. No tasks are spawned until the first submission.
    ///
    /// The queue starts without a settings store (`UpgradeAll` uses
    /// [`InstallSettings::default`]); [`AppService`](crate::AppService) attaches its
    /// store through [`JobQueue::with_settings`].
    pub fn new(
        registry: Arc<ProviderRegistry>,
        bus: Arc<EventBus>,
        history: Arc<HistoryStore>,
        logs: Arc<LogStore>,
        query: Arc<QueryService>,
        config: QueueConfig,
    ) -> Self {
        Self {
            registry,
            bus,
            history,
            logs,
            query,
            settings: None,
            elevation: None,
            config,
            state: Mutex::new(QueueState::default()),
            submit_lock: tokio::sync::Mutex::new(()),
            idle: Notify::new(),
        }
    }

    /// Attaches the settings store used to build `UpgradeAll` job requests.
    ///
    /// Settings are read on every `UpgradeAll` submission (never cached), so updates
    /// made through [`SettingsStore::update`] apply to the next batch.
    pub fn with_settings(mut self, settings: Arc<SettingsStore>) -> Self {
        self.settings = Some(settings);
        self
    }

    /// Attaches the elevation broker used for elevated (`scope == Machine`) jobs.
    pub fn with_elevation(mut self, elevation: Arc<ElevationBroker>) -> Self {
        self.elevation = Some(elevation);
        self
    }

    /// Current install settings snapshot used for `UpgradeAll` requests.
    fn install_settings(&self) -> InstallSettings {
        self.settings
            .as_ref()
            .map(|store| store.get().install)
            .unwrap_or_default()
    }

    fn lock_state(&self) -> MutexGuard<'_, QueueState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn emit_all(&self, events: Vec<AppEvent>) {
        for event in events {
            self.bus.emit(event);
        }
    }

    /// `true` after [`JobQueue::shutdown`] was called; submissions are rejected with
    /// [`AppError::Shutdown`].
    pub fn is_shutting_down(&self) -> bool {
        self.lock_state().shutting_down
    }

    /// Active jobs (`Queued`, `WaitingForElevation`, `Running`, `Cancelling`) in
    /// submission order.
    pub fn list_jobs(&self) -> Vec<JobSnapshot> {
        let state = self.lock_state();
        state
            .order
            .iter()
            .filter_map(|id| state.jobs.get(id).map(|entry| entry.snapshot.clone()))
            .collect()
    }

    /// Submits a job or an `UpgradeAll` batch.
    ///
    /// See the module docs for deduplication, conflict and `UpgradeAll` rules.
    pub async fn submit(
        self: &Arc<Self>,
        request: SubmitRequest,
    ) -> Result<SubmitResult, AppError> {
        let _submit_guard = self.submit_lock.lock().await;
        if self.is_shutting_down() {
            return Err(AppError::Shutdown);
        }
        match request {
            SubmitRequest::Install(request) => {
                request.validate()?;
                self.submit_single(JobRequest::Install(request)).await
            }
            SubmitRequest::Uninstall(request) => {
                request.validate()?;
                self.submit_single(JobRequest::Uninstall(request)).await
            }
            SubmitRequest::Upgrade(request) => {
                request.validate()?;
                self.submit_single(JobRequest::Upgrade(request)).await
            }
            SubmitRequest::UpgradeAll { provider, targets } => {
                self.submit_upgrade_all(provider, targets).await
            }
        }
    }

    /// Returns the snapshot of a job: active jobs and recently finished jobs come from
    /// memory, everything else from the history database.
    pub async fn get_job(&self, id: JobId) -> Result<JobSnapshot, AppError> {
        {
            let state = self.lock_state();
            if let Some(entry) = state.jobs.get(&id) {
                return Ok(entry.snapshot.clone());
            }
            if let Some(recent) = state.recent.get(&id) {
                return Ok(recent.snapshot.clone());
            }
        }
        match self.history_get(id).await? {
            Some(record) => Ok(record.snapshot),
            None => Err(AppError::JobNotFound(id)),
        }
    }

    /// Returns a batch snapshot (all batches created in this session are kept in memory).
    pub fn get_batch(&self, id: BatchId) -> Result<BatchSnapshot, AppError> {
        self.lock_state()
            .batches
            .get(&id)
            .map(|batch| batch.snapshot.clone())
            .ok_or(AppError::BatchNotFound(id))
    }

    /// All batches created in this session, in creation order.
    pub fn list_batches(&self) -> Vec<BatchSnapshot> {
        let state = self.lock_state();
        state
            .batch_order
            .iter()
            .filter_map(|id| state.batches.get(id).map(|batch| batch.snapshot.clone()))
            .collect()
    }

    /// Page through persisted job history.
    pub async fn list_history(
        &self,
        query: crate::history::HistoryQuery,
    ) -> Result<crate::history::HistoryPage, AppError> {
        let history = Arc::clone(&self.history);
        tokio::task::spawn_blocking(move || history.list_history(&query))
            .await
            .map_err(|error| AppError::Storage(format!("history task failed: {error}")))?
    }

    /// Waits until no active jobs remain (immediately returns if there are none).
    pub async fn wait_idle(&self) {
        loop {
            let notified = self.idle.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.lock_state().jobs.is_empty() {
                return;
            }
            notified.await;
        }
    }

    /// Cancels a job.
    ///
    /// * `Queued` → immediately `Cancelled` (the provider is never invoked; the worker
    ///   skips the stale queue entry);
    /// * `WaitingForElevation` / `Running` → `Cancelling`, the cancellation token is
    ///   triggered; the worker decides the terminal state from the provider/broker result
    ///   (`Ok` → `Succeeded`, cancelled → `Cancelled`, any other error → `Failed`). An
    ///   elevated job cancelled while the helper is being launched or is waiting for
    ///   `Accepted` becomes `Cancelled` as soon as the broker acknowledges the
    ///   cancellation and cleans up the helper;
    /// * `Cancelling` → returns the current snapshot (no-op);
    /// * terminal job (in memory or history) → returns its snapshot unchanged (idempotent);
    /// * unknown id → [`AppError::JobNotFound`].
    pub async fn cancel_job(&self, id: JobId) -> Result<JobSnapshot, AppError> {
        let now = Utc::now();
        let mut outbox = Vec::new();
        let mut terminal = Vec::new();
        let result = {
            let mut state = self.lock_state();
            match cancel_active_locked(&mut state, id, now, &mut outbox, &mut terminal) {
                Some(snapshot) => Some(snapshot),
                None => state.recent.get(&id).map(|entry| entry.snapshot.clone()),
            }
        };
        self.emit_all(outbox);
        let became_idle = self.persist_terminal(terminal).await;
        if became_idle {
            self.idle.notify_waiters();
        }
        if let Some(snapshot) = result {
            return Ok(snapshot);
        }
        match self.history_get(id).await? {
            Some(record) => Ok(record.snapshot),
            None => Err(AppError::JobNotFound(id)),
        }
    }

    /// Cancels every unfinished job of a batch.
    ///
    /// Queued jobs become `Cancelled` immediately; the running job (if any) moves to
    /// `Cancelling` and is cancelled via its token. Returns the batch snapshot after the
    /// cancellation requests were applied; cancelling an already finished batch is a no-op
    /// that returns its final snapshot. Unknown batch id → [`AppError::BatchNotFound`].
    pub async fn cancel_batch(&self, id: BatchId) -> Result<BatchSnapshot, AppError> {
        let now = Utc::now();
        let mut outbox = Vec::new();
        let mut terminal = Vec::new();
        let snapshot = {
            let mut state = self.lock_state();
            let Some(job_ids) = state
                .batches
                .get(&id)
                .map(|batch| batch.snapshot.job_ids.clone())
            else {
                return Err(AppError::BatchNotFound(id));
            };
            for job_id in job_ids {
                let _ = cancel_active_locked(&mut state, job_id, now, &mut outbox, &mut terminal);
            }
            state
                .batches
                .get(&id)
                .map(|batch| batch.snapshot.clone())
                .ok_or(AppError::BatchNotFound(id))?
        };
        self.emit_all(outbox);
        let _ = self.persist_terminal(terminal).await;
        if self.lock_state().jobs.is_empty() {
            self.idle.notify_waiters();
        }
        Ok(snapshot)
    }

    /// Retries a failed job whose error is marked retryable.
    ///
    /// Only terminal `Failed` jobs with `error.retryable == true` can be retried; the new
    /// job is built from the persisted structured request (`request_json`) and goes
    /// through the normal deduplication/conflict checks of [`JobQueue::submit`]. The
    /// original job is left untouched. Returns [`AppError::NotRetryable`] for active jobs,
    /// non-failed jobs, failures without error details, and non-retryable errors.
    pub async fn retry_job(self: &Arc<Self>, id: JobId) -> Result<SubmitResult, AppError> {
        if self.is_shutting_down() {
            return Err(AppError::Shutdown);
        }
        let in_memory = {
            let state = self.lock_state();
            if state.jobs.contains_key(&id) {
                return Err(AppError::NotRetryable(format!("job {id} is still active")));
            }
            state
                .recent
                .get(&id)
                .map(|entry| (entry.snapshot.clone(), entry.request.clone()))
        };
        let (snapshot, request) = match in_memory {
            Some(found) => found,
            None => match self.history_get(id).await? {
                Some(record) => (record.snapshot, record.request),
                None => return Err(AppError::JobNotFound(id)),
            },
        };
        if snapshot.state != JobState::Failed {
            return Err(AppError::NotRetryable(format!(
                "job {id} is not failed (state: {})",
                snapshot.state.as_str()
            )));
        }
        let Some(error) = snapshot.error.as_ref() else {
            return Err(AppError::NotRetryable(format!(
                "job {id} has no error information"
            )));
        };
        if !error.retryable {
            return Err(AppError::NotRetryable(format!(
                "job {id} failed with non-retryable error `{}`",
                error.code
            )));
        }
        self.submit(SubmitRequest::from(request)).await
    }

    /// Stops the queue: marks every active job `Interrupted { reason }`, emits the
    /// terminal snapshots, persists them in one transaction, cancels running provider
    /// operations, drops queued work and stops (or aborts after a short grace period) all
    /// provider workers. Idempotent.
    pub async fn shutdown(&self, reason: InterruptReason) {
        let now = Utc::now();
        let mut outbox = Vec::new();
        let mut records = Vec::new();
        let workers: Vec<tokio::task::JoinHandle<()>>;
        {
            let mut state = self.lock_state();
            if state.shutting_down {
                return;
            }
            state.shutting_down = true;
            let active: Vec<JobId> = state.order.iter().copied().collect();
            for job_id in active {
                let Some(mut entry) = state.remove_active(job_id) else {
                    continue;
                };
                entry.cancel.cancel();
                entry.snapshot.state = JobState::Interrupted { reason };
                entry.snapshot.error = Some(JobError::interrupted(reason));
                entry.snapshot.outcome = None;
                entry.snapshot.finished_at = Some(now);
                entry.snapshot.revision += 1;
                let snapshot = entry.snapshot.clone();
                outbox.push(AppEvent::JobUpdated(snapshot.clone()));
                if let Some(batch_id) = snapshot.batch_id {
                    state.update_batch_job(
                        batch_id,
                        job_id,
                        snapshot.state.clone(),
                        now,
                        &mut outbox,
                    );
                }
                let record = JobRecord {
                    snapshot,
                    request: entry.request,
                    log_path: entry.log_path,
                };
                state.push_recent(record.snapshot.clone(), record.request.clone());
                records.push(record);
            }
            workers = state
                .workers
                .drain()
                .map(|(_, worker)| worker.join)
                .collect();
        }
        self.emit_all(outbox);
        if !records.is_empty() {
            let history = Arc::clone(&self.history);
            let to_save = records;
            match tokio::task::spawn_blocking(move || history.update_jobs_finished(&to_save)).await
            {
                Ok(Ok(())) => {
                    self.bus.emit(history_changed());
                }
                Ok(Err(error)) => {
                    tracing::error!(error = %error, "failed to persist interrupted jobs");
                }
                Err(error) => {
                    tracing::error!(error = %error, "history task failed while persisting interrupted jobs");
                }
            }
        }
        let deadline = tokio::time::Instant::now() + SHUTDOWN_WORKER_GRACE;
        for mut join in workers {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if tokio::time::timeout(remaining, &mut join).await.is_err() {
                join.abort();
                let _ = join.await;
            }
        }
        self.idle.notify_waiters();
    }

    // ----- submission internals -------------------------------------------------------

    async fn submit_single(
        self: &Arc<Self>,
        job_request: JobRequest,
    ) -> Result<SubmitResult, AppError> {
        let provider_id = job_request.package().provider.clone();
        self.registry.get(&provider_id)?;
        let now = Utc::now();
        let record = {
            let state = self.lock_state();
            if state.shutting_down {
                return Err(AppError::Shutdown);
            }
            match check_active(&state, &job_request) {
                Some(ActiveMatch::Dedupe(snapshot)) => {
                    return Ok(dedup_result(&state, *snapshot));
                }
                Some(ActiveMatch::Conflict(message)) => {
                    return Err(AppError::Conflict(message));
                }
                None => {}
            }
            let snapshot = new_job_snapshot(&job_request, None, now);
            let log_path = Some(
                self.logs
                    .job_log_path(&snapshot.id)
                    .to_string_lossy()
                    .into_owned(),
            );
            JobRecord {
                snapshot,
                request: job_request,
                log_path,
            }
        };
        self.persist_insert(vec![record.clone()]).await?;
        tracing::info!(
            job_id = %record.snapshot.id,
            provider = %record.snapshot.provider,
            action = record.snapshot.action.as_str(),
            target = %record.snapshot.target.as_ref().map(ToString::to_string).unwrap_or_default(),
            "job submitted"
        );

        let snapshot = {
            let mut state = self.lock_state();
            if state.shutting_down {
                return Err(AppError::Shutdown);
            }
            let job_id = record.snapshot.id;
            state.jobs.insert(
                job_id,
                JobEntry {
                    snapshot: record.snapshot.clone(),
                    request: record.request.clone(),
                    cancel: CancellationToken::new(),
                    log_path: record.log_path.clone(),
                },
            );
            state.order.push_back(job_id);
            let tx = self.ensure_worker_locked(&mut state, &provider_id)?;
            // Emit before handing the id to the worker: queued always precedes running.
            // The row is already persisted, so `DataChanged(History)` follows it.
            self.emit_all(vec![
                AppEvent::JobUpdated(record.snapshot.clone()),
                history_changed(),
            ]);
            let _ = tx.send(job_id);
            record.snapshot.clone()
        };
        Ok(SubmitResult {
            job: snapshot,
            batch: None,
            deduplicated: false,
        })
    }

    async fn submit_upgrade_all(
        self: &Arc<Self>,
        provider_id: ProviderId,
        targets: Option<Vec<PackageRef>>,
    ) -> Result<SubmitResult, AppError> {
        let provider = self.registry.get(&provider_id)?;
        if let Some(targets) = &targets {
            for target in targets {
                target.validate()?;
                if target.provider != provider_id {
                    return Err(AppError::InvalidRequest(format!(
                        "upgrade target {target} does not belong to provider `{provider_id}`"
                    )));
                }
            }
        }
        let candidates = provider.upgrades().await?;
        let selected: Vec<UpgradeCandidate> = candidates
            .into_iter()
            .filter(|candidate| match &targets {
                None => true,
                Some(targets) => targets
                    .iter()
                    .any(|target| target_matches(target, &candidate.package)),
            })
            .collect();
        if selected.is_empty() {
            return Err(AppError::NoUpgrades(provider_id));
        }

        let now = Utc::now();
        let batch_id = BatchId::new_v7();
        // Read the install settings once per submission so every job of this batch sees
        // the same snapshot: mode, agreements and dependency policy come from the current
        // settings; scope comes from each candidate (see `upgrade_request_for`).
        let install_settings = self.install_settings();
        // Decide which candidates become new jobs (dedupe/conflict against active jobs).
        let (new_requests, dedup_first) = {
            let state = self.lock_state();
            if state.shutting_down {
                return Err(AppError::Shutdown);
            }
            let mut requests = Vec::new();
            let mut first_dedup: Option<JobSnapshot> = None;
            for candidate in &selected {
                let request = upgrade_request_for(candidate, &install_settings);
                request.validate()?;
                let job_request = JobRequest::Upgrade(request);
                match check_active(&state, &job_request) {
                    Some(ActiveMatch::Dedupe(snapshot)) => {
                        if first_dedup.is_none() {
                            first_dedup = Some(*snapshot);
                        }
                    }
                    Some(ActiveMatch::Conflict(message)) => {
                        return Err(AppError::Conflict(message));
                    }
                    None => requests.push(job_request),
                }
            }
            (requests, first_dedup)
        };

        if new_requests.is_empty() {
            let state = self.lock_state();
            let snapshot = dedup_first.ok_or_else(|| AppError::NoUpgrades(provider_id.clone()))?;
            return Ok(dedup_result(&state, snapshot));
        }

        let records: Vec<JobRecord> = new_requests
            .into_iter()
            .map(|request| {
                let snapshot = new_job_snapshot(&request, Some(batch_id), now);
                let log_path = Some(
                    self.logs
                        .job_log_path(&snapshot.id)
                        .to_string_lossy()
                        .into_owned(),
                );
                JobRecord {
                    snapshot,
                    request,
                    log_path,
                }
            })
            .collect();
        self.persist_insert(records.clone()).await?;

        let (job_snapshots, batch_snapshot) = {
            let mut state = self.lock_state();
            if state.shutting_down {
                return Err(AppError::Shutdown);
            }
            let mut outbox = Vec::new();
            let mut job_states = HashMap::new();
            let mut job_ids = Vec::with_capacity(records.len());
            for record in &records {
                let job_id = record.snapshot.id;
                job_ids.push(job_id);
                job_states.insert(job_id, JobState::Queued);
                state.jobs.insert(
                    job_id,
                    JobEntry {
                        snapshot: record.snapshot.clone(),
                        request: record.request.clone(),
                        cancel: CancellationToken::new(),
                        log_path: record.log_path.clone(),
                    },
                );
                state.order.push_back(job_id);
                outbox.push(AppEvent::JobUpdated(record.snapshot.clone()));
            }
            let batch = BatchSnapshot {
                id: batch_id,
                kind: BatchKind::UpgradeAll,
                provider: provider_id.clone(),
                job_ids,
                state: BatchState::Queued,
                total: records.len() as u32,
                done: 0,
                succeeded: 0,
                failed: 0,
                cancelled: 0,
                created_at: now,
                finished_at: None,
                revision: 1,
            };
            state.batches.insert(
                batch_id,
                BatchEntry {
                    snapshot: batch.clone(),
                    job_states,
                },
            );
            state.batch_order.push(batch_id);
            outbox.push(AppEvent::BatchUpdated(batch.clone()));
            // One history notification for the whole batch (all rows were persisted
            // atomically by `persist_insert` before this block).
            outbox.push(history_changed());

            let tx = self.ensure_worker_locked(&mut state, &provider_id)?;
            // All queued job events and the batch event precede handing ids to the worker.
            self.emit_all(outbox);
            for record in &records {
                let _ = tx.send(record.snapshot.id);
            }
            let snapshots = records
                .iter()
                .map(|record| record.snapshot.clone())
                .collect::<Vec<_>>();
            (snapshots, batch)
        };

        let first = job_snapshots
            .into_iter()
            .next()
            .ok_or_else(|| AppError::InvalidRequest("empty upgrade batch".into()))?;
        tracing::info!(
            batch_id = %batch_snapshot.id,
            provider = %batch_snapshot.provider,
            action = "upgrade_all",
            jobs = batch_snapshot.total,
            "upgrade_all batch submitted"
        );
        Ok(SubmitResult {
            job: first,
            batch: Some(batch_snapshot),
            deduplicated: false,
        })
    }

    fn ensure_worker_locked(
        self: &Arc<Self>,
        state: &mut QueueState,
        provider_id: &ProviderId,
    ) -> Result<mpsc::UnboundedSender<JobId>, AppError> {
        if let Some(worker) = state.workers.get(provider_id) {
            return Ok(worker.tx.clone());
        }
        let provider = self.registry.get(provider_id)?;
        let (tx, rx) = mpsc::unbounded_channel();
        // The worker holds only a weak reference to the queue: once the queue (and with it
        // the worker's sender) is dropped, the worker exits instead of keeping the queue
        // and its history/log handles alive forever.
        let queue = Arc::downgrade(self);
        let join = tokio::spawn(async move {
            worker_loop(queue, provider, rx).await;
        });
        state.workers.insert(
            provider_id.clone(),
            WorkerHandle {
                tx: tx.clone(),
                join,
            },
        );
        Ok(tx)
    }

    async fn persist_insert(&self, records: Vec<JobRecord>) -> Result<(), AppError> {
        let history = Arc::clone(&self.history);
        tokio::task::spawn_blocking(move || history.insert_jobs(&records))
            .await
            .map_err(|error| AppError::Storage(format!("history task failed: {error}")))??;
        Ok(())
    }

    /// Persists terminal records; returns `true` when the active queue is now empty.
    ///
    /// Emits [`DataScope::History`] only after the database write succeeded, so a UI that
    /// refetches history in response always observes the persisted terminal state. Failed
    /// writes emit nothing.
    async fn persist_terminal(&self, records: Vec<JobRecord>) -> bool {
        if !records.is_empty() {
            let history = Arc::clone(&self.history);
            match tokio::task::spawn_blocking(move || history.update_jobs_finished(&records)).await
            {
                Ok(Ok(())) => {
                    self.bus.emit(history_changed());
                }
                Ok(Err(error)) => {
                    tracing::error!(error = %error, "failed to persist job history");
                }
                Err(error) => {
                    tracing::error!(error = %error, "history task failed while persisting jobs");
                }
            }
        }
        self.lock_state().jobs.is_empty()
    }

    async fn history_get(&self, id: JobId) -> Result<Option<JobRecord>, AppError> {
        let history = Arc::clone(&self.history);
        tokio::task::spawn_blocking(move || history.get_job_record(id))
            .await
            .map_err(|error| AppError::Storage(format!("history task failed: {error}")))?
    }

    // ----- worker internals -----------------------------------------------------------

    fn claim_job(&self, job_id: JobId) -> Option<ClaimedJob> {
        let now = Utc::now();
        let mut outbox = Vec::new();
        let claimed = {
            let mut state = self.lock_state();
            let entry = state.jobs.get_mut(&job_id)?;
            if entry.snapshot.state != JobState::Queued {
                return None;
            }
            let execution = entry.snapshot.execution;
            let initial_state = match execution {
                ExecutionLane::Local => {
                    entry.snapshot.started_at = Some(now);
                    JobState::Running
                }
                ExecutionLane::Elevated => JobState::WaitingForElevation,
            };
            entry.snapshot.state = initial_state.clone();
            entry.snapshot.revision += 1;
            let snapshot = entry.snapshot.clone();
            let claimed = ClaimedJob {
                id: job_id,
                action: entry.request.action(),
                request: entry.request.clone(),
                cancel: entry.cancel.clone(),
                execution,
            };
            outbox.push(AppEvent::JobUpdated(snapshot.clone()));
            if let Some(batch_id) = snapshot.batch_id {
                state.update_batch_job(batch_id, job_id, initial_state, now, &mut outbox);
            }
            claimed
        };
        self.emit_all(outbox);
        Some(claimed)
    }

    /// Moves an elevated job from `WaitingForElevation` to `Running` when the helper sends
    /// `Accepted`. No-op when the job is no longer waiting (cancelled, interrupted,
    /// finished or already running).
    fn mark_running(&self, job_id: JobId) {
        let now = Utc::now();
        let mut outbox = Vec::new();
        {
            let mut state = self.lock_state();
            let Some(entry) = state.jobs.get_mut(&job_id) else {
                return;
            };
            if entry.snapshot.state != JobState::WaitingForElevation {
                return;
            }
            entry.snapshot.state = JobState::Running;
            entry.snapshot.started_at = Some(now);
            entry.snapshot.revision += 1;
            let snapshot = entry.snapshot.clone();
            outbox.push(AppEvent::JobUpdated(snapshot.clone()));
            if let Some(batch_id) = snapshot.batch_id {
                state.update_batch_job(batch_id, job_id, JobState::Running, now, &mut outbox);
            }
        }
        self.emit_all(outbox);
    }

    async fn execute_claimed(
        self: &Arc<Self>,
        provider: Arc<dyn wingui_core::PackageProvider>,
        claimed: ClaimedJob,
    ) {
        let provider_id = claimed.request.package().provider.clone();
        tracing::info!(
            job_id = %claimed.id,
            provider = %provider_id,
            action = claimed.action.as_str(),
            execution = claimed.execution.as_str(),
            target = %claimed.request.package(),
            "job started"
        );
        let sink = match self.logs.create_job_log(&claimed.id) {
            Ok(handle) => LogSink::new(handle),
            Err(error) => {
                tracing::warn!(
                    job = %claimed.id,
                    error = %error,
                    "failed to create job log file; job output will not be persisted"
                );
                LogSink::noop()
            }
        };
        sink.line(
            LogStream::System,
            &format!(
                "job started: {} {}",
                action_verb(claimed.action),
                claimed.request.package()
            ),
        );
        if claimed.execution == ExecutionLane::Elevated {
            sink.line(
                LogStream::System,
                "elevated helper requested (confirm the UAC prompt if shown)",
            );
        }

        let (progress_tx, progress_rx) =
            mpsc::channel(self.config.progress_channel_capacity.max(1));
        let ctx = OpCtx::new(
            claimed.id,
            claimed.cancel.clone(),
            progress_tx,
            sink.clone(),
        );
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let consumer = tokio::spawn(progress_consumer(
            Arc::clone(self),
            claimed.id,
            progress_rx,
            stop_rx,
            self.config.progress_emit_interval,
        ));

        let finish = match claimed.execution {
            ExecutionLane::Local => {
                let result = match &claimed.request {
                    JobRequest::Install(request) => provider.install(ctx, request.clone()).await,
                    JobRequest::Uninstall(request) => {
                        provider.uninstall(ctx, request.clone()).await
                    }
                    JobRequest::Upgrade(request) => provider.upgrade(ctx, request.clone()).await,
                };
                match result {
                    Ok(outcome) => JobFinish::Success(outcome),
                    Err(ProviderError::Cancelled) => JobFinish::Cancelled,
                    Err(error) => JobFinish::Failed(JobError::from(&error)),
                }
            }
            ExecutionLane::Elevated => match &self.elevation {
                None => JobFinish::Failed(JobError {
                    code: "helper_launch_failed".to_owned(),
                    message: "elevation broker is not configured".to_owned(),
                    retryable: false,
                    details: None,
                }),
                Some(broker) => {
                    let (action, spec) = op_spec_for_request(&claimed.request);
                    let queue = Arc::clone(self);
                    let job_id = claimed.id;
                    let result = broker
                        .execute(job_id, action, spec, ctx, move || {
                            queue.mark_running(job_id);
                        })
                        .await;
                    match result {
                        Ok(outcome) => JobFinish::Success(outcome),
                        Err(BrokerError::Cancelled) => JobFinish::Cancelled,
                        Err(BrokerError::HelperLost) => {
                            JobFinish::Interrupted(InterruptReason::HelperLost)
                        }
                        Err(error) => JobFinish::Failed(error.to_job_error()),
                    }
                }
            },
        };

        let _ = stop_tx.send(());
        if let Err(error) = consumer.await {
            tracing::warn!(job = %claimed.id, error = %error, "progress consumer task failed");
        }
        self.finish_job(claimed.id, finish, &sink, &claimed.request)
            .await;
    }

    fn apply_progress(&self, job_id: JobId, event: &ProgressEvent) {
        let mut state = self.lock_state();
        let Some(entry) = state.jobs.get_mut(&job_id) else {
            return;
        };
        if !matches!(
            entry.snapshot.state,
            JobState::Running | JobState::Cancelling
        ) {
            return;
        }
        entry.snapshot.progress.apply(event);
        entry.snapshot.revision += 1;
    }

    fn emit_progress(&self, job_id: JobId) {
        let snapshot = {
            let state = self.lock_state();
            state.jobs.get(&job_id).map(|entry| entry.snapshot.clone())
        };
        if let Some(snapshot) = snapshot {
            self.bus.emit(AppEvent::JobUpdated(snapshot));
        }
    }

    async fn finish_job(
        &self,
        job_id: JobId,
        result: JobFinish,
        sink: &LogSink,
        request: &JobRequest,
    ) {
        let now = Utc::now();
        let mut outbox = Vec::new();
        let record = {
            let mut state = self.lock_state();
            // The job may already have been finalized by `shutdown` (Interrupted) or was
            // never claimed; in that case the worker result is intentionally discarded.
            let Some(mut entry) = state.remove_active(job_id) else {
                return;
            };
            let was_cancelling = entry.snapshot.state == JobState::Cancelling;
            let mut succeeded = false;
            match result {
                JobFinish::Success(outcome) => {
                    entry.snapshot.state = JobState::Succeeded;
                    entry.snapshot.outcome = Some(outcome);
                    entry.snapshot.error = None;
                    succeeded = true;
                }
                JobFinish::Cancelled => {
                    entry.snapshot.state = JobState::Cancelled;
                    entry.snapshot.error = None;
                    entry.snapshot.outcome = None;
                }
                JobFinish::Failed(error) => {
                    entry.snapshot.state = JobState::Failed;
                    entry.snapshot.error = Some(error);
                    entry.snapshot.outcome = None;
                }
                JobFinish::Interrupted(reason) => {
                    entry.snapshot.state = JobState::Interrupted { reason };
                    entry.snapshot.error = Some(JobError::interrupted(reason));
                    entry.snapshot.outcome = None;
                }
            }
            entry.snapshot.finished_at = Some(now);
            entry.snapshot.revision += 1;
            let snapshot = entry.snapshot.clone();

            // System lines of the job log (failures to write are logged and ignored).
            if succeeded {
                if was_cancelling {
                    sink.line(
                        LogStream::System,
                        "cancellation was requested, but the operation completed successfully",
                    );
                }
                let mut details = Vec::new();
                if let Some(outcome) = &snapshot.outcome {
                    if let Some(version) = &outcome.installed_version {
                        details.push(format!("installed_version={version}"));
                    }
                    if outcome.reboot_required {
                        details.push("reboot_required=true".to_owned());
                    }
                    if outcome.already_satisfied {
                        details.push("already_satisfied=true".to_owned());
                    }
                }
                let suffix = if details.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", details.join(", "))
                };
                sink.line(
                    LogStream::System,
                    &format!(
                        "job succeeded: {} {}{}",
                        action_verb(request.action()),
                        request.package(),
                        suffix
                    ),
                );
            } else if snapshot.state == JobState::Cancelled {
                sink.line(
                    LogStream::System,
                    &format!(
                        "job cancelled: {} {}",
                        action_verb(request.action()),
                        request.package()
                    ),
                );
            } else if matches!(snapshot.state, JobState::Interrupted { .. }) {
                if let Some(error) = &snapshot.error {
                    sink.line(
                        LogStream::System,
                        &format!("job interrupted [{}]: {}", error.code, error.message),
                    );
                }
            } else if let Some(error) = &snapshot.error {
                sink.line(
                    LogStream::System,
                    &format!("job failed [{}]: {}", error.code, error.message),
                );
            }

            outbox.push(AppEvent::JobUpdated(snapshot.clone()));
            if let Some(batch_id) = snapshot.batch_id {
                state.update_batch_job(batch_id, job_id, snapshot.state.clone(), now, &mut outbox);
            }
            let record = JobRecord {
                snapshot,
                request: entry.request,
                log_path: entry.log_path,
            };
            state.push_recent(record.snapshot.clone(), record.request.clone());
            record
        };
        let error_code = record
            .snapshot
            .error
            .as_ref()
            .map(|error| error.code.as_str())
            .unwrap_or("");
        let hresult = job_error_hresult(record.snapshot.error.as_ref());
        let is_failure = matches!(
            record.snapshot.state,
            JobState::Failed | JobState::Interrupted { .. }
        );
        if is_failure {
            tracing::warn!(
                job_id = %record.snapshot.id,
                provider = %record.snapshot.provider,
                action = record.snapshot.action.as_str(),
                state = record.snapshot.state.as_str(),
                error_code,
                hresult = ?hresult,
                "job finished with error"
            );
        } else {
            tracing::info!(
                job_id = %record.snapshot.id,
                provider = %record.snapshot.provider,
                action = record.snapshot.action.as_str(),
                state = record.snapshot.state.as_str(),
                error_code,
                hresult = ?hresult,
                "job finished"
            );
        }
        self.emit_all(outbox);
        // A succeeded job changed packages. A HelperLost interruption may also have left a
        // partially applied installation behind, so the UI lists are refreshed in both
        // cases to show the real state instead of trusting the cached one.
        let refresh_after = matches!(record.snapshot.state, JobState::Succeeded)
            || matches!(
                record.snapshot.state,
                JobState::Interrupted {
                    reason: InterruptReason::HelperLost
                }
            );
        let became_idle = self.persist_terminal(vec![record]).await;
        if became_idle {
            self.idle.notify_waiters();
        }
        if refresh_after {
            // Trailing-edge debounced refresh: emits DataChanged after the quiet period.
            self.query.schedule_refresh();
        }
    }
}

async fn worker_loop(
    queue: std::sync::Weak<JobQueue>,
    provider: Arc<dyn wingui_core::PackageProvider>,
    mut rx: mpsc::UnboundedReceiver<JobId>,
) {
    while let Some(job_id) = rx.recv().await {
        let Some(queue) = queue.upgrade() else {
            break;
        };
        let Some(claimed) = queue.claim_job(job_id) else {
            continue;
        };
        queue.execute_claimed(Arc::clone(&provider), claimed).await;
    }
}

async fn progress_consumer(
    queue: Arc<JobQueue>,
    job_id: JobId,
    mut rx: mpsc::Receiver<ProgressEvent>,
    mut stop: oneshot::Receiver<()>,
    interval: Duration,
) {
    let mut last_emit: Option<tokio::time::Instant> = None;
    let mut trailing: Option<tokio::time::Instant> = None;
    loop {
        let deadline =
            trailing.unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(3600));
        tokio::select! {
            biased;
            _ = &mut stop => {
                // Drain whatever the provider already sent; the terminal snapshot (and
                // its JobUpdated event) will carry the final progress.
                while let Ok(event) = rx.try_recv() {
                    queue.apply_progress(job_id, &event);
                }
                break;
            }
            () = tokio::time::sleep_until(deadline), if trailing.is_some() => {
                queue.emit_progress(job_id);
                last_emit = Some(tokio::time::Instant::now());
                trailing = None;
            }
            maybe = rx.recv() => {
                let Some(event) = maybe else { break; };
                queue.apply_progress(job_id, &event);
                let now = tokio::time::Instant::now();
                let due = match last_emit {
                    None => true,
                    Some(previous) => now.saturating_duration_since(previous) >= interval,
                };
                if due {
                    queue.emit_progress(job_id);
                    last_emit = Some(now);
                    trailing = None;
                } else if trailing.is_none() {
                    if let Some(previous) = last_emit {
                        trailing = Some(previous + interval);
                    }
                }
            }
        }
    }
}

/// Event published whenever persisted job history rows are created or updated.
fn history_changed() -> AppEvent {
    AppEvent::DataChanged {
        scope: DataScope::History,
    }
}

fn dedup_result(state: &QueueState, snapshot: JobSnapshot) -> SubmitResult {
    let batch = snapshot
        .batch_id
        .and_then(|batch_id| state.batches.get(&batch_id))
        .map(|batch| batch.snapshot.clone());
    SubmitResult {
        job: snapshot,
        batch,
        deduplicated: true,
    }
}

fn check_active(state: &QueueState, request: &JobRequest) -> Option<ActiveMatch> {
    let package = request.package();
    let action = request.action();
    for job_id in &state.order {
        let Some(entry) = state.jobs.get(job_id) else {
            continue;
        };
        if entry.snapshot.target.as_ref() != Some(package) {
            continue;
        }
        if entry.snapshot.action == action {
            return Some(ActiveMatch::Dedupe(Box::new(entry.snapshot.clone())));
        }
        return Some(ActiveMatch::Conflict(format!(
            "package {package} already has an active `{}` job ({})",
            entry.snapshot.action.as_str(),
            entry.snapshot.id
        )));
    }
    None
}

fn cancel_active_locked(
    state: &mut QueueState,
    id: JobId,
    now: Timestamp,
    outbox: &mut Vec<AppEvent>,
    terminal: &mut Vec<JobRecord>,
) -> Option<JobSnapshot> {
    let (job_state, batch_id, cancel) = {
        let entry = state.jobs.get(&id)?;
        (
            entry.snapshot.state.clone(),
            entry.snapshot.batch_id,
            entry.cancel.clone(),
        )
    };
    match job_state {
        JobState::Queued => {
            let mut entry = state.remove_active(id)?;
            entry.snapshot.state = JobState::Cancelled;
            entry.snapshot.error = None;
            entry.snapshot.outcome = None;
            entry.snapshot.finished_at = Some(now);
            entry.snapshot.revision += 1;
            let snapshot = entry.snapshot.clone();
            outbox.push(AppEvent::JobUpdated(snapshot.clone()));
            if let Some(batch_id) = batch_id {
                state.update_batch_job(batch_id, id, JobState::Cancelled, now, outbox);
            }
            let record = JobRecord {
                snapshot: snapshot.clone(),
                request: entry.request,
                log_path: entry.log_path,
            };
            state.push_recent(record.snapshot.clone(), record.request.clone());
            terminal.push(record);
            Some(snapshot)
        }
        JobState::WaitingForElevation | JobState::Running => {
            let snapshot = {
                let entry = state.jobs.get_mut(&id)?;
                entry.snapshot.state = JobState::Cancelling;
                entry.snapshot.revision += 1;
                entry.snapshot.clone()
            };
            cancel.cancel();
            outbox.push(AppEvent::JobUpdated(snapshot.clone()));
            if let Some(batch_id) = batch_id {
                state.update_batch_job(batch_id, id, JobState::Cancelling, now, outbox);
            }
            Some(snapshot)
        }
        JobState::Cancelling => state.jobs.get(&id).map(|entry| entry.snapshot.clone()),
        _ => None,
    }
}

fn recompute_batch(batch: &mut BatchEntry, now: Timestamp) -> Option<BatchSnapshot> {
    let total = batch.snapshot.job_ids.len() as u32;
    let mut succeeded = 0u32;
    let mut failed = 0u32;
    let mut cancelled = 0u32;
    let mut any_active = false;
    let mut any_running = false;
    for job_id in &batch.snapshot.job_ids {
        match batch.job_states.get(job_id) {
            Some(JobState::Queued | JobState::WaitingForElevation) => any_active = true,
            Some(JobState::Running | JobState::Cancelling) => {
                any_active = true;
                any_running = true;
            }
            Some(JobState::Succeeded) => succeeded += 1,
            Some(JobState::Failed | JobState::Interrupted { .. }) => failed += 1,
            Some(JobState::Cancelled) => cancelled += 1,
            None => any_active = true,
        }
    }
    let state = if any_active {
        if any_running {
            BatchState::Running
        } else {
            BatchState::Queued
        }
    } else if failed > 0 {
        BatchState::CompletedWithErrors
    } else if cancelled > 0 {
        BatchState::Cancelled
    } else {
        BatchState::Completed
    };
    let done = succeeded + failed + cancelled;
    let finished_at = if any_active {
        None
    } else {
        batch.snapshot.finished_at.or(Some(now))
    };
    let mut candidate = batch.snapshot.clone();
    candidate.state = state;
    candidate.total = total;
    candidate.done = done;
    candidate.succeeded = succeeded;
    candidate.failed = failed;
    candidate.cancelled = cancelled;
    candidate.finished_at = finished_at;
    if candidate == batch.snapshot {
        return None;
    }
    candidate.revision = batch.snapshot.revision + 1;
    batch.snapshot = candidate.clone();
    Some(candidate)
}

fn new_job_snapshot(
    request: &JobRequest,
    batch_id: Option<BatchId>,
    now: Timestamp,
) -> JobSnapshot {
    let package = request.package().clone();
    let action = request.action();
    JobSnapshot {
        id: JobId::new_v7(),
        batch_id,
        provider: package.provider.clone(),
        action,
        title: format!("{} {}", action_verb(action), package.id),
        target: Some(package),
        state: JobState::Queued,
        progress: JobProgress::new(now),
        execution: execution_lane_for(request),
        revision: 1,
        created_at: now,
        started_at: None,
        finished_at: None,
        error: None,
        outcome: None,
    }
}

/// Chooses the execution lane for a job request: install, uninstall and upgrade requests
/// with `scope == InstallScope::Machine` run on [`ExecutionLane::Elevated`] (through the
/// helper); every other request runs on [`ExecutionLane::Local`].
pub fn execution_lane_for(request: &JobRequest) -> ExecutionLane {
    let scope = match request {
        JobRequest::Install(request) => request.scope,
        JobRequest::Uninstall(request) => request.scope,
        JobRequest::Upgrade(request) => request.scope,
    };
    if scope == InstallScope::Machine {
        ExecutionLane::Elevated
    } else {
        ExecutionLane::Local
    }
}

fn job_error_hresult(error: Option<&JobError>) -> Option<i64> {
    let details = error?.details.as_ref()?;
    details
        .get("installer_failed")
        .or_else(|| details.get("download"))
        .and_then(|payload| payload.get("hresult"))
        .and_then(serde_json::Value::as_i64)
}

fn action_verb(action: JobAction) -> &'static str {
    match action {
        JobAction::Install => "Install",
        JobAction::Uninstall => "Uninstall",
        JobAction::Upgrade => "Upgrade",
        JobAction::Pin => "Pin",
        JobAction::Export => "Export",
        JobAction::Import => "Import",
        JobAction::RefreshSources => "Refresh sources",
    }
}

fn target_matches(target: &PackageRef, candidate: &PackageRef) -> bool {
    target.provider == candidate.provider
        && target.id == candidate.id
        && (target.source.is_none() || target.source == candidate.source)
}
