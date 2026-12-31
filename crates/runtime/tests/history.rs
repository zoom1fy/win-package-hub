//! `HistoryStore`: schema migration, CRUD, filters/pagination, restart marking, pruning
//! and persistence across reopen.

use std::path::PathBuf;

use chrono::Utc;
use rusqlite::Connection;
use wingui_core::{
    BatchId, InstallRequest, InstallScope, JobId, OpOutcome, PackageRef, ProviderError, ProviderId,
    Timestamp, UninstallRequest, UpgradeRequest, Version,
};
use wingui_runtime::{
    AppError, BatchKind, BatchSnapshot, BatchState, ExecutionLane, HistoryQuery, HistoryStore,
    InterruptReason, JobAction, JobError, JobProgress, JobRecord, JobRequest, JobSnapshot,
    JobState, JobStateFilter, HISTORY_SCHEMA_VERSION,
};
use wingui_testkit::{tempdir, TempDir};

const EXPECTED_COLUMNS: &[&str] = &[
    "id",
    "batch_id",
    "provider",
    "action",
    "package_id",
    "source",
    "title",
    "request_json",
    "snapshot_json",
    "state",
    "state_reason",
    "execution",
    "scope",
    "target_version",
    "installed_version",
    "error_code",
    "error_message",
    "error_retryable",
    "hresult",
    "installer_exit_code",
    "reboot_required",
    "created_at",
    "started_at",
    "finished_at",
    "log_path",
];

fn open(dir: &TempDir) -> (HistoryStore, PathBuf) {
    let path = dir.path().join("history").join("jobs.sqlite3");
    let store = HistoryStore::open(&path).unwrap();
    (store, path)
}

fn timestamp(offset_secs: i64) -> Timestamp {
    chrono::TimeZone::timestamp_opt(&Utc, 1_767_225_600 + offset_secs, 0)
        .single()
        .expect("valid timestamp")
}

fn record(
    provider: &str,
    package_id: &str,
    action: JobAction,
    state: JobState,
    created_at: Timestamp,
) -> JobRecord {
    let provider = ProviderId::new(provider).unwrap();
    let package = PackageRef::new(provider.clone(), package_id);
    let request = match action {
        JobAction::Install => JobRequest::Install(InstallRequest::new(package.clone())),
        JobAction::Uninstall => JobRequest::Uninstall(UninstallRequest::new(package.clone())),
        JobAction::Upgrade => JobRequest::Upgrade(UpgradeRequest::new(package.clone())),
        other => panic!("unsupported action {other:?}"),
    };
    let id = JobId::new_v7();
    let snapshot = JobSnapshot {
        id,
        batch_id: None,
        provider,
        action,
        target: Some(package),
        title: format!("{} {package_id}", action.as_str()),
        state,
        progress: JobProgress::default(),
        execution: ExecutionLane::Local,
        revision: 1,
        created_at,
        started_at: None,
        finished_at: None,
        error: None,
        outcome: None,
    };
    JobRecord::new(snapshot, request, Some(format!("logs/{id}.log")))
}

#[test]
fn migration_creates_schema_in_wal_mode_and_sets_user_version() {
    let dir = tempdir();
    let (store, path) = open(&dir);

    assert!(path.exists());
    assert_eq!(store.schema_version().unwrap(), HISTORY_SCHEMA_VERSION);
    assert_eq!(HISTORY_SCHEMA_VERSION, 1);

    let conn = Connection::open(&path).unwrap();
    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(journal_mode.to_lowercase(), "wal");

    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info('jobs')")
        .unwrap();
    let columns: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    for expected in EXPECTED_COLUMNS {
        assert!(
            columns.iter().any(|column| column == expected),
            "missing column `{expected}` in {columns:?}"
        );
    }

    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'jobs'")
        .unwrap();
    let indexes: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    for expected in ["idx_jobs_created_at", "idx_jobs_batch_id", "idx_jobs_state"] {
        assert!(
            indexes.iter().any(|index| index == expected),
            "missing index `{expected}` in {indexes:?}"
        );
    }
    assert_eq!(
        store.list_history(&HistoryQuery::default()).unwrap(),
        wingui_runtime::HistoryPage {
            items: Vec::new(),
            total: 0
        }
    );
}

#[test]
fn reopening_a_database_preserves_rows_and_a_newer_schema_is_rejected() {
    let dir = tempdir();
    let job = {
        let (store, path) = open(&dir);
        let job = record(
            "fake",
            "Git.Git",
            JobAction::Install,
            JobState::Queued,
            timestamp(0),
        );
        store.insert_job(&job).unwrap();
        assert_eq!(
            store.get_job_record(job.snapshot.id).unwrap(),
            Some(job.clone())
        );
        drop(store);

        // Reopen: data and schema version survive.
        let reopened = HistoryStore::open(&path).unwrap();
        assert_eq!(reopened.schema_version().unwrap(), HISTORY_SCHEMA_VERSION);
        let loaded = reopened.get_job_record(job.snapshot.id).unwrap().unwrap();
        assert_eq!(loaded, job);
        let page = reopened.list_history(&HistoryQuery::default()).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0], job.snapshot);
        assert!(reopened.get_job_record(JobId::new_v7()).unwrap().is_none());

        // A database written by a newer schema version is not opened (and not touched).
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", 99i64).unwrap();
        drop(conn);
        let err = HistoryStore::open(&path).unwrap_err();
        assert!(matches!(err, AppError::Storage(_)), "{err:?}");
        assert!(err.to_string().contains("99"), "{err}");
        job
    };
    // Still the same row after the failed open attempt.
    let (store, _) = open_existing(&dir);
    assert_eq!(store.get_job_record(job.snapshot.id).unwrap().unwrap(), job);

    // Existing databases at version 0 with leftover tables are migrated to v1 too.
    let legacy_dir = tempdir();
    let legacy_path = legacy_dir.path().join("legacy.sqlite3");
    {
        let conn = Connection::open(&legacy_path).unwrap();
        conn.execute_batch("CREATE TABLE unrelated (x INTEGER);")
            .unwrap();
    }
    let migrated = HistoryStore::open(&legacy_path).unwrap();
    assert_eq!(migrated.schema_version().unwrap(), 1);
}

fn open_existing(dir: &TempDir) -> (HistoryStore, PathBuf) {
    let path = dir.path().join("history").join("jobs.sqlite3");
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 1i64).unwrap();
    drop(conn);
    (HistoryStore::open(&path).unwrap(), path)
}

#[test]
fn duplicate_inserts_are_rejected_and_batch_inserts_are_atomic() {
    let dir = tempdir();
    let (store, _) = open(&dir);
    let first = record(
        "fake",
        "Git.Git",
        JobAction::Install,
        JobState::Queued,
        timestamp(0),
    );
    store.insert_job(&first).unwrap();

    // Same id again → storage error, original row intact.
    let err = store.insert_job(&first).unwrap_err();
    assert!(matches!(err, AppError::Storage(_)), "{err:?}");

    // insert_jobs with one duplicate rolls back the whole transaction.
    let fresh = record(
        "fake",
        "7zip.7zip",
        JobAction::Install,
        JobState::Queued,
        timestamp(1),
    );
    let err = store
        .insert_jobs(&[fresh.clone(), first.clone()])
        .unwrap_err();
    assert!(matches!(err, AppError::Storage(_)), "{err:?}");
    assert!(store.get_job_record(fresh.snapshot.id).unwrap().is_none());
    assert_eq!(
        store.list_history(&HistoryQuery::default()).unwrap().total,
        1
    );

    // A clean batch insert writes all rows at once.
    let second = record(
        "fake",
        "Notepad++.Notepad++",
        JobAction::Install,
        JobState::Queued,
        timestamp(2),
    );
    store.insert_jobs(&[fresh.clone(), second.clone()]).unwrap();
    assert_eq!(
        store.list_history(&HistoryQuery::default()).unwrap().total,
        3
    );
    assert!(store.insert_jobs(&[]).is_ok());
    assert!(store.update_jobs_finished(&[]).is_ok());
}

#[test]
fn full_snapshots_round_trip_through_snapshot_json_and_columns() {
    let dir = tempdir();
    let (store, path) = open(&dir);
    let batch_id = BatchId::new_v7();

    // Failed job with error details, progress, scope, hresult and exit code.
    let mut failed = record(
        "fake",
        "7zip.7zip",
        JobAction::Install,
        JobState::Running,
        timestamp(10),
    );
    failed.snapshot.batch_id = Some(batch_id);
    failed.snapshot.started_at = Some(timestamp(11));
    failed.snapshot.revision = 3;
    failed.snapshot.progress.phase = Some(wingui_core::Phase::Installing);
    failed.snapshot.progress.fraction = Some(0.5);
    failed.snapshot.progress.message = Some("installing".into());
    store.insert_job(&failed).unwrap();

    let error = ProviderError::InstallerFailed {
        hresult: Some(-2147024891),
        exit_code: Some(1603),
        message: "fatal error during installation".into(),
    };
    failed.snapshot.state = JobState::Failed;
    failed.snapshot.error = Some(JobError::from(&error));
    failed.snapshot.finished_at = Some(timestamp(12));
    failed.snapshot.revision = 4;
    store.update_job_finished(&failed).unwrap();

    let loaded = store.get_job_record(failed.snapshot.id).unwrap().unwrap();
    assert_eq!(loaded, failed);

    let conn = Connection::open(&path).unwrap();
    let (state, scope, hresult, exit_code, error_code, retryable, reboot, batch): (
        String,
        String,
        i64,
        i64,
        String,
        i64,
        i64,
        String,
    ) = conn
        .query_row(
            "SELECT state, scope, hresult, installer_exit_code, error_code, error_retryable, \
             reboot_required, batch_id FROM jobs WHERE id = ?1",
            [failed.snapshot.id.to_string()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(state, "failed");
    assert_eq!(scope, "any");
    assert_eq!(hresult, -2147024891);
    assert_eq!(exit_code, 1603);
    assert_eq!(error_code, "installer_failed");
    assert_eq!(retryable, 0);
    assert_eq!(reboot, 0);
    assert_eq!(batch, batch_id.to_string());

    // Succeeded job with outcome, installed version, requested version and scope.
    let mut succeeded = record(
        "fake",
        "Git.Git",
        JobAction::Upgrade,
        JobState::Running,
        timestamp(20),
    );
    if let JobRequest::Upgrade(request) = &mut succeeded.request {
        request.version = Some(Version::new("2.47.1"));
        request.scope = InstallScope::Machine;
    }
    succeeded.snapshot.started_at = Some(timestamp(21));
    succeeded.snapshot.finished_at = Some(timestamp(22));
    succeeded.snapshot.state = JobState::Succeeded;
    succeeded.snapshot.outcome =
        Some(OpOutcome::installed(Version::new("2.47.1")).with_reboot_required(true));
    succeeded.snapshot.revision = 7;
    store.insert_job(&succeeded).unwrap();

    let loaded = store
        .get_job_record(succeeded.snapshot.id)
        .unwrap()
        .unwrap();
    assert_eq!(loaded, succeeded);
    if let JobRequest::Upgrade(request) = &loaded.request {
        assert_eq!(request.version, Some(Version::new("2.47.1")));
        assert_eq!(request.scope, InstallScope::Machine);
    } else {
        panic!("expected upgrade request");
    }

    let (installed_version, target_version, scope, reboot, state): (String, String, String, i64, String) = conn
        .query_row(
            "SELECT installed_version, target_version, scope, reboot_required, state FROM jobs WHERE id = ?1",
            [succeeded.snapshot.id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .unwrap();
    assert_eq!(installed_version, "2.47.1");
    assert_eq!(target_version, "2.47.1");
    assert_eq!(scope, "machine");
    assert_eq!(reboot, 1);
    assert_eq!(state, "succeeded");
}

#[test]
fn list_history_supports_pagination_ordering_and_filters() {
    let dir = tempdir();
    let (store, _) = open(&dir);

    let actions = [JobAction::Install, JobAction::Uninstall, JobAction::Upgrade];
    let states = [JobState::Succeeded, JobState::Failed, JobState::Cancelled];
    let mut inserted = Vec::new();
    for i in 0..25i64 {
        let provider = if i % 2 == 0 { "fake" } else { "alt" };
        let action = actions[(i % 3) as usize];
        let state = states[((i + 1) % 3) as usize].clone();
        let package_id = format!("App.A{i:02}");
        let job = record(provider, &package_id, action, state, timestamp(i * 10));
        store.insert_job(&job).unwrap();
        inserted.push(job.snapshot);
    }

    // Default query: newest first, all items, total ignores paging.
    let page = store.list_history(&HistoryQuery::default()).unwrap();
    assert_eq!(page.total, 25);
    assert_eq!(page.items.len(), 25);
    let expected_order: Vec<JobId> = inserted.iter().rev().map(|snapshot| snapshot.id).collect();
    let actual_order: Vec<JobId> = page.items.iter().map(|snapshot| snapshot.id).collect();
    assert_eq!(actual_order, expected_order);
    for pair in page.items.windows(2) {
        assert!(pair[0].created_at >= pair[1].created_at);
    }

    // Offset/limit pagination covers every row exactly once.
    let mut paged_ids = Vec::new();
    for offset in [0u32, 10, 20] {
        let page = store
            .list_history(&HistoryQuery::default().with_limit(10).with_offset(offset))
            .unwrap();
        assert_eq!(page.total, 25);
        assert_eq!(page.items.len(), if offset == 20 { 5 } else { 10 });
        paged_ids.extend(page.items.iter().map(|snapshot| snapshot.id));
    }
    assert_eq!(paged_ids, expected_order);
    let beyond = store
        .list_history(&HistoryQuery::default().with_limit(10).with_offset(100))
        .unwrap();
    assert_eq!(beyond.total, 25);
    assert!(beyond.items.is_empty());

    // limit is clamped: 0 behaves like 1, huge values like MAX_HISTORY_LIMIT.
    assert_eq!(
        store
            .list_history(&HistoryQuery::default().with_limit(0))
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(
        store
            .list_history(&HistoryQuery::default().with_limit(100_000))
            .unwrap()
            .items
            .len(),
        25
    );

    // provider filter
    let alt = ProviderId::new("alt").unwrap();
    let alt_page = store
        .list_history(&HistoryQuery {
            provider: Some(alt.clone()),
            ..HistoryQuery::default()
        })
        .unwrap();
    let expected_alt = inserted
        .iter()
        .filter(|snapshot| snapshot.provider == alt)
        .count() as u64;
    assert_eq!(alt_page.total, expected_alt);
    assert!(alt_page
        .items
        .iter()
        .all(|snapshot| snapshot.provider == alt));

    // state filter (including Interrupted via JobStateFilter)
    let failed_page = store
        .list_history(&HistoryQuery {
            state: Some(JobStateFilter::Failed),
            ..HistoryQuery::default()
        })
        .unwrap();
    let expected_failed = inserted
        .iter()
        .filter(|snapshot| snapshot.state == JobState::Failed)
        .count() as u64;
    assert_eq!(failed_page.total, expected_failed);
    assert!(failed_page
        .items
        .iter()
        .all(|snapshot| snapshot.state == JobState::Failed));
    assert!(failed_page.total > 0);

    // action filter
    let install_page = store
        .list_history(&HistoryQuery {
            action: Some(JobAction::Install),
            ..HistoryQuery::default()
        })
        .unwrap();
    let expected_install = inserted
        .iter()
        .filter(|snapshot| snapshot.action == JobAction::Install)
        .count() as u64;
    assert_eq!(install_page.total, expected_install);
    assert!(install_page
        .items
        .iter()
        .all(|snapshot| snapshot.action == JobAction::Install));

    // combined filters (for i % 6 == 0: provider fake, action install, state failed)
    let combined = store
        .list_history(&HistoryQuery {
            provider: Some(ProviderId::new("fake").unwrap()),
            action: Some(JobAction::Install),
            state: Some(JobStateFilter::Failed),
            ..HistoryQuery::default()
        })
        .unwrap();
    let expected_combined = inserted
        .iter()
        .filter(|snapshot| {
            snapshot.provider.as_str() == "fake"
                && snapshot.action == JobAction::Install
                && snapshot.state == JobState::Failed
        })
        .count() as u64;
    assert_eq!(combined.total, expected_combined);
    assert!(combined.total > 0);
    assert!(combined.items.iter().all(|snapshot| {
        snapshot.provider.as_str() == "fake"
            && snapshot.action == JobAction::Install
            && snapshot.state == JobState::Failed
    }));

    // text filter matches package id / title case-insensitively
    let text_page = store
        .list_history(&HistoryQuery {
            text: Some("app.a17".into()),
            ..HistoryQuery::default()
        })
        .unwrap();
    assert_eq!(text_page.total, 1);
    assert_eq!(text_page.items[0].target.as_ref().unwrap().id, "App.A17");
    let title_page = store
        .list_history(&HistoryQuery {
            text: Some("UNINSTALL app.a04".into()),
            ..HistoryQuery::default()
        })
        .unwrap();
    assert_eq!(title_page.total, 1);
    assert_eq!(title_page.items[0].target.as_ref().unwrap().id, "App.A04");
    // whitespace-only text is ignored
    assert_eq!(
        store
            .list_history(&HistoryQuery {
                text: Some("   ".into()),
                ..HistoryQuery::default()
            })
            .unwrap()
            .total,
        25
    );

    // LIKE wildcards in the search text are matched literally. Package ids cannot contain
    // `%`, so it only appears in the title (which is also searched).
    let mut percent = record(
        "fake",
        "Odd.100Done",
        JobAction::Install,
        JobState::Succeeded,
        timestamp(1000),
    );
    percent.snapshot.title = "Install 100% Done".into();
    store.insert_job(&percent).unwrap();
    let wildcard_page = store
        .list_history(&HistoryQuery {
            text: Some("100%".into()),
            ..HistoryQuery::default()
        })
        .unwrap();
    assert_eq!(wildcard_page.total, 1);
    assert_eq!(wildcard_page.items[0].id, percent.snapshot.id);
    let underscore_page = store
        .list_history(&HistoryQuery {
            text: Some("App_A".into()),
            ..HistoryQuery::default()
        })
        .unwrap();
    assert_eq!(
        underscore_page.total, 0,
        "`_` must not act as a single-char wildcard"
    );

    // batch_id filter
    let batch_id = BatchId::new_v7();
    for i in 0..2 {
        let mut job = record(
            "fake",
            &format!("Batch.App{i}"),
            JobAction::Upgrade,
            JobState::Queued,
            timestamp(2000 + i),
        );
        job.snapshot.batch_id = Some(batch_id);
        store.insert_job(&job).unwrap();
    }
    let batch_page = store
        .list_history(&HistoryQuery {
            batch_id: Some(batch_id),
            ..HistoryQuery::default()
        })
        .unwrap();
    assert_eq!(batch_page.total, 2);
    assert!(batch_page
        .items
        .iter()
        .all(|snapshot| snapshot.batch_id == Some(batch_id)));
}

#[test]
fn mark_unfinished_interrupted_only_touches_active_rows() {
    let dir = tempdir();
    let (store, path) = open(&dir);

    let queued = record(
        "fake",
        "Q.App",
        JobAction::Install,
        JobState::Queued,
        timestamp(0),
    );
    let waiting = record(
        "fake",
        "W.App",
        JobAction::Install,
        JobState::WaitingForElevation,
        timestamp(1),
    );
    let running = record(
        "fake",
        "R.App",
        JobAction::Install,
        JobState::Running,
        timestamp(2),
    );
    let cancelling = record(
        "fake",
        "C.App",
        JobAction::Upgrade,
        JobState::Cancelling,
        timestamp(3),
    );
    let succeeded = record(
        "fake",
        "S.App",
        JobAction::Install,
        JobState::Succeeded,
        timestamp(4),
    );
    let failed = record(
        "fake",
        "F.App",
        JobAction::Install,
        JobState::Failed,
        timestamp(5),
    );
    let cancelled = record(
        "fake",
        "X.App",
        JobAction::Install,
        JobState::Cancelled,
        timestamp(6),
    );
    let terminal = [succeeded.clone(), failed.clone(), cancelled.clone()];
    let active = [queued, waiting, running, cancelling];
    for job in active.iter().chain(terminal.iter()) {
        store.insert_job(job).unwrap();
    }

    let affected = store
        .mark_unfinished_interrupted(InterruptReason::AppRestart)
        .unwrap();
    let expected_ids: Vec<JobId> = active.iter().map(|job| job.snapshot.id).collect();
    assert_eq!(affected, expected_ids);

    for job in &active {
        let loaded = store.get_job_record(job.snapshot.id).unwrap().unwrap();
        assert_eq!(
            loaded.snapshot.state,
            JobState::Interrupted {
                reason: InterruptReason::AppRestart
            }
        );
        let error = loaded.snapshot.error.as_ref().unwrap();
        assert_eq!(error.code, "interrupted.app_restart");
        assert!(!error.retryable);
        assert!(error.message.contains("app_restart"));
        assert!(loaded.snapshot.finished_at.is_some());
        assert_eq!(loaded.snapshot.revision, job.snapshot.revision + 1);
        // The request is preserved for the record.
        assert_eq!(loaded.request, job.request);
        assert_eq!(loaded.log_path, job.log_path);
    }
    for job in &terminal {
        let loaded = store.get_job_record(job.snapshot.id).unwrap().unwrap();
        assert_eq!(loaded, *job);
    }

    // A second call is a no-op.
    assert!(store
        .mark_unfinished_interrupted(InterruptReason::AppRestart)
        .unwrap()
        .is_empty());

    // The state filter finds them and the raw columns are updated.
    let interrupted = store
        .list_history(&HistoryQuery {
            state: Some(JobStateFilter::Interrupted),
            ..HistoryQuery::default()
        })
        .unwrap();
    assert_eq!(interrupted.total, 4);
    assert!(interrupted
        .items
        .iter()
        .all(|snapshot| snapshot.error.as_ref().unwrap().code == "interrupted.app_restart"));

    let conn = Connection::open(&path).unwrap();
    for job in &active {
        let (state, reason, code, finished): (String, String, String, String) = conn
            .query_row(
                "SELECT state, state_reason, error_code, finished_at FROM jobs WHERE id = ?1",
                [job.snapshot.id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(state, "interrupted");
        assert_eq!(reason, "app_restart");
        assert_eq!(code, "interrupted.app_restart");
        assert!(finished.ends_with('Z'));
    }
}

#[test]
fn prune_removes_old_rows_and_enforces_max_entries() {
    let dir = tempdir();
    let (store, _) = open(&dir);

    let now = Utc::now();
    // 3 old rows (40 days ago) and 7 recent rows.
    for i in 0..10i64 {
        let created = if i < 3 {
            now - chrono::Duration::days(40) + chrono::Duration::seconds(i)
        } else {
            now - chrono::Duration::seconds(10 - i)
        };
        let job = record(
            "fake",
            &format!("App.{i}"),
            JobAction::Install,
            JobState::Succeeded,
            created,
        );
        store.insert_job(&job).unwrap();
    }
    assert_eq!(
        store.list_history(&HistoryQuery::default()).unwrap().total,
        10
    );

    let deleted = store.prune(30, 1_000).unwrap();
    assert_eq!(deleted, 3);
    assert_eq!(
        store.list_history(&HistoryQuery::default()).unwrap().total,
        7
    );

    // Max entries keeps the newest rows by (created_at, id).
    let before: Vec<JobId> = store
        .list_history(&HistoryQuery::default())
        .unwrap()
        .items
        .iter()
        .map(|snapshot| snapshot.id)
        .collect();
    assert_eq!(before.len(), 7);
    let deleted = store.prune(3_650, 3).unwrap();
    assert_eq!(deleted, 4);
    let after: Vec<JobId> = store
        .list_history(&HistoryQuery::default())
        .unwrap()
        .items
        .iter()
        .map(|snapshot| snapshot.id)
        .collect();
    assert_eq!(after, before[..3].to_vec());

    // Nothing to delete.
    assert_eq!(store.prune(3_650, 100).unwrap(), 0);
    assert_eq!(store.prune(30, 3).unwrap(), 0);
    assert_eq!(
        store.list_history(&HistoryQuery::default()).unwrap().total,
        3
    );
}

#[test]
fn prune_never_deletes_active_rows_and_enforces_limit_on_terminal_rows() {
    let dir = tempdir();
    let (store, _) = open(&dir);
    let now = Utc::now();

    // Old terminal row (40 days ago), old active rows (40 days ago) and fresh terminal row.
    let old_terminal = record(
        "fake",
        "Old.Terminal",
        JobAction::Install,
        JobState::Succeeded,
        now - chrono::Duration::days(40),
    );
    let old_running = record(
        "fake",
        "Old.Running",
        JobAction::Install,
        JobState::Running,
        now - chrono::Duration::days(40),
    );
    let old_queued = record(
        "fake",
        "Old.Queued",
        JobAction::Install,
        JobState::Queued,
        now - chrono::Duration::days(40) + chrono::Duration::seconds(1),
    );
    let old_waiting = record(
        "fake",
        "Old.Waiting",
        JobAction::Install,
        JobState::WaitingForElevation,
        now - chrono::Duration::days(40) + chrono::Duration::seconds(2),
    );
    let old_cancelling = record(
        "fake",
        "Old.Cancelling",
        JobAction::Install,
        JobState::Cancelling,
        now - chrono::Duration::days(40) + chrono::Duration::seconds(3),
    );
    let fresh_older = record(
        "fake",
        "Fresh.Older",
        JobAction::Install,
        JobState::Failed,
        now - chrono::Duration::seconds(20),
    );
    let fresh_newer = record(
        "fake",
        "Fresh.Newer",
        JobAction::Install,
        JobState::Failed,
        now - chrono::Duration::seconds(10),
    );
    for job in [
        &old_terminal,
        &old_running,
        &old_queued,
        &old_waiting,
        &old_cancelling,
        &fresh_older,
        &fresh_newer,
    ] {
        store.insert_job(job).unwrap();
    }

    // Age retention deletes only the old terminal row; active rows survive.
    assert_eq!(store.prune(30, 1_000).unwrap(), 1);
    let ids: Vec<JobId> = store
        .list_history(&HistoryQuery::default())
        .unwrap()
        .items
        .iter()
        .map(|snapshot| snapshot.id)
        .collect();
    assert!(!ids.contains(&old_terminal.snapshot.id));
    for active in [&old_running, &old_queued, &old_waiting, &old_cancelling] {
        assert!(ids.contains(&active.snapshot.id), "active row was pruned");
    }

    // Max-entries enforcement keeps the newest 1 terminal row and never touches active rows.
    assert_eq!(store.prune(3_650, 1).unwrap(), 1);
    let remaining = store.list_history(&HistoryQuery::default()).unwrap();
    let ids: Vec<JobId> = remaining.items.iter().map(|snapshot| snapshot.id).collect();
    assert!(ids.contains(&fresh_newer.snapshot.id));
    assert!(!ids.contains(&fresh_older.snapshot.id));
    for active in [&old_running, &old_queued, &old_waiting, &old_cancelling] {
        assert!(ids.contains(&active.snapshot.id), "active row was pruned");
    }
    assert_eq!(remaining.total, 5);
}

#[test]
fn batch_snapshot_types_are_serializable_for_future_persistence() {
    // Guards that batch types stay serde-compatible (used by AppEvent and future tables).
    let snapshot = BatchSnapshot {
        id: BatchId::new_v7(),
        kind: BatchKind::UpgradeAll,
        provider: ProviderId::new("fake").unwrap(),
        job_ids: vec![JobId::new_v7()],
        state: BatchState::Queued,
        total: 1,
        done: 0,
        succeeded: 0,
        failed: 0,
        cancelled: 0,
        created_at: Utc::now(),
        finished_at: None,
        revision: 1,
    };
    let json = serde_json::to_string(&snapshot).unwrap();
    let back: BatchSnapshot = serde_json::from_str(&json).unwrap();
    assert_eq!(back, snapshot);
}
