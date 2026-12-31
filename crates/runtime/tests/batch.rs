//! `UpgradeAll` batches: creation from candidates, sequential execution, failure
//! isolation, batch snapshots, cancellation, target filtering, dedupe/conflict rules.

mod common;

use std::time::Duration;

use common::{
    drain_events, fake_id, package, uninstall, upgrade, upgrade_all, upgrade_all_targets,
    wait_job_state, wait_job_terminal, TestApp, TIMEOUT,
};
use helper_proto::{InstallMode as WireInstallMode, Scope as WireScope};
use wingui_core::{
    BatchId, InstallMode, InstallScope, PackageRef, ProviderError, ProviderId, Version,
};
use wingui_runtime::{
    AppError, AppEvent, BatchKind, BatchSnapshot, BatchState, EventEnvelope, ExecutionLane,
    HistoryQuery, JobAction, JobState, SubmitRequest,
};
use wingui_testkit::{FakeCall, FakeProvider};

/// Re-registers the demo Firefox installation without a known scope so that `UpgradeAll`
/// computes `InstallScope::Any` for it and keeps the job on the local FakeProvider lane.
/// (Machine-scope upgrades are routed to the elevated helper and are covered by
/// `tests/elevated`.)
fn make_firefox_scope_unknown(app: &TestApp) {
    app.fake.mark_not_installed("Mozilla.Firefox");
    app.fake.mark_installed("Mozilla.Firefox", "133.0");
}

fn batch_events(events: &[EventEnvelope], batch_id: BatchId) -> Vec<BatchSnapshot> {
    events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            AppEvent::BatchUpdated(snapshot) if snapshot.id == batch_id => Some(snapshot.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn upgrade_all_creates_batch_from_candidates_and_runs_sequentially() {
    let app = TestApp::start_demo().await;
    make_firefox_scope_unknown(&app);
    app.fake.set_delay(Duration::from_millis(15));
    let mut rx = app.service.subscribe();

    let result = app.service.submit(upgrade_all()).await.unwrap();
    assert!(!result.deduplicated);
    let batch = result.batch.clone().expect("UpgradeAll returns a batch");
    assert_eq!(batch.kind, BatchKind::UpgradeAll);
    assert_eq!(batch.provider, fake_id());
    assert_eq!(batch.state, BatchState::Queued);
    assert_eq!(batch.total, 2, "demo provider has Git and Firefox upgrades");
    assert_eq!(batch.done, 0);
    assert_eq!(batch.succeeded, 0);
    assert_eq!(batch.failed, 0);
    assert_eq!(batch.cancelled, 0);
    assert!(batch.finished_at.is_none());
    assert_eq!(batch.revision, 1);
    assert_eq!(batch.job_ids.len(), 2);
    assert_eq!(result.job.id, batch.job_ids[0]);
    assert_eq!(result.job.batch_id, Some(batch.id));
    assert_eq!(result.job.action, JobAction::Upgrade);

    // Both jobs belong to the batch and require an UpgradeRequest with the candidate version.
    let first = wait_job_terminal(&app.service, batch.job_ids[0]).await;
    let second = wait_job_terminal(&app.service, batch.job_ids[1]).await;
    assert_eq!(first.state, JobState::Succeeded);
    assert_eq!(second.state, JobState::Succeeded);
    assert_eq!(first.batch_id, Some(batch.id));
    assert_eq!(second.batch_id, Some(batch.id));
    assert_eq!(first.target.as_ref().unwrap().id, "Git.Git");
    assert_eq!(second.target.as_ref().unwrap().id, "Mozilla.Firefox");
    assert_eq!(
        first.outcome.as_ref().unwrap().installed_version,
        Some(Version::new("2.47.1"))
    );
    assert_eq!(
        second.outcome.as_ref().unwrap().installed_version,
        Some(Version::new("134.0"))
    );

    // Sequential FIFO execution on the provider with the candidate versions.
    assert_eq!(app.fake.max_concurrent_mutations(), 1);
    let calls = app.fake.mutation_calls();
    assert_eq!(calls.len(), 2);
    match &calls[0] {
        FakeCall::Upgrade {
            job_id,
            package,
            version,
        } => {
            assert_eq!(*job_id, batch.job_ids[0]);
            assert_eq!(package.id, "Git.Git");
            assert_eq!(version.as_ref().map(|v| v.as_str()), Some("2.47.1"));
        }
        other => panic!("unexpected call: {other:?}"),
    }
    match &calls[1] {
        FakeCall::Upgrade {
            job_id,
            package,
            version,
        } => {
            assert_eq!(*job_id, batch.job_ids[1]);
            assert_eq!(package.id, "Mozilla.Firefox");
            assert_eq!(version.as_ref().map(|v| v.as_str()), Some("134.0"));
        }
        other => panic!("unexpected call: {other:?}"),
    }

    // Final batch snapshot.
    let final_batch = app.service.get_batch(batch.id).unwrap();
    assert_eq!(final_batch.state, BatchState::Completed);
    assert_eq!(final_batch.total, 2);
    assert_eq!(final_batch.done, 2);
    assert_eq!(final_batch.succeeded, 2);
    assert_eq!(final_batch.failed, 0);
    assert_eq!(final_batch.cancelled, 0);
    assert!(final_batch.finished_at.is_some());
    assert!(final_batch.revision > batch.revision);
    assert_eq!(app.service.list_batches(), vec![final_batch.clone()]);

    // The emitted BatchUpdated stream is monotonic in revision and ends with the final snapshot.
    let events = drain_events(&mut rx);
    let snapshots = batch_events(&events, batch.id);
    assert!(snapshots.len() >= 3, "queued/running/completed at minimum");
    for pair in snapshots.windows(2) {
        assert!(pair[1].revision > pair[0].revision);
    }
    assert_eq!(snapshots.last().unwrap(), &final_batch);
    assert_eq!(snapshots.first().unwrap().state, BatchState::Queued);

    // Both packages are now up to date.
    assert_eq!(
        app.fake.installed_version("Git.Git"),
        Some(Version::new("2.47.1"))
    );
    assert_eq!(
        app.fake.installed_version("Mozilla.Firefox"),
        Some(Version::new("134.0"))
    );
    let upgrades = app.service.upgrades(true).await.unwrap();
    assert!(upgrades.is_empty(), "no upgrades left: {upgrades:?}");

    // History carries the batch id on both jobs.
    let history = app
        .service
        .list_history(HistoryQuery {
            batch_id: Some(batch.id),
            ..HistoryQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(history.total, 2);
    assert!(history.items.iter().all(
        |snapshot| snapshot.batch_id == Some(batch.id) && snapshot.state == JobState::Succeeded
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn upgrade_all_continues_after_a_failure_and_reports_errors() {
    let app = TestApp::start_demo().await;
    make_firefox_scope_unknown(&app);
    app.fake.mark_installed("7zip.7zip", "24.08");
    // Three candidates now: Git, Firefox, 7zip. The first mutation fails with a retryable error.
    app.fake.fail_next(ProviderError::Download {
        message: "connection reset".into(),
        url: None,
        hresult: None,
    });

    let result = app.service.submit(upgrade_all()).await.unwrap();
    let batch = result.batch.unwrap();
    assert_eq!(batch.total, 3);

    let mut states = Vec::new();
    for job_id in &batch.job_ids {
        states.push(wait_job_terminal(&app.service, *job_id).await);
    }
    assert_eq!(states[0].state, JobState::Failed);
    assert_eq!(states[0].error.as_ref().unwrap().code, "download_failed");
    assert!(states[0].error.as_ref().unwrap().retryable);
    assert_eq!(states[1].state, JobState::Succeeded);
    assert_eq!(states[2].state, JobState::Succeeded);
    assert_eq!(
        app.fake.installed_version("7zip.7zip"),
        Some(Version::new("24.09"))
    );
    assert_eq!(
        app.fake.installed_version("Git.Git"),
        Some(Version::new("2.46.0")),
        "the failed job must not have changed installed state"
    );

    let final_batch = app.service.get_batch(batch.id).unwrap();
    assert_eq!(final_batch.state, BatchState::CompletedWithErrors);
    assert_eq!(final_batch.total, 3);
    assert_eq!(final_batch.done, 3);
    assert_eq!(final_batch.succeeded, 2);
    assert_eq!(final_batch.failed, 1);
    assert_eq!(final_batch.cancelled, 0);
    assert!(final_batch.finished_at.is_some());

    // The failed job is retryable and creates a new standalone job.
    let retried = app.service.retry_job(states[0].id).await.unwrap();
    assert!(!retried.deduplicated);
    assert_ne!(retried.job.id, states[0].id);
    assert!(retried.job.batch_id.is_none());
    let retried_done = wait_job_terminal(&app.service, retried.job.id).await;
    assert_eq!(retried_done.state, JobState::Succeeded);
    assert_eq!(
        app.fake.installed_version("Git.Git"),
        Some(Version::new("2.47.1"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_batch_cancels_queued_jobs_and_the_running_job() {
    let app = TestApp::start_demo().await;
    app.fake.mark_installed("7zip.7zip", "24.08");
    app.fake.set_delay(Duration::from_millis(150));

    let result = app.service.submit(upgrade_all()).await.unwrap();
    let batch = result.batch.unwrap();
    assert_eq!(batch.total, 3);

    // Wait until the first job actually runs (the worker then sleeps 150 ms in the fake).
    wait_job_state(&app.service, batch.job_ids[0], JobState::Running).await;

    let after_cancel = app.service.cancel_batch(batch.id).await.unwrap();
    assert_eq!(
        after_cancel.state,
        BatchState::Running,
        "the running job is still cancelling"
    );
    assert_eq!(
        after_cancel.cancelled, 2,
        "queued jobs are cancelled immediately"
    );
    assert_eq!(after_cancel.done, 2);
    assert_eq!(after_cancel.succeeded, 0);
    assert_eq!(after_cancel.failed, 0);
    assert!(after_cancel.revision > batch.revision);
    assert!(after_cancel.finished_at.is_none());

    // The first job moves Running -> Cancelling -> Cancelled; queued ones are already Cancelled.
    let mut finals = Vec::new();
    for job_id in &batch.job_ids {
        let done = wait_job_terminal(&app.service, *job_id).await;
        assert_eq!(
            done.state,
            JobState::Cancelled,
            "job {job_id} should be cancelled"
        );
        finals.push(done);
    }

    let final_batch = app.service.get_batch(batch.id).unwrap();
    assert_eq!(final_batch.state, BatchState::Cancelled);
    assert_eq!(final_batch.total, 3);
    assert_eq!(final_batch.done, 3);
    assert_eq!(final_batch.cancelled, 3);
    assert_eq!(final_batch.succeeded, 0);
    assert_eq!(final_batch.failed, 0);
    assert!(final_batch.finished_at.is_some());

    // Only the first job ever reached the provider; nothing was installed/upgraded.
    assert_eq!(app.fake.mutation_calls().len(), 1);
    assert_eq!(app.fake.mutation_calls()[0].package_id(), Some("Git.Git"));
    assert_eq!(
        app.fake.installed_version("Git.Git"),
        Some(Version::new("2.46.0"))
    );
    assert_eq!(
        app.fake.installed_version("7zip.7zip"),
        Some(Version::new("24.08"))
    );

    // Cancelling a finished batch is an idempotent no-op; unknown batches are an error.
    let again = app.service.cancel_batch(batch.id).await.unwrap();
    assert_eq!(again, final_batch);
    assert!(matches!(
        app.service.cancel_batch(BatchId::new_v7()).await,
        Err(AppError::BatchNotFound(_))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn upgrade_all_targets_filter_selects_candidates_and_skips_non_upgradable() {
    let app = TestApp::start_demo().await;
    make_firefox_scope_unknown(&app);

    // Firefox is upgradable; Visual Studio Code is installed at its latest version;
    // 7zip is not installed (no candidate). Only Firefox must be upgraded.
    let request =
        upgrade_all_targets(&["Microsoft.VisualStudioCode", "7zip.7zip", "Mozilla.Firefox"]);
    let result = app.service.submit(request).await.unwrap();
    let batch = result.batch.unwrap();
    assert_eq!(batch.total, 1);
    assert_eq!(batch.job_ids.len(), 1);
    assert_eq!(result.job.target.as_ref().unwrap().id, "Mozilla.Firefox");

    let done = wait_job_terminal(&app.service, batch.job_ids[0]).await;
    assert_eq!(done.state, JobState::Succeeded);
    assert_eq!(
        done.outcome.as_ref().unwrap().installed_version,
        Some(Version::new("134.0"))
    );
    let calls = app.fake.mutation_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].package_id(), Some("Mozilla.Firefox"));
    assert_eq!(
        app.fake.installed_version("Git.Git"),
        Some(Version::new("2.46.0")),
        "Git was not a target and must stay untouched"
    );

    // Targets with no candidate at all produce NoUpgrades and no job/batch/history row.
    let history_before = app
        .service
        .list_history(HistoryQuery::default())
        .await
        .unwrap()
        .total;
    let err = app
        .service
        .submit(upgrade_all_targets(&[
            "Microsoft.VisualStudioCode",
            "7zip.7zip",
        ]))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NoUpgrades(_)), "{err:?}");
    assert_eq!(err.code(), "no_upgrades");
    assert_eq!(
        app.service
            .list_history(HistoryQuery::default())
            .await
            .unwrap()
            .total,
        history_before
    );
    assert!(app.service.list_jobs().is_empty());
    assert_eq!(
        app.service.list_batches(),
        vec![app.service.get_batch(batch.id).unwrap()]
    );

    // A target owned by another provider is an invalid request.
    let foreign = PackageRef::new(ProviderId::new("other").unwrap(), "Mozilla.Firefox");
    let err = app
        .service
        .submit(SubmitRequest::UpgradeAll {
            provider: fake_id(),
            targets: Some(vec![foreign]),
        })
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::InvalidRequest(_)), "{err:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn upgrade_all_without_candidates_or_with_failing_upgrades_call_creates_nothing() {
    // Fresh install of the demo provider where everything is already up to date.
    let app = TestApp::start_demo().await;
    for id in ["Git.Git", "Mozilla.Firefox"] {
        let job = app.service.submit(upgrade(id)).await.unwrap().job;
        wait_job_terminal(&app.service, job.id).await;
    }
    app.fake.clear_calls();
    let err = app.service.submit(upgrade_all()).await.unwrap_err();
    assert!(matches!(err, AppError::NoUpgrades(_)), "{err:?}");
    assert!(app.service.list_jobs().is_empty());
    assert!(app.service.list_batches().is_empty());
    assert_eq!(app.fake.mutation_calls().len(), 0);

    // Provider failing to list upgrades: the error is returned and nothing is created.
    let dir = wingui_testkit::tempdir();
    let fake = std::sync::Arc::new(FakeProvider::demo());
    let service = wingui_runtime::AppService::builder(dir.path())
        .with_provider(fake.clone())
        .with_refresh_debounce(Duration::from_millis(20))
        .build()
        .unwrap();
    fake.set_upgrades_failure(Some(ProviderError::unavailable("source index locked")));
    let err = service.submit(upgrade_all()).await.unwrap_err();
    assert!(
        matches!(err, AppError::Provider(ProviderError::Unavailable { .. })),
        "{err:?}"
    );
    assert_eq!(err.code(), "unavailable");
    assert!(service.list_jobs().is_empty());
    assert!(service.list_batches().is_empty());
    assert_eq!(
        service
            .list_history(HistoryQuery::default())
            .await
            .unwrap()
            .total,
        0
    );
    service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn upgrade_all_dedupes_already_active_upgrades_and_rejects_conflicts() {
    let app = TestApp::start_demo().await;
    make_firefox_scope_unknown(&app);

    // An active single Upgrade for Git.Git (hangs until cancelled).
    app.fake.hang_next();
    let active_git = app.service.submit(upgrade("Git.Git")).await.unwrap().job;
    wait_job_state(&app.service, active_git.id, JobState::Running).await;

    // UpgradeAll skips the already-active Git upgrade and creates a batch for Firefox only.
    let result = app.service.submit(upgrade_all()).await.unwrap();
    assert!(!result.deduplicated, "a new batch with Firefox is created");
    let batch = result.batch.clone().unwrap();
    assert_eq!(batch.total, 1);
    assert_eq!(result.job.target.as_ref().unwrap().id, "Mozilla.Firefox");

    // Submitting UpgradeAll again while both upgrades are active is fully deduplicated:
    // no new batch is created and the first already-active job (Git) is returned.
    let duplicate = app.service.submit(upgrade_all()).await.unwrap();
    assert!(duplicate.deduplicated);
    assert_eq!(duplicate.job.id, active_git.id);
    assert!(duplicate.batch.is_none());
    assert_eq!(app.service.list_batches().len(), 1);

    // The Firefox batch job is queued behind the hanging Git upgrade.
    let firefox_job = batch.job_ids[0];
    assert_eq!(
        app.service.get_job(firefox_job).await.unwrap().state,
        JobState::Queued
    );

    // Cancel the hanging Git job; then the queued Firefox job runs and succeeds.
    app.service.cancel_job(active_git.id).await.unwrap();
    let cancelled = wait_job_terminal(&app.service, active_git.id).await;
    assert_eq!(cancelled.state, JobState::Cancelled);
    let firefox_done = wait_job_terminal(&app.service, firefox_job).await;
    assert_eq!(firefox_done.state, JobState::Succeeded);
    assert_eq!(
        app.service.get_batch(batch.id).unwrap().state,
        BatchState::Completed
    );

    // Conflict: an active uninstall on a candidate package aborts the whole UpgradeAll.
    // After both upgrades above, 7zip (installed at 24.08) is the only remaining candidate.
    app.fake.mark_installed("7zip.7zip", "24.08");
    app.fake.hang_next();
    let blocking = app
        .service
        .submit(uninstall("7zip.7zip"))
        .await
        .unwrap()
        .job;
    wait_job_state(&app.service, blocking.id, JobState::Running).await;
    let batches_before = app.service.list_batches().len();
    let err = app.service.submit(upgrade_all()).await.unwrap_err();
    assert!(matches!(err, AppError::Conflict(_)), "{err:?}");
    assert_eq!(app.service.list_batches().len(), batches_before);
    // Nothing from the rejected batch was queued: only the blocking uninstall is active.
    let active = app.service.list_jobs();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, blocking.id);

    app.service.cancel_job(blocking.id).await.unwrap();
    let cancelled = wait_job_terminal(&app.service, blocking.id).await;
    assert_eq!(cancelled.state, JobState::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn upgrade_all_uses_candidate_scope_and_current_install_settings() {
    let app = TestApp::start_demo().await;
    // Demo state: Git is installed per-user (User), Firefox machine-wide (Machine);
    // 7zip is marked installed without a known scope (Unknown).
    app.fake.mark_installed("7zip.7zip", "24.08");

    // Default settings: mode Default, agreements not accepted, dependencies installed;
    // the scope always comes from the candidate.
    let result = app
        .service
        .submit(upgrade_all_targets(&["Git.Git"]))
        .await
        .unwrap();
    let batch = result.batch.unwrap();
    let done = wait_job_terminal(&app.service, batch.job_ids[0]).await;
    assert_eq!(done.state, JobState::Succeeded);

    let requests = app.fake.upgrade_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].package, package("Git.Git"));
    assert_eq!(requests[0].version, Some(Version::new("2.47.1")));
    assert_eq!(requests[0].scope, InstallScope::User);
    assert_eq!(requests[0].mode, InstallMode::Default);
    assert!(!requests[0].accept_package_agreements);
    assert!(!requests[0].skip_dependencies);

    // Settings updated after the queue was built apply to the next batch. `default_scope`
    // in settings must not override the candidate scope.
    let mut settings = app.service.get_settings();
    settings.install.default_scope = InstallScope::Machine;
    settings.install.default_mode = InstallMode::Silent;
    settings.install.accept_package_agreements = true;
    settings.install.skip_dependencies = true;
    app.service.update_settings(settings).unwrap();

    let result = app.service.submit(upgrade_all()).await.unwrap();
    let batch = result.batch.unwrap();
    assert_eq!(
        batch.total, 2,
        "Firefox (Machine) and 7zip (Unknown) remain"
    );
    for job_id in &batch.job_ids {
        let done = wait_job_terminal(&app.service, *job_id).await;
        assert_eq!(done.state, JobState::Succeeded);
    }

    // The machine-scope Firefox candidate is routed to the elevated helper (through the
    // fake transport), not to the local provider; 7zip (Unknown -> Any) stays local.
    let firefox_job = batch.job_ids[0];
    assert_eq!(
        app.service.get_job(firefox_job).await.unwrap().execution,
        ExecutionLane::Elevated
    );
    assert_eq!(
        app.service
            .get_job(batch.job_ids[1])
            .await
            .unwrap()
            .execution,
        ExecutionLane::Local
    );
    let helper_requests = app.helper.requests();
    assert_eq!(helper_requests.len(), 1, "only Firefox goes to the helper");
    let (action, helper_job_id, spec) = &helper_requests[0];
    assert_eq!(action, "upgrade");
    assert_eq!(*helper_job_id, firefox_job.as_uuid());
    assert_eq!(spec.provider, "fake");
    assert_eq!(spec.id, "Mozilla.Firefox");
    assert_eq!(spec.source, None);
    assert_eq!(spec.version.as_deref(), Some("134.0"));
    assert_eq!(spec.scope, WireScope::Machine);
    assert_eq!(spec.mode, WireInstallMode::Silent);
    assert_eq!(spec.install_location, None);
    assert!(spec.accept_package_agreements);
    assert!(spec.skip_dependencies);

    let requests = app.fake.upgrade_requests();
    assert_eq!(requests.len(), 2, "Git (User) and 7zip (Any) stayed local");
    assert!(requests
        .iter()
        .all(|request| request.package.id != "Mozilla.Firefox"));
    let sevenzip = requests
        .iter()
        .find(|request| request.package.id == "7zip.7zip")
        .expect("7zip upgrade request");
    assert_eq!(
        sevenzip.scope,
        InstallScope::Any,
        "Unknown scope falls back to Any"
    );
    assert_eq!(sevenzip.version, Some(Version::new("24.09")));
    assert_eq!(sevenzip.mode, InstallMode::Silent);
    assert!(sevenzip.accept_package_agreements);
    assert!(sevenzip.skip_dependencies);

    // Settings are read again on the next submit, including for `UpgradeAll` with targets.
    let mut settings = app.service.get_settings();
    settings.install.default_mode = InstallMode::Interactive;
    settings.install.accept_package_agreements = false;
    settings.install.skip_dependencies = false;
    app.service.update_settings(settings).unwrap();
    app.fake.mark_installed("Git.Git", "2.46.0");
    let result = app
        .service
        .submit(upgrade_all_targets(&["Git.Git"]))
        .await
        .unwrap();
    let done = wait_job_terminal(&app.service, result.batch.unwrap().job_ids[0]).await;
    assert_eq!(done.state, JobState::Succeeded);
    let requests = app.fake.upgrade_requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2].package, package("Git.Git"));
    assert_eq!(requests[2].scope, InstallScope::User);
    assert_eq!(requests[2].mode, InstallMode::Interactive);
    assert!(!requests[2].accept_package_agreements);
    assert!(!requests[2].skip_dependencies);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_one_job_of_a_batch_does_not_hang_and_updates_batch_state() {
    let app = TestApp::start_demo().await;
    app.fake.set_delay(Duration::from_millis(80));
    let result = app.service.submit(upgrade_all()).await.unwrap();
    let batch = result.batch.unwrap();
    assert_eq!(batch.total, 2);

    // Cancel the queued second job while the first one is running.
    wait_job_state(&app.service, batch.job_ids[0], JobState::Running).await;
    let cancelled = app.service.cancel_job(batch.job_ids[1]).await.unwrap();
    assert_eq!(cancelled.state, JobState::Cancelled);
    let mid = app.service.get_batch(batch.id).unwrap();
    assert_eq!(mid.state, BatchState::Running);
    assert_eq!(mid.cancelled, 1);
    assert_eq!(mid.done, 1);

    let first = tokio::time::timeout(TIMEOUT, wait_job_terminal(&app.service, batch.job_ids[0]))
        .await
        .expect("the batch must not hang after cancelling a single job");
    assert_eq!(first.state, JobState::Succeeded);

    let final_batch = app.service.get_batch(batch.id).unwrap();
    assert_eq!(
        final_batch.state,
        BatchState::Cancelled,
        "one job cancelled and none failed"
    );
    assert_eq!(final_batch.total, 2);
    assert_eq!(final_batch.done, 2);
    assert_eq!(final_batch.succeeded, 1);
    assert_eq!(final_batch.cancelled, 1);
    assert_eq!(final_batch.failed, 0);
    assert!(final_batch.finished_at.is_some());

    // Only the first job reached the provider; the cancelled queued job never started.
    assert_eq!(app.fake.mutation_calls().len(), 1);
    assert_eq!(
        app.fake.installed_version("Git.Git"),
        Some(Version::new("2.47.1"))
    );
    assert_eq!(
        app.fake.installed_version("Mozilla.Firefox"),
        Some(Version::new("133.0"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_the_running_batch_job_lets_the_next_job_finish() {
    let app = TestApp::start_demo().await;
    make_firefox_scope_unknown(&app);
    app.fake.hang_next(); // the first upgrade (Git) hangs until cancelled
    let result = app.service.submit(upgrade_all()).await.unwrap();
    let batch = result.batch.unwrap();
    wait_job_state(&app.service, batch.job_ids[0], JobState::Running).await;

    let cancelling = app.service.cancel_job(batch.job_ids[0]).await.unwrap();
    assert_eq!(cancelling.state, JobState::Cancelling);

    let first = tokio::time::timeout(TIMEOUT, wait_job_terminal(&app.service, batch.job_ids[0]))
        .await
        .expect("cancelling the running job must not hang");
    assert_eq!(first.state, JobState::Cancelled);
    let second = tokio::time::timeout(TIMEOUT, wait_job_terminal(&app.service, batch.job_ids[1]))
        .await
        .expect("the next batch job must still run");
    assert_eq!(second.state, JobState::Succeeded);
    assert_eq!(
        app.fake.installed_version("Mozilla.Firefox"),
        Some(Version::new("134.0"))
    );

    let final_batch = app.service.get_batch(batch.id).unwrap();
    assert_eq!(final_batch.state, BatchState::Cancelled);
    assert_eq!(final_batch.total, 2);
    assert_eq!(final_batch.done, 2);
    assert_eq!(final_batch.succeeded, 1);
    assert_eq!(final_batch.cancelled, 1);
    assert_eq!(final_batch.failed, 0);
    assert!(final_batch.finished_at.is_some());
    assert_eq!(
        app.fake.installed_version("Git.Git"),
        Some(Version::new("2.46.0")),
        "the cancelled job must not have upgraded Git"
    );
}
