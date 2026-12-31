//! `AppService` facade: snapshot, start/subscribe ordering, proxied read calls, shutdown
//! semantics, restart recovery, settings events and multi-provider concurrency.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{
    collect_until, install, job_record_at, job_record_with_state, next_event, package,
    wait_job_state, wait_job_terminal, TestApp, TIMEOUT,
};
use wingui_core::{
    JobId, LogStream, PackageProvider, PackageRef, ProviderError, ProviderId, SearchQuery, Version,
};
use wingui_runtime::{
    AppError, AppEvent, AppService, DataScope, ExecutionLane, HistoryQuery, HistoryStore,
    InterruptReason, JobAction, JobState, JobStateFilter, LogStore, Settings, Theme,
};
use wingui_testkit::{tempdir, wait_until, FakeProvider};

#[tokio::test(flavor = "multi_thread")]
async fn snapshot_starts_with_checking_provider_and_empty_state() {
    let dir = tempdir();
    let fake = Arc::new(FakeProvider::demo());
    let service = AppService::builder(dir.path())
        .with_provider(fake.clone() as Arc<dyn PackageProvider>)
        .build()
        .unwrap();

    let snapshot = service.snapshot();
    assert_eq!(snapshot.seq, 0);
    assert_eq!(snapshot.providers.len(), 1);
    assert_eq!(snapshot.providers[0].id, fake_id());
    assert!(snapshot.providers[0].status.is_checking());
    assert!(snapshot.providers[0].capabilities.install);
    assert!(snapshot.providers[0].capabilities.rich_progress);
    assert!(snapshot.active_jobs.is_empty());
    assert!(snapshot.batches.is_empty());
    assert_eq!(snapshot.settings, Settings::default());
    assert!(!service.is_started());
    assert!(!service.is_shutdown());
    assert!(service.settings_load_warning().is_none());
    // Settings file was created on construction.
    assert!(dir.path().join("settings.json").exists());
    assert_eq!(service.config().data_dir, dir.path());

    // Explicit status refresh works before start() and emits ProviderStatusChanged.
    let mut rx = service.subscribe();
    let status = service.refresh_provider_status(&fake_id()).await.unwrap();
    assert!(status.is_ready());
    let envelope = next_event(&mut rx, TIMEOUT, |event| {
        matches!(event, AppEvent::ProviderStatusChanged(_))
    })
    .await;
    assert_eq!(envelope.seq, 1);
    assert_eq!(
        envelope.event,
        AppEvent::ProviderStatusChanged(status.clone())
    );
    assert!(service.snapshot().providers[0].status.is_ready());
    assert_eq!(service.snapshot().seq, 1);

    // Refreshing with an unchanged status does not emit anything.
    let again = service.refresh_provider_status(&fake_id()).await.unwrap();
    assert_eq!(again, status);
    assert_eq!(service.snapshot().seq, 1);

    // Unknown provider.
    let unknown = ProviderId::new("missing").unwrap();
    let err = service.refresh_provider_status(&unknown).await.unwrap_err();
    assert!(matches!(err, AppError::ProviderNotFound(_)), "{err:?}");
    assert_eq!(err.code(), "provider_not_found");
    match service.registry().get(&unknown) {
        Ok(_) => panic!("unknown provider must not resolve"),
        Err(err) => assert!(matches!(err, AppError::ProviderNotFound(_)), "{err:?}"),
    }

    service.shutdown().await;
}

fn fake_id() -> ProviderId {
    ProviderId::new("fake").unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn subscribe_before_start_receives_background_status_events() {
    let dir = tempdir();
    let fake = Arc::new(FakeProvider::demo());
    let service = AppService::builder(dir.path())
        .with_provider(fake.clone() as Arc<dyn PackageProvider>)
        .with_refresh_debounce(Duration::from_millis(20))
        .build()
        .unwrap();

    let mut rx = service.subscribe();
    service.start().await.unwrap();
    assert!(service.is_started());

    // The background health check publishes the Ready status.
    let envelope = next_event(
        &mut rx,
        TIMEOUT,
        |event| matches!(event, AppEvent::ProviderStatusChanged(status) if status.is_ready()),
    )
    .await;
    assert_eq!(envelope.seq, 1);
    assert!(matches!(
        &envelope.event,
        AppEvent::ProviderStatusChanged(wingui_core::ProviderStatus::Ready(info)) if info.id == fake_id()
    ));
    assert!(service.snapshot().providers[0].status.is_ready());
    assert_eq!(service.snapshot().seq, 1);

    // start() is idempotent: no duplicate status refresh or events.
    service.start().await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(service.snapshot().seq, 1);
    assert_eq!(
        common::count_calls(&fake, |call| matches!(
            call,
            wingui_testkit::FakeCall::Status
        )),
        1
    );

    service.shutdown().await;
    // start() after shutdown is rejected.
    assert!(matches!(service.start().await, Err(AppError::Shutdown)));
}

#[tokio::test(flavor = "multi_thread")]
async fn search_and_details_are_proxied_to_the_provider() {
    let app = TestApp::start_demo().await;

    let result = app
        .service
        .search(&fake_id(), SearchQuery::new("git"))
        .await
        .unwrap();
    assert!(!result.truncated);
    assert_eq!(result.hits.len(), 1);
    assert_eq!(result.hits[0].package.id, "Git.Git");
    assert_eq!(result.hits[0].latest_version, Some(Version::new("2.47.1")));

    // Limit + truncated flag.
    let limited = app
        .service
        .search(&fake_id(), SearchQuery::new("o").with_limit(1))
        .await
        .unwrap();
    assert_eq!(limited.hits.len(), 1);
    assert!(limited.truncated);

    // Exact id lookup.
    let exact = app
        .service
        .search(
            &fake_id(),
            SearchQuery::new("7zip.7zip").with_exact_id(true),
        )
        .await
        .unwrap();
    assert_eq!(exact.hits.len(), 1);
    assert_eq!(exact.hits[0].package.id, "7zip.7zip");

    let details = app.service.details(&package("Git.Git")).await.unwrap();
    assert_eq!(details.name, "Git");
    assert_eq!(details.latest_version, Some(Version::new("2.47.1")));
    assert_eq!(details.versions.len(), 4);
    assert_eq!(details.license.as_deref(), Some("GPL-2.0"));

    // Provider errors are mapped to typed AppError variants.
    let missing = app
        .service
        .details(&package("Missing.App"))
        .await
        .unwrap_err();
    assert!(
        matches!(missing, AppError::Provider(ProviderError::NotFound { .. })),
        "{missing:?}"
    );
    assert_eq!(missing.code(), "not_found");

    let unknown_provider = ProviderId::new("nope").unwrap();
    let error = app
        .service
        .search(&unknown_provider, SearchQuery::new("git"))
        .await
        .unwrap_err();
    assert!(matches!(error, AppError::ProviderNotFound(_)));

    let invalid = app
        .service
        .search(&fake_id(), SearchQuery::new("   "))
        .await
        .unwrap_err();
    assert!(
        matches!(invalid, AppError::InvalidRequest(_)),
        "{invalid:?}"
    );
    assert_eq!(invalid.code(), "invalid_request");

    let invalid_package = PackageRef::new(fake_id(), "bad\nid");
    let error = app.service.details(&invalid_package).await.unwrap_err();
    assert!(matches!(error, AppError::InvalidRequest(_)), "{error:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sources_are_proxied_to_the_provider() {
    let app = TestApp::start_demo().await;

    let sources = app.service.list_sources(&fake_id()).await.unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].id, "fake");
    assert_eq!(sources[0].name, "fake");
    assert_eq!(sources[0].kind, "fake");
    assert_eq!(sources[0].argument, None);
    assert!(!sources[0].explicit);

    // The reported source name is accepted by search as a source filter.
    let filtered = app
        .service
        .search(&fake_id(), SearchQuery::new("git").with_sources(["fake"]))
        .await
        .unwrap();
    assert_eq!(filtered.hits.len(), 1);
    assert_eq!(filtered.hits[0].package.id, "Git.Git");
    let missing = app
        .service
        .search(&fake_id(), SearchQuery::new("git").with_sources(["winget"]))
        .await
        .unwrap();
    assert!(missing.hits.is_empty());

    // Unknown providers yield ProviderNotFound.
    let unknown = ProviderId::new("nope").unwrap();
    let error = app.service.list_sources(&unknown).await.unwrap_err();
    assert!(matches!(error, AppError::ProviderNotFound(_)), "{error:?}");
    assert_eq!(error.code(), "provider_not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_marks_active_jobs_interrupted_and_stops_workers() {
    let app = TestApp::start_demo().await;
    app.fake.hang_next();

    let first = app.service.submit(install("7zip.7zip")).await.unwrap().job;
    wait_job_state(&app.service, first.id, JobState::Running).await;
    let second = app
        .service
        .submit(install("Notepad++.Notepad++"))
        .await
        .unwrap()
        .job;
    assert_eq!(second.state, JobState::Queued);
    assert_eq!(app.service.list_jobs().len(), 2);

    let mut rx = app.service.subscribe();
    tokio::time::timeout(TIMEOUT, app.service.shutdown())
        .await
        .expect("shutdown must not hang on a hanging provider job");
    assert!(app.service.is_shutdown());
    assert!(app.service.list_jobs().is_empty());

    let interrupted = JobState::Interrupted {
        reason: InterruptReason::AppExit,
    };
    for id in [first.id, second.id] {
        let stored = app.service.get_job(id).await.unwrap();
        assert_eq!(
            stored.state, interrupted,
            "job {id} must be interrupted on exit"
        );
        let error = stored.error.as_ref().unwrap();
        assert_eq!(error.code, "interrupted.app_exit");
        assert!(!error.retryable);
        assert!(stored.finished_at.is_some());
        assert_eq!(stored.execution, ExecutionLane::Local);
        assert_eq!(stored.action, JobAction::Install);
    }

    // Both terminal snapshots were published.
    let events = collect_until(&mut rx, TIMEOUT, |event| {
        matches!(event, AppEvent::JobUpdated(snapshot) if snapshot.id == second.id && snapshot.is_terminal())
    })
    .await;
    for id in [first.id, second.id] {
        assert!(
            events.iter().any(|envelope| matches!(
                &envelope.event,
                AppEvent::JobUpdated(snapshot) if snapshot.id == id && snapshot.state == interrupted
            )),
            "missing Interrupted event for job {id}"
        );
    }

    // Persisted in history as Interrupted; the history change is announced only after the
    // database write, i.e. after the terminal JobUpdated snapshots.
    let history_event = next_event(&mut rx, TIMEOUT, |event| {
        matches!(
            event,
            AppEvent::DataChanged {
                scope: DataScope::History
            }
        )
    })
    .await;
    assert!(history_event.seq > events.last().unwrap().seq);
    let page = app
        .service
        .list_history(HistoryQuery {
            state: Some(JobStateFilter::Interrupted),
            ..HistoryQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.total, 2);
    assert!(page
        .items
        .iter()
        .all(|snapshot| snapshot.error.as_ref().unwrap().code == "interrupted.app_exit"));

    // Only the first (hanging) job reached the provider; the queued one never ran.
    assert_eq!(app.fake.mutation_calls().len(), 1);
    assert_eq!(app.fake.installed_version("7zip.7zip"), None);
    let running_log = app.service.get_job_log(first.id, None).await.unwrap();
    assert!(running_log.contains("job started"), "{running_log}");
    assert!(!running_log.contains("job succeeded"), "{running_log}");
    assert!(!running_log.contains("job failed"), "{running_log}");
    let queued_log = app.service.get_job_log(second.id, None).await.unwrap();
    assert!(
        queued_log.is_empty(),
        "a queued job that never ran has no log: {queued_log:?}"
    );

    // Mutations are rejected after shutdown; reads still work.
    let error = app.service.submit(install("Git.Git")).await.unwrap_err();
    assert!(matches!(error, AppError::Shutdown), "{error:?}");
    assert_eq!(error.code(), "shutdown");
    let error = app.service.retry_job(first.id).await.unwrap_err();
    assert!(matches!(error, AppError::Shutdown), "{error:?}");
    assert_eq!(app.service.get_settings(), Settings::default());

    // A second shutdown is a harmless no-op.
    app.service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_marks_unfinished_history_rows_as_interrupted_app_restart() {
    let dir = tempdir();
    let db_path = dir.path().join("jobs.sqlite3");
    let (running, queued, succeeded, failed_retryable) = {
        let history = HistoryStore::open(&db_path).unwrap();
        let running = job_record_with_state("R.App", JobState::Running);
        let queued = job_record_with_state("Q.App", JobState::Queued);
        let succeeded = job_record_with_state("S.App", JobState::Succeeded);
        let failed = job_record_with_state("F.App", JobState::Failed);
        history
            .insert_jobs(&[running.clone(), queued.clone(), succeeded.clone()])
            .unwrap();
        history.insert_job(&failed).unwrap();
        (running, queued, succeeded, failed)
    };

    let fake = Arc::new(FakeProvider::demo());
    let service = AppService::builder(dir.path())
        .with_provider(fake.clone() as Arc<dyn PackageProvider>)
        .with_refresh_debounce(Duration::from_millis(20))
        .build()
        .unwrap();
    let mut rx = service.subscribe();
    service.start().await.unwrap();

    // start() awaits recovery before returning: rows are already Interrupted(AppRestart).
    for record in [&running, &queued] {
        let stored = service.get_job(record.snapshot.id).await.unwrap();
        assert_eq!(
            stored.state,
            JobState::Interrupted {
                reason: InterruptReason::AppRestart
            }
        );
        let error = stored.error.as_ref().unwrap();
        assert_eq!(error.code, "interrupted.app_restart");
        assert!(!error.retryable);
        assert!(stored.finished_at.is_some());
        assert!(stored.revision > record.snapshot.revision);
        // Interrupted jobs are not retryable in this revision.
        let retry = service.retry_job(stored.id).await.unwrap_err();
        assert!(matches!(retry, AppError::NotRetryable(_)), "{retry:?}");
    }

    // Terminal rows are untouched.
    let stored = service.get_job(succeeded.snapshot.id).await.unwrap();
    assert_eq!(stored.state, JobState::Succeeded);
    assert_eq!(stored, succeeded.snapshot);
    let stored_failed = service.get_job(failed_retryable.snapshot.id).await.unwrap();
    assert_eq!(stored_failed.state, JobState::Failed);

    // No active jobs from the previous session were resurrected.
    assert!(service.list_jobs().is_empty());

    // Recovery does not emit JobUpdated events (there was nothing active in memory), but
    // the rewritten history rows are announced with DataChanged(History) before the
    // background health check publishes the provider status.
    let history_changed = next_event(&mut rx, TIMEOUT, |event| {
        matches!(
            event,
            AppEvent::DataChanged {
                scope: DataScope::History
            }
        )
    })
    .await;
    assert_eq!(history_changed.seq, 1);
    let envelope = next_event(
        &mut rx,
        TIMEOUT,
        |event| matches!(event, AppEvent::ProviderStatusChanged(status) if status.is_ready()),
    )
    .await;
    assert_eq!(envelope.seq, 2);

    // The failed job without error data cannot be retried either.
    let retry = service
        .retry_job(failed_retryable.snapshot.id)
        .await
        .unwrap_err();
    assert!(matches!(retry, AppError::NotRetryable(_)), "{retry:?}");

    service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn update_settings_persists_emits_and_survives_restart() {
    let dir = tempdir();
    let fake = Arc::new(FakeProvider::demo());
    let service = AppService::builder(dir.path())
        .with_provider(fake.clone() as Arc<dyn PackageProvider>)
        .build()
        .unwrap();
    let mut rx = service.subscribe();

    let mut updated = service.get_settings();
    updated.ui.theme = Theme::Dark;
    updated.history.retention_days = 30;
    let applied = service.update_settings(updated.clone()).unwrap();
    assert_eq!(applied, updated);
    assert_eq!(service.get_settings(), updated);
    assert_eq!(service.snapshot().settings, updated);

    let envelope = next_event(&mut rx, TIMEOUT, |event| {
        matches!(event, AppEvent::SettingsChanged(_))
    })
    .await;
    assert_eq!(envelope.seq, 1);
    assert_eq!(envelope.event, AppEvent::SettingsChanged(updated.clone()));

    // Invalid update: rejected, nothing emitted, memory and file unchanged.
    let file_before = std::fs::read(dir.path().join("settings.json")).unwrap();
    let mut invalid = updated.clone();
    invalid.history.max_entries = 10;
    let error = service.update_settings(invalid).unwrap_err();
    assert!(matches!(error, AppError::InvalidRequest(_)), "{error:?}");
    assert_eq!(service.get_settings(), updated);
    assert_eq!(service.snapshot().seq, 1);
    assert_eq!(
        std::fs::read(dir.path().join("settings.json")).unwrap(),
        file_before
    );

    service.shutdown().await;
    drop(service);

    // A fresh service on the same data dir loads the persisted settings.
    let reloaded = AppService::builder(dir.path())
        .with_provider(Arc::new(FakeProvider::demo()) as Arc<dyn PackageProvider>)
        .build()
        .unwrap();
    assert_eq!(reloaded.get_settings(), updated);
    assert!(reloaded.settings_load_warning().is_none());
    reloaded.shutdown().await;
}

fn make_log_old(path: &std::path::Path, days: u64) {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open log file to adjust mtime");
    let modified = std::time::SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(days * 24 * 60 * 60))
        .expect("valid old timestamp");
    file.set_modified(modified).expect("set log mtime");
}

fn write_job_log(logs: &LogStore, job_id: JobId, line: &str) {
    let handle = logs.create_job_log(&job_id).expect("create job log");
    handle.sink().line(LogStream::System, line);
}

#[tokio::test(flavor = "multi_thread")]
async fn start_prunes_old_terminal_history_and_logs_but_keeps_fresh() {
    let dir = tempdir();
    let db_path = dir.path().join("jobs.sqlite3");
    let old_failed = job_record_at(
        "Old.Failed",
        JobAction::Install,
        JobState::Failed,
        chrono::Utc::now() - chrono::Duration::days(100),
    );
    let old_succeeded = job_record_at(
        "Old.Succeeded",
        JobAction::Install,
        JobState::Succeeded,
        chrono::Utc::now() - chrono::Duration::days(100),
    );
    let fresh_failed = job_record_at(
        "Fresh.Failed",
        JobAction::Install,
        JobState::Failed,
        chrono::Utc::now() - chrono::Duration::days(1),
    );
    {
        let history = HistoryStore::open(&db_path).unwrap();
        history
            .insert_jobs(&[
                old_failed.clone(),
                old_succeeded.clone(),
                fresh_failed.clone(),
            ])
            .unwrap();
    }
    let logs = LogStore::new(dir.path().join("logs").join("jobs")).unwrap();
    for record in [&old_failed, &old_succeeded, &fresh_failed] {
        write_job_log(&logs, record.snapshot.id, "hello");
    }
    make_log_old(&logs.job_log_path(&old_failed.snapshot.id), 100);
    make_log_old(&logs.job_log_path(&old_succeeded.snapshot.id), 100);

    let service = AppService::builder(dir.path())
        .with_provider(Arc::new(FakeProvider::demo()) as Arc<dyn PackageProvider>)
        .with_refresh_debounce(Duration::from_millis(20))
        .build()
        .unwrap();
    service.start().await.unwrap();

    let page = service.list_history(HistoryQuery::default()).await.unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].id, fresh_failed.snapshot.id);
    assert!(!logs.job_log_path(&old_failed.snapshot.id).exists());
    assert!(!logs.job_log_path(&old_succeeded.snapshot.id).exists());
    assert!(logs.job_log_path(&fresh_failed.snapshot.id).exists());
    assert!(service
        .get_job_log(fresh_failed.snapshot.id, None)
        .await
        .unwrap()
        .contains("hello"));
    // Log polling for pruned job ids stays an empty-string success, never an error.
    assert_eq!(
        service
            .get_job_log(old_failed.snapshot.id, None)
            .await
            .unwrap(),
        ""
    );
    service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn update_settings_prunes_old_history_and_logs_but_never_touches_active_job() {
    let dir = tempdir();
    let old_failed = job_record_at(
        "Old.Failed",
        JobAction::Install,
        JobState::Failed,
        chrono::Utc::now() - chrono::Duration::days(10),
    );
    let fresh_failed = job_record_at(
        "Fresh.Failed",
        JobAction::Install,
        JobState::Failed,
        chrono::Utc::now() - chrono::Duration::minutes(5),
    );
    {
        let history = HistoryStore::open(dir.path().join("jobs.sqlite3")).unwrap();
        history
            .insert_jobs(&[old_failed.clone(), fresh_failed.clone()])
            .unwrap();
    }
    let logs = LogStore::new(dir.path().join("logs").join("jobs")).unwrap();
    for record in [&old_failed, &fresh_failed] {
        write_job_log(&logs, record.snapshot.id, "hello");
    }
    make_log_old(&logs.job_log_path(&old_failed.snapshot.id), 10);

    let fake = Arc::new(FakeProvider::demo());
    let service = AppService::builder(dir.path())
        .with_provider(fake.clone() as Arc<dyn PackageProvider>)
        .with_progress_interval(Duration::from_millis(10))
        .with_refresh_debounce(Duration::from_millis(20))
        .build()
        .unwrap();
    service.start().await.unwrap();
    assert_eq!(
        service
            .list_history(HistoryQuery::default())
            .await
            .unwrap()
            .total,
        2
    );

    // Start a hanging job so its job log is active while retention is tightened.
    fake.hang_next();
    let active = service.submit(install("Active.Package")).await.unwrap().job;
    wait_job_state(&service, active.id, JobState::Running).await;
    let active_log = logs.job_log_path(&active.id);
    // The worker may mark the job Running slightly before the provider's first log
    // line is flushed to disk, so wait for the active log to exist and contain it.
    let log_ready = wait_until(Duration::from_secs(10), || async {
        active_log.exists()
            && service
                .get_job_log(active.id, None)
                .await
                .map(|text| text.contains("job started"))
                .unwrap_or(false)
    })
    .await;
    assert!(
        log_ready,
        "active job log did not receive 'job started' in time"
    );
    make_log_old(&active_log, 10);
    let active_log_before = service.get_job_log(active.id, None).await.unwrap();
    assert!(active_log_before.contains("job started"));

    let mut settings = service.get_settings();
    settings.history.retention_days = 1;
    settings.history.log_retention_days = 1;
    service.update_settings(settings).unwrap();

    // The old terminal row and its log are gone immediately after update_settings.
    let page = service.list_history(HistoryQuery::default()).await.unwrap();
    let ids: Vec<JobId> = page.items.iter().map(|item| item.id).collect();
    assert!(!ids.contains(&old_failed.snapshot.id));
    assert!(ids.contains(&fresh_failed.snapshot.id));
    assert!(ids.contains(&active.id), "the active job row must survive");
    assert!(!logs.job_log_path(&old_failed.snapshot.id).exists());
    assert!(logs.job_log_path(&fresh_failed.snapshot.id).exists());

    // The active job's log is older than log_retention_days by mtime but must be kept.
    assert!(active_log.exists(), "active job log must not be pruned");
    assert!(service
        .get_job_log(active.id, None)
        .await
        .unwrap()
        .contains("job started"));
    assert_eq!(service.list_jobs().len(), 1);

    // A repeated prune is a no-op and list_history/get_job_log keep working.
    let outcome = service.prune_history_now().unwrap();
    assert_eq!(outcome.history_deleted, 0);
    assert_eq!(outcome.logs_deleted, 0);
    assert!(service
        .get_job_log(old_failed.snapshot.id, None)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        service
            .list_history(HistoryQuery::default())
            .await
            .unwrap()
            .total,
        2
    );

    tokio::time::timeout(TIMEOUT, service.shutdown())
        .await
        .expect("shutdown must not hang on a hanging provider job");
}

#[tokio::test(flavor = "multi_thread")]
async fn different_providers_run_in_parallel_while_one_provider_is_serialized() {
    let dir = tempdir();
    let fake_a = Arc::new(FakeProvider::demo());
    fake_a.set_delay(Duration::from_millis(120));
    let other_id = ProviderId::new("fake2").unwrap();
    let fake_b = Arc::new(
        FakeProvider::new(other_id.clone())
            // Same package id as on provider A, but a different package (other provider).
            .with_package(wingui_testkit::FakePackage::new(
                "7zip.7zip",
                "7-Zip (second provider)",
                "1.0",
            ))
            .with_delay(Duration::from_millis(120)),
    );
    let service = AppService::builder(dir.path())
        .with_provider(fake_a.clone() as Arc<dyn PackageProvider>)
        .with_provider(fake_b.clone() as Arc<dyn PackageProvider>)
        .with_refresh_debounce(Duration::from_millis(20))
        .build()
        .unwrap();
    service.start().await.unwrap();

    // Same package id on two providers is a different package; both are submitted.
    let job_a = service.submit(install("7zip.7zip")).await.unwrap().job;
    let job_b = service
        .submit(wingui_runtime::SubmitRequest::Install(
            wingui_core::InstallRequest::new(PackageRef::new(other_id.clone(), "7zip.7zip")),
        ))
        .await
        .unwrap()
        .job;
    assert_ne!(job_a.id, job_b.id);
    assert_ne!(job_a.provider, job_b.provider);

    // Both jobs run at the same time (a global queue would leave the second one queued).
    let both_running = wait_until(TIMEOUT, || async {
        let jobs = service.list_jobs();
        jobs.len() == 2
            && jobs
                .iter()
                .all(|job| matches!(job.state, JobState::Running | JobState::Cancelling))
    })
    .await;
    assert!(
        both_running,
        "jobs of different providers must run in parallel"
    );

    let done_a = wait_job_terminal(&service, job_a.id).await;
    let done_b = wait_job_terminal(&service, job_b.id).await;
    assert_eq!(done_a.state, JobState::Succeeded);
    assert_eq!(done_b.state, JobState::Succeeded);
    // Each provider still executes one mutation at a time.
    assert_eq!(fake_a.max_concurrent_mutations(), 1);
    assert_eq!(fake_b.max_concurrent_mutations(), 1);
    assert_eq!(
        fake_a.installed_version("7zip.7zip"),
        Some(Version::new("24.09"))
    );
    assert_eq!(
        fake_b.installed_version("7zip.7zip"),
        Some(Version::new("1.0"))
    );
    // Each provider recorded exactly one mutation in its own call log.
    assert_eq!(fake_a.mutation_calls().len(), 1);
    assert_eq!(fake_b.mutation_calls().len(), 1);

    service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn duplicate_provider_registration_is_rejected() {
    let dir = tempdir();
    let first = Arc::new(FakeProvider::demo());
    let second = Arc::new(FakeProvider::demo());
    let result = AppService::builder(dir.path())
        .with_provider(first as Arc<dyn PackageProvider>)
        .with_provider(second as Arc<dyn PackageProvider>)
        .build();
    match result {
        Ok(_) => panic!("duplicate provider id must be rejected"),
        Err(error) => {
            assert!(matches!(error, AppError::Conflict(_)), "{error:?}");
            assert_eq!(error.code(), "conflict");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_after_clean_shutdown_keeps_app_exit_rows_and_fresh_workers_work() {
    let dir = tempdir();
    let fake = Arc::new(FakeProvider::demo());
    let service = AppService::builder(dir.path())
        .with_provider(fake.clone() as Arc<dyn PackageProvider>)
        .with_refresh_debounce(Duration::from_millis(20))
        .build()
        .unwrap();
    service.start().await.unwrap();
    fake.hang_next();
    let job = service.submit(install("7zip.7zip")).await.unwrap().job;
    wait_job_state(&service, job.id, JobState::Running).await;
    service.shutdown().await;
    drop(service);

    // "Restart": a new service process on the same data directory.
    let fake2 = Arc::new(FakeProvider::demo());
    let service2 = AppService::builder(dir.path())
        .with_provider(fake2.clone() as Arc<dyn PackageProvider>)
        .with_refresh_debounce(Duration::from_millis(20))
        .build()
        .unwrap();
    service2.start().await.unwrap();

    // The row was already finalized as Interrupted(AppExit) and is not rewritten to
    // AppRestart by the recovery step of the next start.
    let stored = service2.get_job(job.id).await.unwrap();
    assert_eq!(
        stored.state,
        JobState::Interrupted {
            reason: InterruptReason::AppExit
        }
    );
    assert_eq!(stored.error.as_ref().unwrap().code, "interrupted.app_exit");

    // Fresh workers on the restarted service process new jobs normally.
    let next = service2.submit(install("7zip.7zip")).await.unwrap().job;
    assert_ne!(next.id, job.id);
    let done = wait_job_terminal(&service2, next.id).await;
    assert_eq!(done.state, JobState::Succeeded);
    assert_eq!(
        done.outcome.as_ref().unwrap().installed_version,
        Some(Version::new("24.09"))
    );
    assert_eq!(fake2.mutation_calls().len(), 1);

    service2.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_or_unknown_provider_submissions_create_no_jobs() {
    let app = TestApp::start_demo().await;

    let bad_package = PackageRef::new(fake_id(), "bad\nid");
    let error = app
        .service
        .submit(wingui_runtime::SubmitRequest::Install(
            wingui_core::InstallRequest::new(bad_package),
        ))
        .await
        .unwrap_err();
    assert!(matches!(error, AppError::InvalidRequest(_)), "{error:?}");
    assert_eq!(error.code(), "invalid_request");

    let ghost = PackageRef::new(ProviderId::new("ghost").unwrap(), "Git.Git");
    let error = app
        .service
        .submit(wingui_runtime::SubmitRequest::Install(
            wingui_core::InstallRequest::new(ghost),
        ))
        .await
        .unwrap_err();
    assert!(matches!(error, AppError::ProviderNotFound(_)), "{error:?}");

    // Unknown batch / job ids for cancel.
    assert!(matches!(
        app.service.cancel_job(JobId::new_v7()).await,
        Err(AppError::JobNotFound(_))
    ));
    assert!(matches!(
        app.service
            .cancel_batch(wingui_core::BatchId::new_v7())
            .await,
        Err(AppError::BatchNotFound(_))
    ));

    assert!(app.service.list_jobs().is_empty());
    assert!(app.service.list_batches().is_empty());
    assert_eq!(
        app.service
            .list_history(HistoryQuery::default())
            .await
            .unwrap()
            .total,
        0
    );
    assert!(app.fake.mutation_calls().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_idle_returns_immediately_when_idle_and_after_jobs_finish() {
    let app = TestApp::start_demo().await;
    tokio::time::timeout(Duration::from_millis(200), app.service.wait_idle())
        .await
        .expect("idle service must return immediately");

    app.fake.set_delay(Duration::from_millis(25));
    let a = app.service.submit(install("7zip.7zip")).await.unwrap().job;
    let b = app
        .service
        .submit(install("Notepad++.Notepad++"))
        .await
        .unwrap()
        .job;
    tokio::time::timeout(TIMEOUT, app.service.wait_idle())
        .await
        .expect("wait_idle must resolve when jobs finish");
    assert!(app.service.list_jobs().is_empty());
    assert_eq!(
        app.service.get_job(a.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(
        app.service.get_job(b.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(app.fake.max_concurrent_mutations(), 1);

    // Unknown job ids stay typed errors.
    let unknown = JobId::new_v7();
    assert!(matches!(
        app.service.get_job(unknown).await,
        Err(AppError::JobNotFound(_))
    ));
    assert!(matches!(
        app.service.get_batch(wingui_core::BatchId::new_v7()),
        Err(AppError::BatchNotFound(_))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_during_slow_upgrade_all_submit_creates_no_jobs_or_history_rows() {
    let app = TestApp::start_demo().await;
    // `submit(UpgradeAll)` awaits a fresh provider.upgrades() list before creating rows.
    app.fake.set_read_delay(Duration::from_millis(250));
    let service = app.service.clone();
    let submit = tokio::spawn(async move { service.submit(common::upgrade_all()).await });
    tokio::time::sleep(Duration::from_millis(50)).await;

    tokio::time::timeout(TIMEOUT, app.service.shutdown())
        .await
        .expect("shutdown must not wait for an in-flight UpgradeAll submission");

    let result = tokio::time::timeout(TIMEOUT, submit)
        .await
        .expect("the in-flight submit task must finish")
        .expect("submit task must not panic");
    assert!(matches!(result, Err(AppError::Shutdown)), "{result:?}");
    assert!(app.service.list_jobs().is_empty());
    assert!(app.service.list_batches().is_empty());
    assert_eq!(
        app.service
            .list_history(HistoryQuery::default())
            .await
            .unwrap()
            .total,
        0
    );
    assert!(app.fake.mutation_calls().is_empty());
}
