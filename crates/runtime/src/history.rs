//! SQLite job history (`rusqlite`, bundled, WAL, `PRAGMA user_version` migrations).
//!
//! The history database is the durable source of truth for finished jobs, the retry
//! source (`request_json`) and the crash-recovery marker: at startup every unfinished row
//! (left over from a crash or a hard kill) is rewritten to `Interrupted` by
//! [`HistoryStore::mark_unfinished_interrupted`].
//!
//! Every write goes through this store (single connection behind a mutex); async callers
//! (`JobQueue`, `AppService`) wrap calls in `tokio::task::spawn_blocking`.
//!
//! # Schema
//!
//! Schema version is stored in `PRAGMA user_version` (currently [`HISTORY_SCHEMA_VERSION`]
//! = 1). Table `jobs` keeps the columns from architecture §10 (`id`, `batch_id`,
//! `provider`, `action`, `package_id`, `source`, `title`, `request_json`, `state`,
//! `execution`, versions, `scope`, error fields, `reboot_required`, timestamps,
//! `log_path`) plus `snapshot_json`, which round-trips the full
//! [`JobSnapshot`] losslessly (progress, outcome, error details, revision).
//! Indexes: `(created_at, id)`, `batch_id`, `state`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration as StdDuration;

use chrono::Utc;
use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use wingui_core::{BatchId, JobId, ProviderId};

use crate::error::AppError;
use crate::jobs::{
    timestamp_to_db, InterruptReason, JobAction, JobError, JobRecord, JobRequest, JobSnapshot,
    JobState,
};

/// Current schema version of the history database (`PRAGMA user_version`).
pub const HISTORY_SCHEMA_VERSION: u32 = 1;

/// Default number of history items returned when `limit` is not set.
pub const DEFAULT_HISTORY_LIMIT: u32 = 50;
/// Upper bound applied to [`HistoryQuery::limit`].
pub const MAX_HISTORY_LIMIT: u32 = 500;

/// State filter for [`HistoryQuery`] (plain `snake_case` strings, suitable for IPC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStateFilter {
    /// `Queued` jobs.
    Queued,
    /// `WaitingForElevation` jobs.
    WaitingForElevation,
    /// `Running` jobs.
    Running,
    /// `Cancelling` jobs.
    Cancelling,
    /// `Succeeded` jobs.
    Succeeded,
    /// `Failed` jobs.
    Failed,
    /// `Cancelled` jobs.
    Cancelled,
    /// `Interrupted` jobs (any reason).
    Interrupted,
}

impl JobStateFilter {
    /// Stable lowercase name matching the `jobs.state` column.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::WaitingForElevation => "waiting_for_elevation",
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }
}

impl From<&JobState> for JobStateFilter {
    fn from(state: &JobState) -> Self {
        match state {
            JobState::Queued => Self::Queued,
            JobState::WaitingForElevation => Self::WaitingForElevation,
            JobState::Running => Self::Running,
            JobState::Cancelling => Self::Cancelling,
            JobState::Succeeded => Self::Succeeded,
            JobState::Failed => Self::Failed,
            JobState::Cancelled => Self::Cancelled,
            JobState::Interrupted { .. } => Self::Interrupted,
        }
    }
}

/// Query for [`HistoryStore::list_history`].
///
/// Results are ordered newest first by `(created_at DESC, id DESC)`. `limit` is clamped
/// to `1..=MAX_HISTORY_LIMIT` (default [`DEFAULT_HISTORY_LIMIT`]); `offset` skips that
/// many newest matching rows. `text` matches `title` or `package_id` case-insensitively
/// for ASCII (SQLite `LIKE`), with `%`/`_` escaped. Empty/whitespace `text` is ignored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryQuery {
    /// Maximum number of items to return.
    pub limit: u32,
    /// Number of newest matching items to skip.
    pub offset: u32,
    /// Only jobs of this provider.
    pub provider: Option<ProviderId>,
    /// Only jobs in this state.
    pub state: Option<JobStateFilter>,
    /// Only jobs of this action.
    pub action: Option<JobAction>,
    /// Substring of the title or package id.
    pub text: Option<String>,
    /// Only jobs of this batch.
    pub batch_id: Option<BatchId>,
}

impl Default for HistoryQuery {
    fn default() -> Self {
        Self {
            limit: DEFAULT_HISTORY_LIMIT,
            offset: 0,
            provider: None,
            state: None,
            action: None,
            text: None,
            batch_id: None,
        }
    }
}

impl HistoryQuery {
    /// Sets the page size (builder style).
    pub fn with_limit(mut self, limit: u32) -> Self {
        self.limit = limit;
        self
    }

    /// Sets the offset (builder style).
    pub fn with_offset(mut self, offset: u32) -> Self {
        self.offset = offset;
        self
    }
}

/// One page of job history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryPage {
    /// Matching jobs, newest first.
    pub items: Vec<JobSnapshot>,
    /// Total number of jobs matching the filters (ignoring limit/offset).
    pub total: u64,
}

/// Result of pruning history rows (used by [`HistoryStore::prune_detailed`] so the
/// caller can also remove the per-job log files of the removed rows).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HistoryPruneReport {
    /// Number of deleted history rows.
    pub deleted: usize,
    /// Ids of the deleted jobs (valid UUIDs only).
    pub deleted_ids: Vec<JobId>,
}

const V1_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS jobs (
    id TEXT PRIMARY KEY NOT NULL,
    batch_id TEXT,
    provider TEXT NOT NULL,
    action TEXT NOT NULL,
    package_id TEXT,
    source TEXT,
    title TEXT NOT NULL,
    request_json TEXT NOT NULL,
    snapshot_json TEXT NOT NULL,
    state TEXT NOT NULL,
    state_reason TEXT,
    execution TEXT NOT NULL,
    scope TEXT,
    target_version TEXT,
    installed_version TEXT,
    error_code TEXT,
    error_message TEXT,
    error_retryable INTEGER NOT NULL DEFAULT 0,
    hresult INTEGER,
    installer_exit_code INTEGER,
    reboot_required INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    started_at TEXT,
    finished_at TEXT,
    log_path TEXT
);
CREATE INDEX IF NOT EXISTS idx_jobs_created_at ON jobs (created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_jobs_batch_id ON jobs (batch_id);
CREATE INDEX IF NOT EXISTS idx_jobs_state ON jobs (state);
"#;

const UPSERT_SQL: &str = r#"
INSERT INTO jobs (
    id, batch_id, provider, action, package_id, source, title, request_json,
    snapshot_json, state, state_reason, execution, scope, target_version,
    installed_version, error_code, error_message, error_retryable, hresult,
    installer_exit_code, reboot_required, created_at, started_at, finished_at, log_path
) VALUES (
    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
    ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25
)
ON CONFLICT(id) DO UPDATE SET
    batch_id = excluded.batch_id,
    provider = excluded.provider,
    action = excluded.action,
    package_id = excluded.package_id,
    source = excluded.source,
    title = excluded.title,
    request_json = excluded.request_json,
    snapshot_json = excluded.snapshot_json,
    state = excluded.state,
    state_reason = excluded.state_reason,
    execution = excluded.execution,
    scope = excluded.scope,
    target_version = excluded.target_version,
    installed_version = excluded.installed_version,
    error_code = excluded.error_code,
    error_message = excluded.error_message,
    error_retryable = excluded.error_retryable,
    hresult = excluded.hresult,
    installer_exit_code = excluded.installer_exit_code,
    reboot_required = excluded.reboot_required,
    created_at = excluded.created_at,
    started_at = excluded.started_at,
    finished_at = excluded.finished_at,
    log_path = excluded.log_path
"#;

struct HistoryInner {
    conn: Mutex<Connection>,
    path: PathBuf,
}

/// Durable job history backed by a single SQLite connection (WAL mode).
///
/// Cloning shares the same connection (and mutex); it is cheap and `Send + Sync`.
#[derive(Clone)]
pub struct HistoryStore {
    inner: Arc<HistoryInner>,
}

impl std::fmt::Debug for HistoryStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HistoryStore")
            .field("path", &self.inner.path)
            .finish()
    }
}

impl HistoryStore {
    /// Opens (creating if necessary) the history database at `path` and applies pending
    /// migrations.
    ///
    /// * WAL journal mode, `synchronous = NORMAL`, `busy_timeout = 5s`;
    /// * `PRAGMA user_version` 0 → 1 creates the schema;
    /// * a newer database (`user_version` > [`HISTORY_SCHEMA_VERSION`]) is rejected with
    ///   [`AppError::Storage`];
    /// * before migrating an existing non-empty database, a copy of the file is saved as
    ///   `<name>.bak-v<old>-<timestamp>` next to it.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AppError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(&path)?;
        conn.busy_timeout(StdDuration::from_millis(5_000))?;
        let _mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")?;

        let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > HISTORY_SCHEMA_VERSION {
            return Err(AppError::Storage(format!(
                "database schema version {version} is newer than supported version {HISTORY_SCHEMA_VERSION}"
            )));
        }
        if version > 0 && version < HISTORY_SCHEMA_VERSION {
            backup_before_migration(&conn, &path, version)?;
        }
        if version < HISTORY_SCHEMA_VERSION {
            migrate_v0_to_v1(&conn)?;
        }

        Ok(Self {
            inner: Arc::new(HistoryInner {
                conn: Mutex::new(conn),
                path,
            }),
        })
    }

    /// Path of the database file.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Current schema version stored in `PRAGMA user_version`.
    pub fn schema_version(&self) -> Result<u32, AppError> {
        let conn = self.conn();
        Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?)
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.inner
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Inserts a new job row (`Queued` at submission time). Returns [`AppError::Storage`]
    /// if a row with the same id already exists.
    pub fn insert_job(&self, record: &JobRecord) -> Result<(), AppError> {
        let conn = self.conn();
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM jobs WHERE id = ?1",
                params![record.snapshot.id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_some() {
            return Err(AppError::Storage(format!(
                "job {} already exists in history",
                record.snapshot.id
            )));
        }
        upsert_conn(&conn, record)
    }

    /// Inserts several jobs in one transaction (used by `UpgradeAll`: either all rows are
    /// written or none).
    pub fn insert_jobs(&self, records: &[JobRecord]) -> Result<(), AppError> {
        if records.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        for record in records {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM jobs WHERE id = ?1",
                    params![record.snapshot.id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_some() {
                return Err(AppError::Storage(format!(
                    "job {} already exists in history",
                    record.snapshot.id
                )));
            }
            upsert_conn(&tx, record)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Persists the terminal state of a job (full-row upsert of the snapshot).
    pub fn update_job_finished(&self, record: &JobRecord) -> Result<(), AppError> {
        let conn = self.conn();
        upsert_conn(&conn, record)
    }

    /// Persists several finished jobs in one transaction.
    pub fn update_jobs_finished(&self, records: &[JobRecord]) -> Result<(), AppError> {
        if records.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        for record in records {
            upsert_conn(&tx, record)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Rewrites every unfinished job (`queued`, `waiting_for_elevation`, `running`,
    /// `cancelling`) to `Interrupted { reason }`, stamps `finished_at`, bumps `revision`
    /// and returns the affected ids in creation order.
    ///
    /// Called by `AppService::start` with [`InterruptReason::AppRestart`] to recover from
    /// a crash or hard kill of a previous process.
    pub fn mark_unfinished_interrupted(
        &self,
        reason: InterruptReason,
    ) -> Result<Vec<JobId>, AppError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let rows: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT snapshot_json FROM jobs \
                 WHERE state IN ('queued', 'waiting_for_elevation', 'running', 'cancelling') \
                 ORDER BY created_at ASC, id ASC",
            )?;
            let mapped = stmt.query_map([], |row| row.get::<_, String>(0))?;
            mapped.collect::<Result<Vec<_>, _>>()?
        };
        let now = Utc::now();
        let now_db = timestamp_to_db(&now);
        let error = JobError::interrupted(reason);
        let mut ids = Vec::with_capacity(rows.len());
        for snapshot_json in rows {
            let mut snapshot: JobSnapshot = serde_json::from_str(&snapshot_json)?;
            snapshot.state = JobState::Interrupted { reason };
            snapshot.error = Some(error.clone());
            snapshot.outcome = None;
            snapshot.finished_at = Some(now);
            snapshot.revision += 1;
            let new_snapshot_json = serde_json::to_string(&snapshot)?;
            tx.execute(
                "UPDATE jobs SET state = 'interrupted', state_reason = ?1, error_code = ?2, \
                 error_message = ?3, error_retryable = 0, finished_at = ?4, snapshot_json = ?5 \
                 WHERE id = ?6",
                params![
                    reason.as_str(),
                    error.code,
                    error.message,
                    now_db,
                    new_snapshot_json,
                    snapshot.id.to_string(),
                ],
            )?;
            ids.push(snapshot.id);
        }
        tx.commit()?;
        Ok(ids)
    }

    /// Returns the stored record (snapshot, structured request, log path) of one job.
    pub fn get_job_record(&self, id: JobId) -> Result<Option<JobRecord>, AppError> {
        let conn = self.conn();
        let row: Option<(String, String, Option<String>)> = conn
            .query_row(
                "SELECT snapshot_json, request_json, log_path FROM jobs WHERE id = ?1",
                params![id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        match row {
            None => Ok(None),
            Some((snapshot_json, request_json, log_path)) => {
                let snapshot: JobSnapshot = serde_json::from_str(&snapshot_json)?;
                let request: JobRequest = serde_json::from_str(&request_json)?;
                Ok(Some(JobRecord {
                    snapshot,
                    request,
                    log_path,
                }))
            }
        }
    }

    /// Queries job history with filters and offset/limit pagination.
    pub fn list_history(&self, query: &HistoryQuery) -> Result<HistoryPage, AppError> {
        let conn = self.conn();
        let mut clauses: Vec<&str> = Vec::new();
        let mut values: Vec<Value> = Vec::new();

        if let Some(provider) = &query.provider {
            clauses.push("provider = ?");
            values.push(Value::Text(provider.as_str().to_owned()));
        }
        if let Some(state) = query.state {
            clauses.push("state = ?");
            values.push(Value::Text(state.as_str().to_owned()));
        }
        if let Some(action) = query.action {
            clauses.push("action = ?");
            values.push(Value::Text(action.as_str().to_owned()));
        }
        if let Some(batch_id) = query.batch_id {
            clauses.push("batch_id = ?");
            values.push(Value::Text(batch_id.to_string()));
        }
        if let Some(text) = query
            .text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            clauses.push("(title LIKE ? ESCAPE '\\' OR IFNULL(package_id, '') LIKE ? ESCAPE '\\')");
            let pattern = format!("%{}%", escape_like(text));
            values.push(Value::Text(pattern.clone()));
            values.push(Value::Text(pattern));
        }

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        };

        let total: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM jobs{where_sql}"),
            params_from_iter(values.iter()),
            |row| row.get(0),
        )?;

        let limit = i64::from(query.limit.clamp(1, MAX_HISTORY_LIMIT));
        let offset = i64::from(query.offset);
        values.push(Value::Integer(limit));
        values.push(Value::Integer(offset));
        let sql = format!(
            "SELECT snapshot_json FROM jobs{where_sql} ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values.iter()), |row| {
            row.get::<_, String>(0)
        })?;
        let mut items = Vec::new();
        for row in rows {
            let snapshot_json = row?;
            let snapshot: JobSnapshot = serde_json::from_str(&snapshot_json)?;
            items.push(snapshot);
        }
        Ok(HistoryPage {
            items,
            total: total.max(0) as u64,
        })
    }

    /// Deletes old **terminal** history rows: first terminal rows created more than
    /// `retention_days` days ago, then terminal rows beyond the newest `max_entries` rows.
    ///
    /// Active/unfinished rows (`queued`, `waiting_for_elevation`, `running`, `cancelling`)
    /// are never deleted, even if they are older than the retention window or fall outside
    /// the newest `max_entries`. Returns the number of deleted rows.
    pub fn prune(&self, retention_days: u32, max_entries: u32) -> Result<usize, AppError> {
        Ok(self.prune_detailed(retention_days, max_entries)?.deleted)
    }

    /// Like [`HistoryStore::prune`], but also returns the ids of the deleted rows so the
    /// caller can remove their job log files. Only terminal rows are ever deleted; active
    /// rows are always preserved.
    pub(crate) fn prune_detailed(
        &self,
        retention_days: u32,
        max_entries: u32,
    ) -> Result<HistoryPruneReport, AppError> {
        const TERMINAL: &str = "'succeeded', 'failed', 'cancelled', 'interrupted'";
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let days = i64::from(retention_days.max(1));
        let cutoff = timestamp_to_db(&(Utc::now() - chrono::Duration::days(days)));
        let mut report = HistoryPruneReport::default();

        {
            let sql = format!(
                "DELETE FROM jobs WHERE state IN ({TERMINAL}) AND created_at < ?1 \
                 RETURNING id"
            );
            let mut stmt = tx.prepare(&sql)?;
            let rows = stmt.query_map(params![cutoff], |row| row.get::<_, String>(0))?;
            for row in rows {
                let id = row?;
                report.deleted += 1;
                if let Ok(job_id) = id.parse::<JobId>() {
                    report.deleted_ids.push(job_id);
                }
            }
        }
        {
            let sql = format!(
                "DELETE FROM jobs WHERE state IN ({TERMINAL}) AND id NOT IN (\
                     SELECT id FROM jobs ORDER BY created_at DESC, id DESC LIMIT ?1\
                 ) RETURNING id"
            );
            let mut stmt = tx.prepare(&sql)?;
            let rows = stmt.query_map(params![i64::from(max_entries)], |row| {
                row.get::<_, String>(0)
            })?;
            for row in rows {
                let id = row?;
                report.deleted += 1;
                if let Ok(job_id) = id.parse::<JobId>() {
                    report.deleted_ids.push(job_id);
                }
            }
        }
        tx.commit()?;
        Ok(report)
    }

    /// Flushes the WAL back into the main database file (best effort, used on shutdown).
    pub fn checkpoint(&self) -> Result<(), AppError> {
        let conn = self.conn();
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }
}

fn migrate_v0_to_v1(conn: &Connection) -> Result<(), AppError> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(V1_SCHEMA)?;
    tx.pragma_update(None, "user_version", i64::from(HISTORY_SCHEMA_VERSION))?;
    tx.commit()?;
    Ok(())
}

fn backup_before_migration(
    conn: &Connection,
    path: &Path,
    from_version: u32,
) -> Result<(), AppError> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("jobs.sqlite3");
    let stamp = Utc::now().format("%Y%m%dT%H%M%S%.3fZ");
    let backup = parent.join(format!("{file_name}.bak-v{from_version}-{stamp}"));
    std::fs::copy(path, &backup)?;
    Ok(())
}

fn upsert_conn(conn: &Connection, record: &JobRecord) -> Result<(), AppError> {
    let snapshot = &record.snapshot;
    let request_json = serde_json::to_string(&record.request)?;
    let snapshot_json = serde_json::to_string(snapshot)?;
    let state = snapshot.state.as_str();
    let state_reason: Option<&str> = match &snapshot.state {
        JobState::Interrupted { reason } => Some(reason.as_str()),
        _ => None,
    };
    let batch_id = snapshot.batch_id.map(|id| id.to_string());
    let target = snapshot.target.as_ref();
    let package_id = target.map(|package| package.id.clone());
    let source = target.and_then(|package| package.source.clone());
    let scope = request_scope(&record.request).map(install_scope_str);
    let target_version = request_version(&record.request).map(|version| version.0.clone());
    let installed_version = snapshot
        .outcome
        .as_ref()
        .and_then(|outcome| outcome.installed_version.as_ref())
        .map(|version| version.0.clone());
    let error = snapshot.error.as_ref();
    let hresult = error.and_then(|error| error_hresult(error.details.as_ref()));
    let installer_exit_code = error.and_then(|error| error_exit_code(error.details.as_ref()));
    let reboot_required = snapshot
        .outcome
        .as_ref()
        .map(|outcome| outcome.reboot_required)
        .unwrap_or(false);
    let created_at = timestamp_to_db(&snapshot.created_at);
    let started_at = snapshot.started_at.as_ref().map(timestamp_to_db);
    let finished_at = snapshot.finished_at.as_ref().map(timestamp_to_db);

    conn.execute(
        UPSERT_SQL,
        params![
            snapshot.id.to_string(),
            batch_id,
            snapshot.provider.as_str(),
            snapshot.action.as_str(),
            package_id,
            source,
            snapshot.title,
            request_json,
            snapshot_json,
            state,
            state_reason,
            snapshot.execution.as_str(),
            scope,
            target_version,
            installed_version,
            error.map(|error| error.code.as_str()),
            error.map(|error| error.message.as_str()),
            i64::from(error.map(|error| error.retryable).unwrap_or(false)),
            hresult,
            installer_exit_code,
            i64::from(reboot_required),
            created_at,
            started_at,
            finished_at,
            record.log_path,
        ],
    )?;
    Ok(())
}

fn request_scope(request: &JobRequest) -> Option<wingui_core::InstallScope> {
    match request {
        JobRequest::Install(request) => Some(request.scope),
        JobRequest::Uninstall(request) => Some(request.scope),
        JobRequest::Upgrade(request) => Some(request.scope),
    }
}

fn request_version(request: &JobRequest) -> Option<&wingui_core::Version> {
    match request {
        JobRequest::Install(request) => request.version.as_ref(),
        JobRequest::Upgrade(request) => request.version.as_ref(),
        JobRequest::Uninstall(_) => None,
    }
}

fn install_scope_str(scope: wingui_core::InstallScope) -> &'static str {
    match scope {
        wingui_core::InstallScope::Any => "any",
        wingui_core::InstallScope::User => "user",
        wingui_core::InstallScope::Machine => "machine",
    }
}

fn error_hresult(details: Option<&serde_json::Value>) -> Option<i64> {
    let details = details?;
    // `details` is the serialized `ProviderError`, keyed by its variant name:
    // `installer_failed` or `download` (whose error code is `download_failed`).
    details
        .get("installer_failed")
        .or_else(|| details.get("download"))
        .and_then(|payload| payload.get("hresult"))
        .and_then(serde_json::Value::as_i64)
}

fn error_exit_code(details: Option<&serde_json::Value>) -> Option<i64> {
    details?
        .get("installer_failed")
        .and_then(|payload| payload.get("exit_code"))
        .and_then(serde_json::Value::as_i64)
}

/// Escapes SQL `LIKE` wildcards using `\` as the escape character.
fn escape_like(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_like_escapes_wildcards() {
        assert_eq!(escape_like("100%_a\\b"), "100\\%\\_a\\\\b");
    }

    #[test]
    fn state_filter_matches_state_strings() {
        assert_eq!(
            JobStateFilter::from(&JobState::Interrupted {
                reason: InterruptReason::AppExit
            }),
            JobStateFilter::Interrupted
        );
        assert_eq!(JobStateFilter::Failed.as_str(), "failed");
    }

    #[test]
    fn history_query_defaults() {
        let query: HistoryQuery = serde_json::from_str("{}").unwrap();
        assert_eq!(query, HistoryQuery::default());
        assert_eq!(query.limit, DEFAULT_HISTORY_LIMIT);
        let query: HistoryQuery =
            serde_json::from_str(r#"{"state":"failed","text":"git","limit":10}"#).unwrap();
        assert_eq!(query.state, Some(JobStateFilter::Failed));
        assert_eq!(query.text.as_deref(), Some("git"));
        assert_eq!(query.limit, 10);
        let query = HistoryQuery::default().with_limit(5).with_offset(10);
        assert_eq!((query.limit, query.offset), (5, 10));
    }
}
