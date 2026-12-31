//! Queue behaviour with the fake provider: FIFO/serialization, dedupe, conflicts,
//! cancellation, errors, retry, cancel-then-success, progress coalescing and job logs.

mod common;

use std::time::Duration;

use common::{
    collect_until, install, next_event, package, uninstall, upgrade, wait_job_state,
    wait_job_terminal, TestApp, TIMEOUT,
};
use wingui_core::ProviderError;
use wingui_core::{InstallRequest, JobId, Version};
use wingui_runtime::{
    AppError, AppEvent, HistoryQuery, JobAction, JobSnapshot, JobState, JobStateFilter,
    SubmitRequest,
};
use wingui_testkit::{FakeCall, FakeStep};

#[tokio::test(flavor = "multi_thread")]
async fn two_installs_run_fifo_and_never_in_parallel() {
    let app = TestApp::start_demo().await;
    app.fake.set_delay(Duration::from_millis(30));

    let first = app.service.submit(install("Git.Git")).await.unwrap();
    assert!(!first.deduplicated);
    assert_eq!(first.job.state, JobState::Queued);
    assert_eq!(first.job.action, JobAction::Install);
    assert_eq!(first.job.title, "Install Git.Git");
    assert_eq!(first.job.target.as_ref().unwrap().id, "Git.Git");
    assert!(first.batch.is_none());

    let second = app.service.submit(install("7zip.7zip")).await.unwrap();
    assert_ne!(second.job.id, first.job.id);

    let first_done = wait_job_terminal(&app.service, first.job.id).await;
    let second_done = wait_job_terminal(&app.service, second.job.id).await;

    assert_eq!(first_done.state, JobState::Succeeded);
    assert_eq!(second_done.state, JobState::Succeeded);
    assert_eq!(
        first_done.outcome.as_ref().unwrap().installed_version,
        Some(Version::new("2.47.1"))
    );
    assert_eq!(
        second_done.outcome.as_ref().unwrap().installed_version,
        Some(Version::new("24.09"))
    );
    assert!(first_done.started_at.is_some());
    assert!(first_done.finished_at.is_some());
    assert!(first_done.finished_at >= first_done.started_at);

    // One mutation at a time on the provider, in submission order.
    assert_eq!(app.fake.max_concurrent_mutations(), 1);
    let calls = app.fake.mutation_calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].package_id(), Some("Git.Git"));
    assert_eq!(calls[1].package_id(), Some("7zip.7zip"));
    assert!(matches!(
        &calls[0],
        FakeCall::Install { job_id, .. } if *job_id == first.job.id
    ));

    // State changes are reflected by the fake.
    assert_eq!(
        app.fake.installed_version("Git.Git"),
        Some(Version::new("2.47.1"))
    );
    assert_eq!(
        app.fake.installed_version("7zip.7zip"),
        Some(Version::new("24.09"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn list_jobs_tracks_active_jobs_in_submission_order() {
    let app = TestApp::start_demo().await;
    app.fake.set_delay(Duration::from_millis(30));
    let first = app.service.submit(install("Git.Git")).await.unwrap().job;
    let second = app.service.submit(install("7zip.7zip")).await.unwrap().job;

    let active = app.service.list_jobs();
    let ids: Vec<JobId> = active.iter().map(|job| job.id).collect();
    assert!(ids.contains(&first.id));
    assert!(ids.contains(&second.id));
    let pos_first = ids.iter().position(|id| *id == first.id).unwrap();
    let pos_second = ids.iter().position(|id| *id == second.id).unwrap();
    assert!(
        pos_first < pos_second,
        "list_jobs must follow submission order"
    );

    wait_job_terminal(&app.service, first.id).await;
    wait_job_terminal(&app.service, second.id).await;
    assert!(app.service.list_jobs().is_empty());

    // Finished jobs are still available by id and in history.
    let stored = app.service.get_job(first.id).await.unwrap();
    assert_eq!(stored.state, JobState::Succeeded);
    let page = app
        .service
        .list_history(HistoryQuery::default())
        .await
        .unwrap();
    assert_eq!(page.total, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn duplicate_active_job_is_deduplicated() {
    let app = TestApp::start_demo().await;
    app.fake.delay_next(Duration::from_millis(80));

    let first = app.service.submit(install("Git.Git")).await.unwrap();
    assert!(!first.deduplicated);

    let second = app.service.submit(install("Git.Git")).await.unwrap();
    assert!(second.deduplicated);
    assert_eq!(second.job.id, first.job.id);
    assert!(second.batch.is_none());

    // Deduplication ignores version/scope/other install options: same action + package.
    let mut pinned = InstallRequest::new(package("Git.Git"));
    pinned.version = Some(Version::new("2.45.0"));
    pinned.scope = wingui_core::InstallScope::User;
    let third = app
        .service
        .submit(SubmitRequest::Install(pinned))
        .await
        .unwrap();
    assert!(third.deduplicated);
    assert_eq!(third.job.id, first.job.id);

    let done = wait_job_terminal(&app.service, first.job.id).await;
    assert_eq!(done.state, JobState::Succeeded);
    // The pinned request was never executed: only the original install reached the provider.
    let calls = app.fake.mutation_calls();
    assert_eq!(calls.len(), 1);
    match &calls[0] {
        FakeCall::Install { version, .. } => assert!(version.is_none()),
        other => panic!("unexpected call: {other:?}"),
    }
    assert_eq!(
        app.fake.installed_version("Git.Git"),
        Some(Version::new("2.47.1"))
    );

    // Once finished, the same request creates a new job.
    let again = app.service.submit(install("Git.Git")).await.unwrap();
    assert!(!again.deduplicated);
    assert_ne!(again.job.id, first.job.id);
    let done_again = wait_job_terminal(&app.service, again.job.id).await;
    assert_eq!(done_again.state, JobState::Succeeded);
    assert!(done_again.outcome.as_ref().unwrap().already_satisfied);
}

#[tokio::test(flavor = "multi_thread")]
async fn conflicting_action_on_same_package_is_rejected() {
    let app = TestApp::start_demo().await;
    app.fake.delay_next(Duration::from_millis(80));

    let active = app.service.submit(install("Git.Git")).await.unwrap().job;

    let err = app.service.submit(uninstall("Git.Git")).await.unwrap_err();
    match &err {
        AppError::Conflict(message) => assert!(message.contains("Git.Git"), "{message}"),
        other => panic!("expected Conflict, got {other:?}"),
    }
    assert_eq!(err.code(), "conflict");
    assert!(!err.is_retryable());

    let err = app.service.submit(upgrade("Git.Git")).await.unwrap_err();
    assert!(matches!(err, AppError::Conflict(_)));

    // Another package is unaffected.
    let other = app.service.submit(install("7zip.7zip")).await.unwrap();
    assert!(!other.deduplicated);

    let done = wait_job_terminal(&app.service, active.id).await;
    assert_eq!(done.state, JobState::Succeeded);
    wait_job_terminal(&app.service, other.job.id).await;

    // After the install finished, uninstall is allowed.
    let removed = app.service.submit(uninstall("Git.Git")).await.unwrap();
    assert!(!removed.deduplicated);
    let removed_done = wait_job_terminal(&app.service, removed.job.id).await;
    assert_eq!(removed_done.state, JobState::Succeeded);
    assert_eq!(removed_done.action, JobAction::Uninstall);
    assert_eq!(app.fake.installed_version("Git.Git"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_queued_job_finalizes_it_without_calling_provider() {
    let app = TestApp::start_demo().await;
    app.fake.delay_next(Duration::from_millis(120));

    let first = app.service.submit(install("Git.Git")).await.unwrap().job;
    let second = app.service.submit(install("7zip.7zip")).await.unwrap().job;

    let cancelled = app.service.cancel_job(second.id).await.unwrap();
    assert_eq!(cancelled.state, JobState::Cancelled);
    assert_eq!(cancelled.error, None);
    assert!(cancelled.finished_at.is_some());
    assert!(cancelled.revision > second.revision);

    // The cancelled job left the active queue immediately.
    assert!(app
        .service
        .list_jobs()
        .iter()
        .all(|job| job.id != second.id));

    let first_done = wait_job_terminal(&app.service, first.id).await;
    assert_eq!(first_done.state, JobState::Succeeded);

    // The worker skipped the stale queue entry: the provider never saw the second install.
    let calls = app.fake.mutation_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].package_id(), Some("Git.Git"));
    assert_eq!(app.fake.installed_version("7zip.7zip"), None);

    // The cancelled job is in memory and in history.
    let stored = app.service.get_job(second.id).await.unwrap();
    assert_eq!(stored.state, JobState::Cancelled);
    let page = app
        .service
        .list_history(HistoryQuery {
            state: Some(JobStateFilter::Cancelled),
            ..HistoryQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].id, second.id);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_running_job_moves_to_cancelling_then_cancelled() {
    let app = TestApp::start_demo().await;
    app.fake.hang_next();

    let job = app.service.submit(install("7zip.7zip")).await.unwrap().job;
    let running = wait_job_state(&app.service, job.id, JobState::Running).await;
    assert!(running.started_at.is_some());

    let mut rx = app.service.subscribe();
    let cancelling = app.service.cancel_job(job.id).await.unwrap();
    assert!(
        matches!(cancelling.state, JobState::Cancelling | JobState::Cancelled),
        "unexpected state after cancel: {:?}",
        cancelling.state
    );
    if cancelling.state == JobState::Cancelling {
        // A second cancel while cancelling is a harmless no-op.
        let again = app.service.cancel_job(job.id).await.unwrap();
        assert!(matches!(
            again.state,
            JobState::Cancelling | JobState::Cancelled
        ));
    }

    let done = wait_job_terminal(&app.service, job.id).await;
    assert_eq!(done.state, JobState::Cancelled);
    assert!(done.error.is_none());
    assert!(done.outcome.is_none());
    assert!(done.finished_at.is_some());
    assert_eq!(app.fake.installed_version("7zip.7zip"), None);

    // A terminal job is returned unchanged by cancel_job (idempotent).
    let after = app.service.cancel_job(job.id).await.unwrap();
    assert_eq!(after, done);

    let events = collect_until(&mut rx, TIMEOUT, |event| {
        matches!(event, AppEvent::JobUpdated(snapshot) if snapshot.id == job.id && snapshot.is_terminal())
    })
    .await;
    assert!(events.iter().any(|envelope| matches!(
        &envelope.event,
        AppEvent::JobUpdated(snapshot) if snapshot.id == job.id && snapshot.state == JobState::Cancelling
    )) || cancelling.state == JobState::Cancelled);
    let terminal = events.last().unwrap();
    assert!(matches!(
        &terminal.event,
        AppEvent::JobUpdated(snapshot) if snapshot.state == JobState::Cancelled
    ));

    let log = app.service.get_job_log(job.id, None).await.unwrap();
    assert!(log.contains("job started"), "{log}");
    assert!(log.contains("job cancelled"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_error_becomes_failed_job_with_code_and_retryability() {
    let app = TestApp::start_demo().await;

    let retryable = ProviderError::Download {
        message: "connection reset".into(),
        url: Some("https://example.invalid/installer.exe".into()),
        hresult: Some(-2147012894),
    };
    app.fake.fail_next(retryable);
    let job = app.service.submit(install("7zip.7zip")).await.unwrap().job;
    let failed = wait_job_terminal(&app.service, job.id).await;
    assert_eq!(failed.state, JobState::Failed);
    assert!(failed.outcome.is_none());
    let error = failed.error.clone().unwrap();
    assert_eq!(error.code, "download_failed");
    assert!(error.retryable);
    assert!(error.message.contains("connection reset"));
    let details = error.details.unwrap();
    // `details` is the serialized ProviderError keyed by variant name (`download`).
    assert_eq!(details["download"]["hresult"], -2147012894);
    assert_eq!(
        details["download"]["url"],
        "https://example.invalid/installer.exe"
    );
    assert_eq!(app.fake.installed_version("7zip.7zip"), None);

    let fatal = ProviderError::InstallerFailed {
        hresult: Some(-2147024891),
        exit_code: Some(1603),
        message: "fatal error during installation".into(),
    };
    app.fake.fail_next(fatal);
    let job = app.service.submit(install("7zip.7zip")).await.unwrap().job;
    let failed = wait_job_terminal(&app.service, job.id).await;
    assert_eq!(failed.state, JobState::Failed);
    let error = failed.error.clone().unwrap();
    assert_eq!(error.code, "installer_failed");
    assert!(!error.retryable);
    assert_eq!(
        error.details.as_ref().unwrap()["installer_failed"]["exit_code"],
        1603
    );

    // History exposes the failed rows with their error data.
    let page = app
        .service
        .list_history(HistoryQuery {
            state: Some(JobStateFilter::Failed),
            ..HistoryQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.items[0].id, job.id);
    assert_eq!(
        page.items[0].error.as_ref().unwrap().code,
        "installer_failed"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_creates_new_job_from_stored_request_for_retryable_failure() {
    let app = TestApp::start_demo().await;
    app.fake.fail_next(ProviderError::timeout("install"));

    let first = app.service.submit(install("7zip.7zip")).await.unwrap().job;
    let failed = wait_job_terminal(&app.service, first.id).await;
    assert_eq!(failed.state, JobState::Failed);
    assert!(failed.error.as_ref().unwrap().retryable);
    assert_eq!(failed.error.as_ref().unwrap().code, "timeout");

    let retried = app.service.retry_job(first.id).await.unwrap();
    assert!(!retried.deduplicated);
    assert_ne!(retried.job.id, first.id);
    assert_eq!(retried.job.action, JobAction::Install);
    assert_eq!(retried.job.target, first.target);
    assert!(retried.batch.is_none());

    let done = wait_job_terminal(&app.service, retried.job.id).await;
    assert_eq!(done.state, JobState::Succeeded);
    assert_eq!(
        done.outcome.as_ref().unwrap().installed_version,
        Some(Version::new("24.09"))
    );

    // The original failed job is left untouched.
    let original = app.service.get_job(first.id).await.unwrap();
    assert_eq!(original.state, JobState::Failed);

    let calls = app.fake.mutation_calls();
    assert_eq!(calls.len(), 2);
    assert!(matches!(&calls[0], FakeCall::Install { job_id, .. } if *job_id == first.id));
    assert!(matches!(&calls[1], FakeCall::Install { job_id, .. } if *job_id == retried.job.id));
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_rejects_non_retryable_active_cancelled_and_unknown_jobs() {
    let app = TestApp::start_demo().await;

    // Non-retryable failure.
    app.fake.fail_next(ProviderError::InstallerFailed {
        hresult: None,
        exit_code: Some(1603),
        message: "fatal".into(),
    });
    let hard = app.service.submit(install("7zip.7zip")).await.unwrap().job;
    wait_job_terminal(&app.service, hard.id).await;
    let err = app.service.retry_job(hard.id).await.unwrap_err();
    assert!(matches!(err, AppError::NotRetryable(_)), "{err:?}");
    assert_eq!(err.code(), "not_retryable");

    // Active job.
    app.fake.hang_next();
    let active = app
        .service
        .submit(install("Notepad++.Notepad++"))
        .await
        .unwrap()
        .job;
    wait_job_state(&app.service, active.id, JobState::Running).await;
    let err = app.service.retry_job(active.id).await.unwrap_err();
    assert!(matches!(err, AppError::NotRetryable(_)), "{err:?}");
    app.service.cancel_job(active.id).await.unwrap();
    let cancelled = wait_job_terminal(&app.service, active.id).await;
    assert_eq!(cancelled.state, JobState::Cancelled);

    // Cancelled job is not `Failed`.
    let err = app.service.retry_job(active.id).await.unwrap_err();
    assert!(matches!(err, AppError::NotRetryable(_)), "{err:?}");

    // Unknown job.
    let err = app.service.retry_job(JobId::new_v7()).await.unwrap_err();
    assert!(matches!(err, AppError::JobNotFound(_)), "{err:?}");

    // Nothing was retried: only the two original mutations reached the provider.
    assert_eq!(app.fake.mutation_calls().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_finishing_ok_after_cancel_request_still_succeeds() {
    let app = TestApp::start_demo().await;
    // The scripted provider ignores cancellation and finishes its work.
    app.fake
        .push_script(vec![FakeStep::SleepUncancellable(Duration::from_millis(
            80,
        ))]);

    let job = app.service.submit(install("7zip.7zip")).await.unwrap().job;
    wait_job_state(&app.service, job.id, JobState::Running).await;

    let cancelling = app.service.cancel_job(job.id).await.unwrap();
    assert_eq!(cancelling.state, JobState::Cancelling);

    let done = wait_job_terminal(&app.service, job.id).await;
    assert_eq!(done.state, JobState::Succeeded);
    assert_eq!(
        done.outcome.as_ref().unwrap().installed_version,
        Some(Version::new("24.09"))
    );
    assert_eq!(
        app.fake.installed_version("7zip.7zip"),
        Some(Version::new("24.09"))
    );

    let log = app.service.get_job_log(job.id, None).await.unwrap();
    assert!(
        log.contains("cancellation was requested, but the operation completed successfully"),
        "{log}"
    );
    assert!(log.contains("job succeeded"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_jobs_and_missing_logs_are_handled() {
    let app = TestApp::start_demo().await;
    let unknown = JobId::new_v7();

    assert!(matches!(
        app.service.get_job(unknown).await,
        Err(AppError::JobNotFound(_))
    ));
    assert!(matches!(
        app.service.cancel_job(unknown).await,
        Err(AppError::JobNotFound(_))
    ));
    // Log polling of an unknown/not-yet-started job is an empty string, not an error.
    assert_eq!(app.service.get_job_log(unknown, None).await.unwrap(), "");
    assert_eq!(
        app.service.get_job_log(unknown, Some(64)).await.unwrap(),
        ""
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn job_revisions_grow_on_every_event_and_final_event_is_terminal() {
    let app = TestApp::start_demo().await;
    let mut rx = app.service.subscribe();

    let job = app.service.submit(install("Git.Git")).await.unwrap().job;
    let events = collect_until(&mut rx, TIMEOUT, |event| {
        matches!(event, AppEvent::JobUpdated(snapshot) if snapshot.id == job.id && snapshot.is_terminal())
    })
    .await;

    let snapshots: Vec<JobSnapshot> = events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            AppEvent::JobUpdated(snapshot) if snapshot.id == job.id => Some(snapshot.clone()),
            _ => None,
        })
        .collect();

    assert_eq!(snapshots.first().unwrap().state, JobState::Queued);
    assert_eq!(snapshots.first().unwrap().revision, 1);
    assert_eq!(snapshots.last().unwrap().state, JobState::Succeeded);
    assert!(snapshots
        .iter()
        .any(|snapshot| snapshot.state == JobState::Running));
    assert!(
        snapshots.len() >= 3,
        "queued, running and succeeded at minimum"
    );
    for pair in snapshots.windows(2) {
        assert!(
            pair[1].revision > pair[0].revision,
            "revision must grow: {} -> {}",
            pair[0].revision,
            pair[1].revision
        );
    }
    // The terminal event is the last event about this job.
    let last_job_event = events
        .iter()
        .rev()
        .find(|envelope| matches!(&envelope.event, AppEvent::JobUpdated(snapshot) if snapshot.id == job.id))
        .unwrap();
    assert!(matches!(
        &last_job_event.event,
        AppEvent::JobUpdated(snapshot) if snapshot.is_terminal()
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_events_are_coalesced_while_final_snapshot_keeps_latest_progress() {
    let app = TestApp::start_demo_with_progress(Duration::from_millis(70)).await;
    let mut rx = app.service.subscribe();

    // 24 raw progress events spread over ~60 ms (20 downloads with a 3 ms pause each).
    app.fake.push_progress_script(20, Duration::from_millis(3));
    let job = app.service.submit(install("Git.Git")).await.unwrap().job;

    let events = collect_until(&mut rx, TIMEOUT, |event| {
        matches!(event, AppEvent::JobUpdated(snapshot) if snapshot.id == job.id && snapshot.is_terminal())
    })
    .await;

    let snapshots: Vec<JobSnapshot> = events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            AppEvent::JobUpdated(snapshot) if snapshot.id == job.id => Some(snapshot.clone()),
            _ => None,
        })
        .collect();
    for pair in snapshots.windows(2) {
        assert!(pair[1].revision > pair[0].revision);
    }

    // Claim (Running) is one event; progress-driven Running events must be far fewer
    // than the 24 raw progress events, yet at least the first one is emitted immediately.
    let running_events = snapshots
        .iter()
        .filter(|snapshot| snapshot.state == JobState::Running)
        .count();
    let progress_events = running_events - 1; // exclude the claim transition
    assert!(
        (1..=8).contains(&progress_events),
        "expected coalesced progress events, got {progress_events}"
    );
    assert!(progress_events < 24);

    let terminal = snapshots.last().unwrap();
    assert_eq!(terminal.state, JobState::Succeeded);
    // Progress is applied to the snapshot immediately, so the terminal snapshot carries
    // the very last provider progress even when intermediate emissions were coalesced.
    // The last raw progress event is the Finalizing phase (phases reset numeric fields).
    assert_eq!(
        terminal.progress.phase,
        Some(wingui_core::Phase::Finalizing)
    );
    assert_eq!(terminal.progress.fraction, None);
    assert_eq!(terminal.progress.bytes, None);
    assert_eq!(terminal.progress.total, None);
    assert!(terminal.progress.updated_at >= terminal.created_at);
    // Progress snapshots that were emitted while running carried the download fraction.
    let saw_download_progress = snapshots.iter().any(|snapshot| {
        snapshot.state == JobState::Running
            && matches!(
                snapshot.progress.phase,
                Some(wingui_core::Phase::Downloading)
            )
            && snapshot.progress.fraction.is_some()
    });
    assert!(
        saw_download_progress,
        "at least the first progress event must be emitted immediately"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn job_log_contains_provider_lines_and_supports_tail_reads() {
    let app = TestApp::start_demo().await;
    let job = app.service.submit(install("Git.Git")).await.unwrap().job;
    wait_job_terminal(&app.service, job.id).await;

    let log = app.service.get_job_log(job.id, None).await.unwrap();
    assert!(
        log.contains("[system] job started: Install fake:Git.Git"),
        "{log}"
    );
    assert!(
        log.contains("fake: install fake:Git.Git: resolving"),
        "{log}"
    );
    assert!(
        log.contains("fake: install fake:Git.Git: download 100%"),
        "{log}"
    );
    assert!(
        log.contains("fake: install fake:Git.Git: applying"),
        "{log}"
    );
    assert!(
        log.contains("fake: install fake:Git.Git succeeded"),
        "{log}"
    );
    assert!(log.contains("job succeeded: Install fake:Git.Git"), "{log}");

    let tail = app.service.get_job_log(job.id, Some(48)).await.unwrap();
    assert!(!tail.is_empty());
    assert!(tail.len() <= 48);
    assert!(
        log.ends_with(&tail),
        "tail {tail:?} must be a suffix of the log"
    );

    // The log file lives in the configured log directory.
    let log_dir = app.dir.path().join("logs").join("jobs");
    assert!(log_dir.join(format!("{}.log", job.id)).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn next_event_helper_observes_job_events() {
    // Smoke test of the shared event helper used across the suite.
    let app = TestApp::start_demo().await;
    let mut rx = app.service.subscribe();
    let job = app.service.submit(install("Git.Git")).await.unwrap().job;
    let envelope = next_event(&mut rx, TIMEOUT, |event| {
        matches!(event, AppEvent::JobUpdated(snapshot) if snapshot.id == job.id && snapshot.state == JobState::Running)
    })
    .await;
    assert!(envelope.seq >= 1);
    wait_job_terminal(&app.service, job.id).await;
}
