//! Mapping of `ProviderError` to `JobSnapshot.error` (`JobError`): stable codes,
//! retryability, JSON details for UI actions and `retry_job` behaviour.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{install, package, wait_job_terminal, TestApp};
use wingui_core::{AgreementKind, PackageProvider, ProviderError, Version};
use wingui_runtime::{AppError, AppService, HistoryQuery, JobSnapshot, JobState};
use wingui_testkit::{tempdir, FakeProvider};

async fn fail_job_with(app: &TestApp, package_id: &str, error: ProviderError) -> JobSnapshot {
    app.fake.fail_next(error);
    let job = app.service.submit(install(package_id)).await.unwrap().job;
    let failed = wait_job_terminal(&app.service, job.id).await;
    assert_eq!(failed.state, JobState::Failed, "job {package_id} must fail");
    assert!(failed.outcome.is_none());
    assert!(failed.finished_at.is_some());
    assert!(failed.error.is_some());
    failed
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_errors_map_to_job_error_code_retryable_and_details() {
    let app = TestApp::start_demo().await;
    let pkg = package("7zip.7zip");

    // RequiresElevation: non-retryable, details carry the package for the admin-retry
    // action (the UI starts a new elevated job from `details.requires_elevation.package`).
    let failed = fail_job_with(
        &app,
        "7zip.7zip",
        ProviderError::RequiresElevation {
            package: Some(pkg.clone()),
        },
    )
    .await;
    let error = failed.error.clone().unwrap();
    assert_eq!(error.code, "requires_elevation");
    assert!(!error.retryable);
    assert!(!error.message.is_empty());
    let details = error.details.clone().unwrap();
    assert_eq!(details["requires_elevation"]["package"]["provider"], "fake");
    assert_eq!(details["requires_elevation"]["package"]["id"], "7zip.7zip");
    let log = app.service.get_job_log(failed.id, None).await.unwrap();
    assert!(
        log.contains("job failed [requires_elevation]"),
        "log must carry the error code: {log}"
    );
    // Automatic retry is rejected; the UI offers "retry as administrator" instead.
    let err = app.service.retry_job(failed.id).await.unwrap_err();
    assert!(matches!(err, AppError::NotRetryable(_)), "{err:?}");
    assert_eq!(err.code(), "not_retryable");

    // AgreementsRequired: non-retryable, details identify the agreement kind and package.
    let failed = fail_job_with(
        &app,
        "7zip.7zip",
        ProviderError::AgreementsRequired {
            kind: AgreementKind::Package,
            package: Some(pkg.clone()),
            source_id: None,
        },
    )
    .await;
    let error = failed.error.clone().unwrap();
    assert_eq!(error.code, "agreements_required");
    assert!(!error.retryable);
    let details = error.details.clone().unwrap();
    assert_eq!(details["agreements_required"]["kind"], "package");
    assert_eq!(details["agreements_required"]["package"]["id"], "7zip.7zip");
    assert!(details["agreements_required"]["source_id"].is_null());
    assert!(matches!(
        app.service.retry_job(failed.id).await,
        Err(AppError::NotRetryable(_))
    ));

    // BlockedByPolicy: non-retryable, diagnostic text preserved in details.
    let failed = fail_job_with(
        &app,
        "7zip.7zip",
        ProviderError::BlockedByPolicy {
            details: Some("policy: machine installer disabled".into()),
        },
    )
    .await;
    let error = failed.error.clone().unwrap();
    assert_eq!(error.code, "blocked_by_policy");
    assert!(!error.retryable);
    assert_eq!(
        error.details.as_ref().unwrap()["blocked_by_policy"]["details"],
        "policy: machine installer disabled"
    );
    assert!(matches!(
        app.service.retry_job(failed.id).await,
        Err(AppError::NotRetryable(_))
    ));

    // NoApplicableUpgrade: non-retryable, details carry package and provider diagnostics.
    let failed = fail_job_with(
        &app,
        "7zip.7zip",
        ProviderError::NoApplicableUpgrade {
            package: pkg.clone(),
            details: Some("NoApplicableUpgrade".into()),
        },
    )
    .await;
    let error = failed.error.clone().unwrap();
    assert_eq!(error.code, "no_applicable_upgrade");
    assert!(!error.retryable);
    let details = error.details.clone().unwrap();
    assert_eq!(
        details["no_applicable_upgrade"]["package"]["id"],
        "7zip.7zip"
    );
    assert_eq!(
        details["no_applicable_upgrade"]["details"],
        "NoApplicableUpgrade"
    );
    assert!(matches!(
        app.service.retry_job(failed.id).await,
        Err(AppError::NotRetryable(_))
    ));

    // InstallerFailed: non-retryable (ProviderError::is_retryable() == false), details
    // carry hresult and exit_code for diagnostics and the log view.
    let installer_error = ProviderError::InstallerFailed {
        hresult: Some(-2147024891),
        exit_code: Some(1603),
        message: "fatal error during installation".into(),
    };
    assert!(!installer_error.is_retryable());
    let failed = fail_job_with(&app, "7zip.7zip", installer_error).await;
    let error = failed.error.clone().unwrap();
    assert_eq!(error.code, "installer_failed");
    assert!(!error.retryable);
    let details = error.details.clone().unwrap();
    assert_eq!(details["installer_failed"]["hresult"], -2147024891i64);
    assert_eq!(details["installer_failed"]["exit_code"], 1603);
    assert_eq!(
        details["installer_failed"]["message"],
        "fatal error during installation"
    );
    assert!(error.message.contains("fatal error during installation"));
    assert!(matches!(
        app.service.retry_job(failed.id).await,
        Err(AppError::NotRetryable(_))
    ));

    // Every failure is persisted with its error data intact (history is the retry source
    // and the Activity/History screen reads `code`/`details` from it).
    let page = app
        .service
        .list_history(HistoryQuery::default().with_limit(50))
        .await
        .unwrap();
    assert_eq!(page.total, 5);
    let stored: Vec<&JobSnapshot> = page.items.iter().collect();
    for code in [
        "requires_elevation",
        "agreements_required",
        "blocked_by_policy",
        "no_applicable_upgrade",
        "installer_failed",
    ] {
        let item = stored
            .iter()
            .find(|snapshot| snapshot.error.as_ref().map(|e| e.code.as_str()) == Some(code))
            .unwrap_or_else(|| panic!("missing history row for {code}"));
        let error = item.error.as_ref().unwrap();
        assert!(!error.retryable, "{code}");
        assert!(
            error.details.as_ref().unwrap().get(code).is_some(),
            "{code}"
        );
    }

    // None of the failed installs changed the installed state and nothing was retried.
    assert_eq!(app.fake.installed_version("7zip.7zip"), None);
    assert_eq!(app.fake.mutation_calls().len(), 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_job_replays_every_transient_provider_error() {
    let app = TestApp::start_demo().await;
    let transient = [
        (
            ProviderError::Download {
                message: "connection reset".into(),
                url: Some("https://example.invalid/installer.exe".into()),
                hresult: Some(-2147012894),
            },
            "download_failed",
            "download",
        ),
        (ProviderError::timeout("install"), "timeout", "timeout"),
        (
            ProviderError::protocol("unexpected frame"),
            "protocol_error",
            "protocol",
        ),
        (
            ProviderError::Conflict {
                message: "another operation in progress".into(),
            },
            "conflict",
            "conflict",
        ),
    ];

    for (error, code, details_key) in transient {
        app.fake.mark_not_installed("7zip.7zip");
        app.fake.clear_calls();
        app.fake.fail_next(error);
        let first = app.service.submit(install("7zip.7zip")).await.unwrap().job;
        let failed = wait_job_terminal(&app.service, first.id).await;
        assert_eq!(failed.state, JobState::Failed, "{code}");
        let job_error = failed.error.clone().unwrap();
        assert_eq!(job_error.code, code);
        assert!(job_error.retryable, "{code} must be retryable");
        assert!(
            job_error
                .details
                .as_ref()
                .unwrap()
                .get(details_key)
                .is_some(),
            "details for {code}: {:?}",
            job_error.details
        );

        let retried = app.service.retry_job(first.id).await.unwrap();
        assert!(!retried.deduplicated, "{code}");
        assert_ne!(retried.job.id, first.id, "{code}");
        assert_eq!(retried.job.action, wingui_runtime::JobAction::Install);
        assert_eq!(retried.job.target, first.target);
        assert!(retried.batch.is_none());
        let done = wait_job_terminal(&app.service, retried.job.id).await;
        assert_eq!(done.state, JobState::Succeeded, "retry after {code}");
        assert_eq!(
            done.outcome.as_ref().unwrap().installed_version,
            Some(Version::new("24.09"))
        );

        // The original failed job stays untouched; exactly two provider calls were made.
        let original = app.service.get_job(first.id).await.unwrap();
        assert_eq!(original.state, JobState::Failed);
        assert_eq!(original.error.as_ref().unwrap().code, code);
        assert_eq!(app.fake.mutation_calls().len(), 2);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_job_reads_persisted_retryable_failure_from_history_after_restart() {
    let dir = tempdir();
    let job_id = {
        let fake = Arc::new(FakeProvider::demo());
        let service = AppService::builder(dir.path())
            .with_provider(fake.clone() as Arc<dyn PackageProvider>)
            .with_refresh_debounce(Duration::from_millis(20))
            .build()
            .unwrap();
        service.start().await.unwrap();
        fake.fail_next(ProviderError::Download {
            message: "connection reset".into(),
            url: None,
            hresult: Some(-2147012894),
        });
        let job = service.submit(install("7zip.7zip")).await.unwrap().job;
        let failed = wait_job_terminal(&service, job.id).await;
        assert_eq!(failed.state, JobState::Failed);
        assert!(failed.error.as_ref().unwrap().retryable);
        service.shutdown().await;
        job.id
    };

    // A fresh service on the same data directory retries from the persisted request_json.
    let fake2 = Arc::new(FakeProvider::demo());
    let service2 = AppService::builder(dir.path())
        .with_provider(fake2.clone() as Arc<dyn PackageProvider>)
        .with_refresh_debounce(Duration::from_millis(20))
        .build()
        .unwrap();
    fake2.clear_calls();
    service2.start().await.unwrap();
    let retried = service2.retry_job(job_id).await.unwrap();
    assert!(!retried.deduplicated);
    assert_ne!(retried.job.id, job_id);
    assert_eq!(retried.job.target.as_ref().unwrap().id, "7zip.7zip");
    let done = wait_job_terminal(&service2, retried.job.id).await;
    assert_eq!(done.state, JobState::Succeeded);
    assert_eq!(
        fake2.installed_version("7zip.7zip"),
        Some(Version::new("24.09"))
    );
    assert_eq!(fake2.mutation_calls().len(), 1);
    service2.shutdown().await;
}
