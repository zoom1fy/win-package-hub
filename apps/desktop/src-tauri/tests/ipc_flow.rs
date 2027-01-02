//! Integration tests for the desktop IPC layer.
//!
//! Exercises the `*_impl` command functions against a real [`AppService`] with
//! [`FakeProvider`] (fast, no artificial delays), the DTO conversions and the error mapping.
//! No Tauri runtime, window or WebView is started.

use std::sync::Arc;
use std::time::Duration;

use wingui_core::{BatchId, JobId, ProviderError};
use wingui_desktop_lib::bootstrap::{self, RuntimeMode};
use wingui_desktop_lib::commands;
use wingui_desktop_lib::ipc::*;
use wingui_runtime::AppService;
use wingui_testkit::{wait_until, FakeProvider, FakeStep, TempDir};

const TEST_TIMEOUT: Duration = Duration::from_secs(5);

struct TestEnv {
    dir: TempDir,
    fake: Arc<FakeProvider>,
    svc: AppService,
}

/// Builds a fast service: demo catalog, zero mutation delays, tiny coalescing/debounce windows.
fn env() -> TestEnv {
    let dir = wingui_testkit::tempdir();
    let fake = Arc::new(FakeProvider::demo());
    let svc = AppService::builder(dir.path())
        .with_provider(fake.clone())
        .with_progress_interval(Duration::from_millis(5))
        .with_refresh_debounce(Duration::from_millis(10))
        .build()
        .expect("build service");
    TestEnv { dir, fake, svc }
}

fn package_ref(provider: &str, id: &str) -> PackageRefDto {
    PackageRefDto {
        provider: provider.into(),
        id: id.into(),
        source: None,
    }
}

fn install_request(provider: &str, id: &str) -> SubmitRequestDto {
    SubmitRequestDto::Install(InstallRequestDto {
        package: package_ref(provider, id),
        version: None,
        scope: InstallScopeDto::Any,
        mode: InstallModeDto::Default,
        install_location: None,
        accept_package_agreements: false,
        skip_dependencies: false,
    })
}

#[tokio::test]
async fn create_service_fake_mode_exposes_fake_provider_snapshot() {
    let dir = wingui_testkit::tempdir();
    let svc = bootstrap::create_service(dir.path(), RuntimeMode::Fake).expect("create service");

    let snapshot = commands::app_snapshot_impl(&svc);
    assert_eq!(snapshot.seq, 0);
    assert_eq!(snapshot.providers.len(), 1);
    let provider = &snapshot.providers[0];
    assert_eq!(provider.id, "fake");
    // Before the first health check the status is `Checking`; after `start()` it becomes ready.
    assert_eq!(provider.status, ProviderStatusDto::Checking);
    assert!(provider.capabilities.search);
    assert!(provider.capabilities.details);
    assert!(provider.capabilities.install);
    assert!(provider.capabilities.uninstall);
    assert!(provider.capabilities.upgrade);
    assert!(snapshot.active_jobs.is_empty());
    assert!(snapshot.batches.is_empty());
    assert_eq!(snapshot.settings.schema_version, 1);

    let status = commands::refresh_provider_status_impl(&svc, "fake")
        .await
        .expect("fake provider status");
    match &status {
        ProviderStatusDto::Ready(info) => {
            assert_eq!(info.id, "fake");
            assert_eq!(info.name, "Fake Provider");
            assert_eq!(info.version.as_deref(), Some("1.0.0-fake"));
        }
        other => panic!("expected ready status, got {other:?}"),
    }
    let snapshot = commands::app_snapshot_impl(&svc);
    assert!(snapshot.seq >= 1);
    assert_eq!(snapshot.providers[0].status, status);

    let no_providers_dir = wingui_testkit::tempdir();
    let empty = bootstrap::create_service(no_providers_dir.path(), RuntimeMode::NoProviders)
        .expect("create empty service");
    assert!(commands::app_snapshot_impl(&empty).providers.is_empty());
}

#[tokio::test]
async fn provider_errors_map_to_api_errors() {
    let env = env();

    let unknown = commands::refresh_provider_status_impl(&env.svc, "winget")
        .await
        .unwrap_err();
    assert_eq!(unknown.code, "provider_not_found");
    assert!(!unknown.retryable);
    assert!(unknown.details.is_none());
    assert!(unknown.message.contains("winget"));

    let invalid = commands::refresh_provider_status_impl(&env.svc, "bad provider!")
        .await
        .unwrap_err();
    assert_eq!(invalid.code, "invalid_request");
    assert!(!invalid.retryable);
    assert!(invalid.details.is_none());
}

#[tokio::test]
async fn list_sources_command_returns_fake_source_and_maps_errors() {
    let env = env();

    let sources = commands::list_sources_impl(&env.svc, "fake")
        .await
        .expect("list fake sources");
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].id, "fake");
    assert_eq!(sources[0].name, "fake");
    assert_eq!(sources[0].kind, "fake");
    assert_eq!(sources[0].argument, None);
    assert!(!sources[0].explicit);

    // Wire shape matches core `SourceInfo`: `kind` is serialized as `type`.
    let json = serde_json::to_value(&sources[0]).expect("serialize source");
    assert_eq!(json["id"], "fake");
    assert_eq!(json["name"], "fake");
    assert_eq!(json["type"], "fake");
    assert!(json.get("kind").is_none());
    assert_eq!(json["argument"], serde_json::Value::Null);
    assert_eq!(json["explicit"], false);

    // The reported source name is accepted by search as a source filter.
    let filtered = commands::search_packages_impl(
        &env.svc,
        SearchRequestDto {
            provider: "fake".into(),
            query: SearchQueryDto {
                text: "git".into(),
                sources: Some(vec!["fake".into()]),
                limit: 10,
                exact_id: false,
            },
        },
    )
    .await
    .expect("search with fake source");
    assert_eq!(filtered.hits.len(), 1);
    assert_eq!(filtered.hits[0].package.id, "Git.Git");

    let unknown = commands::list_sources_impl(&env.svc, "winget")
        .await
        .unwrap_err();
    assert_eq!(unknown.code, "provider_not_found");
    assert!(!unknown.retryable);
    assert!(unknown.message.contains("winget"));

    let invalid = commands::list_sources_impl(&env.svc, "bad provider!")
        .await
        .unwrap_err();
    assert_eq!(invalid.code, "invalid_request");
    assert!(!invalid.retryable);
}

#[tokio::test]
async fn catalog_commands_work_with_fake_provider() {
    let env = env();

    // search
    let query = |text: &str, limit: u32| SearchRequestDto {
        provider: "fake".into(),
        query: SearchQueryDto {
            text: text.into(),
            sources: None,
            limit,
            exact_id: false,
        },
    };
    let search = commands::search_packages_impl(&env.svc, query("git", 10))
        .await
        .expect("search");
    assert!(!search.truncated);
    let git = search
        .hits
        .iter()
        .find(|hit| hit.package.id == "Git.Git")
        .expect("Git.Git hit");
    assert_eq!(git.package.provider, "fake");
    assert_eq!(git.name, "Git");
    assert_eq!(git.latest_version.as_deref(), Some("2.47.1"));
    assert_eq!(
        git.publisher.as_deref(),
        Some("The Git Development Community")
    );
    assert!(git.icon_url.is_none());

    let limited = commands::search_packages_impl(&env.svc, query("a", 1))
        .await
        .expect("limited search");
    assert_eq!(limited.hits.len(), 1);
    assert!(limited.truncated);

    let bad_query = commands::search_packages_impl(&env.svc, query("git", 0))
        .await
        .unwrap_err();
    assert_eq!(bad_query.code, "invalid_request");
    let bad_provider = commands::search_packages_impl(
        &env.svc,
        SearchRequestDto {
            provider: "bad provider!".into(),
            query: query("git", 10).query,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(bad_provider.code, "invalid_request");
    let missing_provider = commands::search_packages_impl(
        &env.svc,
        SearchRequestDto {
            provider: "winget".into(),
            query: query("git", 10).query,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(missing_provider.code, "provider_not_found");

    // details
    let details =
        commands::get_package_details_impl(&env.svc, "fake", package_ref("fake", "Git.Git"))
            .await
            .expect("details");
    assert_eq!(details.name, "Git");
    assert_eq!(details.latest_version.as_deref(), Some("2.47.1"));
    assert!(details.versions.iter().any(|version| version == "2.46.0"));
    assert_eq!(details.homepage.as_deref(), Some("https://git-scm.com"));
    assert_eq!(details.license.as_deref(), Some("GPL-2.0"));
    assert!(details.tags.contains(&"git".to_string()));
    assert!(details.installer_types.contains(&"exe".to_string()));

    let mismatch =
        commands::get_package_details_impl(&env.svc, "winget", package_ref("fake", "Git.Git"))
            .await
            .unwrap_err();
    assert_eq!(mismatch.code, "invalid_request");

    let not_found =
        commands::get_package_details_impl(&env.svc, "fake", package_ref("fake", "Nope.Nope"))
            .await
            .unwrap_err();
    assert_eq!(not_found.code, "not_found");
    assert!(!not_found.retryable);
    let details_json = not_found.details.as_ref().expect("not_found details");
    assert_eq!(details_json["not_found"]["package"]["id"], "Nope.Nope");
    assert_eq!(details_json["not_found"]["package"]["provider"], "fake");

    // installed
    let installed = commands::list_installed_impl(
        &env.svc,
        ListInstalledRequestDto {
            provider: Some("fake".into()),
            force: false,
            limit: None,
        },
    )
    .await
    .expect("installed for fake");
    assert_eq!(installed.len(), 3);
    let git_installed = installed
        .iter()
        .find(|package| package.package.id == "Git.Git")
        .expect("Git.Git installed");
    assert_eq!(git_installed.installed_version, "2.46.0");
    assert_eq!(git_installed.scope, InstallScopeInfoDto::User);

    let all_installed = commands::list_installed_impl(&env.svc, ListInstalledRequestDto::default())
        .await
        .expect("installed for all providers");
    assert_eq!(all_installed.len(), 3);
    let js = serde_json::to_value(&all_installed).expect("installed serializes");
    assert_eq!(js[0]["installed_version"], "2.46.0");
    assert_eq!(js[0]["scope"], "user");

    let preview = commands::list_installed_impl(
        &env.svc,
        ListInstalledRequestDto {
            provider: Some("fake".into()),
            force: false,
            limit: Some(1),
        },
    )
    .await
    .expect("installed preview");
    assert_eq!(preview.len(), 1);

    let preview_all = commands::list_installed_impl(
        &env.svc,
        ListInstalledRequestDto {
            provider: None,
            force: false,
            limit: Some(2),
        },
    )
    .await
    .expect("installed preview for all providers");
    assert_eq!(preview_all.len(), 2);

    let zero_limit = commands::list_installed_impl(
        &env.svc,
        ListInstalledRequestDto {
            provider: Some("fake".into()),
            force: false,
            limit: Some(0),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(zero_limit.code, "invalid_request");

    let unknown = commands::list_installed_impl(
        &env.svc,
        ListInstalledRequestDto {
            provider: Some("winget".into()),
            force: false,
            limit: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(unknown.code, "provider_not_found");

    // upgrades
    let upgrades = commands::list_upgrades_impl(
        &env.svc,
        ListUpgradesRequestDto {
            provider: Some("fake".into()),
            force: false,
        },
    )
    .await
    .expect("upgrades for fake");
    assert_eq!(upgrades.len(), 2);
    let git_upgrade = upgrades
        .iter()
        .find(|candidate| candidate.package.id == "Git.Git")
        .expect("Git.Git upgrade");
    assert_eq!(git_upgrade.installed_version, "2.46.0");
    assert_eq!(git_upgrade.available_version, "2.47.1");

    let all_upgrades = commands::list_upgrades_impl(&env.svc, ListUpgradesRequestDto::default())
        .await
        .expect("upgrades for all providers");
    assert_eq!(all_upgrades.len(), 2);
    let firefox = all_upgrades
        .iter()
        .find(|candidate| candidate.package.id == "Mozilla.Firefox")
        .expect("Firefox upgrade");
    assert_eq!(firefox.installed_version, "133.0");
    assert_eq!(firefox.available_version, "134.0");
    assert_eq!(firefox.scope, InstallScopeInfoDto::Machine);
}

#[tokio::test]
async fn submit_job_flow_supports_dedup_status_and_events() {
    let env = env();
    let mut rx = env.svc.subscribe();
    env.svc.start().await.unwrap();

    // The background health check started by `start()` emits ProviderStatusChanged(Ready).
    let status_event = wingui_testkit::wait_for_broadcast(&mut rx, TEST_TIMEOUT, |envelope| {
        matches!(
            envelope.event,
            wingui_runtime::AppEvent::ProviderStatusChanged(_)
        )
    })
    .await
    .expect("provider status event");
    assert!(matches!(
        status_event.event,
        wingui_runtime::AppEvent::ProviderStatusChanged(wingui_core::ProviderStatus::Ready(_))
    ));

    // Keep the job active for a moment so the duplicate submission is deduplicated.
    env.fake
        .push_script(vec![FakeStep::Sleep(Duration::from_millis(30))]);

    let submitted = commands::submit_job_impl(&env.svc, install_request("fake", "7zip.7zip"))
        .await
        .expect("submit install");
    assert!(!submitted.deduplicated);
    assert!(submitted.batch.is_none());
    assert_eq!(submitted.job.title, "Install 7zip.7zip");
    assert_eq!(submitted.job.provider, "fake");
    assert_eq!(submitted.job.action, JobActionDto::Install);
    assert_eq!(submitted.job.execution, ExecutionLaneDto::Local);
    assert_eq!(submitted.job.target.as_ref().unwrap().id, "7zip.7zip");
    assert!(submitted.job.batch_id.is_none());
    let job_id = submitted.job.id.clone();

    let duplicate = commands::submit_job_impl(&env.svc, install_request("fake", "7zip.7zip"))
        .await
        .expect("duplicate submit");
    assert!(duplicate.deduplicated);
    assert_eq!(duplicate.job.id, job_id);
    assert!(commands::list_jobs_impl(&env.svc)
        .iter()
        .any(|job| job.id == job_id));

    env.svc.wait_idle().await;

    let done = commands::get_job_impl(&env.svc, &job_id)
        .await
        .expect("finished job");
    assert_eq!(done.state, JobStateDto::Succeeded);
    assert!(done.finished_at.is_some());
    assert!(done.error.is_none());
    let outcome = done.outcome.as_ref().expect("outcome");
    assert_eq!(outcome.installed_version.as_deref(), Some("24.09"));
    assert!(!outcome.reboot_required);
    assert!(commands::list_jobs_impl(&env.svc).is_empty());

    // Submitted jobs appear in history as well.
    let page = commands::list_history_impl(&env.svc, HistoryQueryDto::default())
        .await
        .expect("history");
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].id, job_id);
    assert_eq!(page.items[0].state, JobStateDto::Succeeded);

    // Now the package is installed and no longer upgradable/installable: the fake reports it
    // among installed packages with the new version.
    let installed = commands::list_installed_impl(
        &env.svc,
        ListInstalledRequestDto {
            provider: Some("fake".into()),
            force: true,
            limit: None,
        },
    )
    .await
    .unwrap();
    let seven_zip = installed
        .iter()
        .find(|package| package.package.id == "7zip.7zip")
        .expect("7zip installed after job");
    assert_eq!(seven_zip.installed_version, "24.09");

    env.svc.shutdown().await;
}

#[tokio::test]
async fn failure_retry_history_and_log_commands() {
    let env = env();
    env.fake.fail_next(ProviderError::Download {
        message: "connection reset".into(),
        url: Some("https://example.invalid/notepad.exe".into()),
        hresult: None,
    });

    let request = SubmitRequestDto::Install(InstallRequestDto {
        package: package_ref("fake", "Notepad++.Notepad++"),
        version: Some("8.7.5".into()),
        scope: InstallScopeDto::User,
        mode: InstallModeDto::Silent,
        install_location: None,
        accept_package_agreements: true,
        skip_dependencies: false,
    });
    let submitted = commands::submit_job_impl(&env.svc, request).await.unwrap();
    let first_id = submitted.job.id.clone();
    env.svc.wait_idle().await;

    let failed = commands::get_job_impl(&env.svc, &first_id).await.unwrap();
    assert_eq!(failed.state, JobStateDto::Failed);
    assert!(failed.outcome.is_none());
    let error = failed.error.as_ref().expect("failed job error");
    assert_eq!(error.code, "download_failed");
    assert!(error.retryable);
    assert_eq!(
        error.details.as_ref().unwrap()["download"]["message"],
        "connection reset"
    );
    assert_eq!(
        error.details.as_ref().unwrap()["download"]["url"],
        "https://example.invalid/notepad.exe"
    );

    // Retry the failed job: a new job from the stored request runs the default script and wins.
    let retried = commands::retry_job_impl(&env.svc, &first_id)
        .await
        .expect("retry failed job");
    assert!(!retried.deduplicated);
    assert_ne!(retried.job.id, first_id);
    assert!(retried.batch.is_none());
    env.svc.wait_idle().await;

    let succeeded = commands::get_job_impl(&env.svc, &retried.job.id)
        .await
        .unwrap();
    assert_eq!(succeeded.state, JobStateDto::Succeeded);
    assert_eq!(
        succeeded
            .outcome
            .as_ref()
            .unwrap()
            .installed_version
            .as_deref(),
        Some("8.7.5")
    );

    // Retrying a job that did not fail with a retryable error is rejected by the runtime.
    let not_retryable = commands::retry_job_impl(&env.svc, &retried.job.id)
        .await
        .unwrap_err();
    assert_eq!(not_retryable.code, "not_retryable");
    assert!(!not_retryable.retryable);
    assert!(not_retryable.details.is_none());

    // History contains both jobs, newest first.
    let page = commands::list_history_impl(&env.svc, HistoryQueryDto::default())
        .await
        .unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].id, retried.job.id);
    assert_eq!(page.items[0].state, JobStateDto::Succeeded);
    assert_eq!(page.items[1].id, first_id);
    assert_eq!(page.items[1].state, JobStateDto::Failed);
    assert_eq!(
        page.items[1].error.as_ref().unwrap().code,
        "download_failed"
    );

    // Filters and paging.
    let failed_only = commands::list_history_impl(
        &env.svc,
        HistoryQueryDto {
            state: Some(JobStateFilterDto::Failed),
            provider: Some("fake".into()),
            action: Some(JobActionDto::Install),
            text: Some("notepad".into()),
            ..HistoryQueryDto::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(failed_only.total, 1);
    assert_eq!(failed_only.items[0].id, first_id);

    let second_page = commands::list_history_impl(
        &env.svc,
        HistoryQueryDto {
            limit: 1,
            offset: 1,
            ..HistoryQueryDto::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(second_page.total, 2);
    assert_eq!(second_page.items.len(), 1);
    assert_eq!(second_page.items[0].id, first_id);

    let empty_page = commands::list_history_impl(
        &env.svc,
        HistoryQueryDto {
            state: Some(JobStateFilterDto::Cancelled),
            ..HistoryQueryDto::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(empty_page.total, 0);
    assert!(empty_page.items.is_empty());

    // Invalid filters are rejected before touching the database.
    let bad_provider = commands::list_history_impl(
        &env.svc,
        HistoryQueryDto {
            provider: Some("bad provider!".into()),
            ..HistoryQueryDto::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(bad_provider.code, "invalid_request");
    let bad_batch = commands::list_history_impl(
        &env.svc,
        HistoryQueryDto {
            batch_id: Some("not-a-uuid".into()),
            ..HistoryQueryDto::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(bad_batch.code, "invalid_request");

    // Job logs: whole file, UTF-8-safe tail, unknown id → empty string, malformed id → error.
    let log = commands::get_job_log_impl(&env.svc, &retried.job.id, None)
        .await
        .unwrap();
    assert!(
        !log.is_empty(),
        "the fake provider writes progress log lines"
    );
    assert!(log.contains("Notepad++.Notepad++"));
    let tail = commands::get_job_log_impl(&env.svc, &retried.job.id, Some(24))
        .await
        .unwrap();
    assert!(tail.len() <= 24);
    assert!(log.ends_with(&tail));

    let unknown_id = JobId::new_v7().to_string();
    assert_eq!(
        commands::get_job_log_impl(&env.svc, &unknown_id, None)
            .await
            .unwrap(),
        ""
    );

    let malformed = commands::get_job_impl(&env.svc, "nope").await.unwrap_err();
    assert_eq!(malformed.code, "invalid_request");
    let missing = commands::get_job_impl(&env.svc, &unknown_id)
        .await
        .unwrap_err();
    assert_eq!(missing.code, "job_not_found");
    let missing_retry = commands::retry_job_impl(&env.svc, &unknown_id)
        .await
        .unwrap_err();
    assert_eq!(missing_retry.code, "job_not_found");
    let short_log = commands::get_job_log_impl(&env.svc, "nope", None)
        .await
        .unwrap_err();
    assert_eq!(short_log.code, "invalid_request");
}

#[tokio::test]
async fn cancel_job_and_cancel_batch_commands() {
    let env = env();

    // --- single job cancellation -----------------------------------------------------------
    env.fake.hang_next();
    let submitted = commands::submit_job_impl(&env.svc, install_request("fake", "7zip.7zip"))
        .await
        .unwrap();
    let job_id = submitted.job.id.clone();
    let running = wait_until(TEST_TIMEOUT, || async {
        commands::get_job_impl(&env.svc, &job_id)
            .await
            .is_ok_and(|job| job.state == JobStateDto::Running)
    })
    .await;
    assert!(running, "job must reach Running before cancellation");

    let after_request = commands::cancel_job_impl(&env.svc, &job_id).await.unwrap();
    assert!(
        matches!(
            after_request.state,
            JobStateDto::Running | JobStateDto::Cancelling
        ),
        "unexpected state after cancel request: {:?}",
        after_request.state
    );
    env.svc.wait_idle().await;
    let cancelled = commands::get_job_impl(&env.svc, &job_id).await.unwrap();
    assert_eq!(cancelled.state, JobStateDto::Cancelled);
    assert!(cancelled.error.is_none());
    assert!(cancelled.finished_at.is_some());

    // Cancelling is idempotent: an already finished job is returned unchanged.
    env.svc.wait_idle().await;
    let cancelled_again = commands::cancel_job_impl(&env.svc, &job_id).await.unwrap();
    assert_eq!(cancelled_again.state, JobStateDto::Cancelled);
    assert_eq!(cancelled_again.revision, cancelled.revision);

    let missing_job = commands::cancel_job_impl(&env.svc, &JobId::new_v7().to_string())
        .await
        .unwrap_err();
    assert_eq!(missing_job.code, "job_not_found");
    assert_eq!(
        commands::cancel_job_impl(&env.svc, "nope")
            .await
            .unwrap_err()
            .code,
        "invalid_request"
    );
    assert_eq!(
        commands::cancel_batch_impl(&env.svc, "nope")
            .await
            .unwrap_err()
            .code,
        "invalid_request"
    );
    let missing_batch = commands::cancel_batch_impl(&env.svc, &BatchId::new_v7().to_string())
        .await
        .unwrap_err();
    assert_eq!(missing_batch.code, "batch_not_found");

    // --- upgrade_all batch ----------------------------------------------------------------
    // Demo catalog has two available upgrades: Git.Git (2.46.0 → 2.47.1) and Mozilla.Firefox
    // (133.0 → 134.0). Script both mutations to hang until cancelled.
    env.fake.hang_next();
    env.fake.hang_next();

    let batch_submit = commands::submit_job_impl(
        &env.svc,
        SubmitRequestDto::UpgradeAll {
            provider: "fake".into(),
            targets: None,
        },
    )
    .await
    .expect("submit upgrade_all");
    let batch = batch_submit.batch.clone().expect("batch snapshot");
    assert_eq!(batch.kind, BatchKindDto::UpgradeAll);
    assert_eq!(batch.provider, "fake");
    assert_eq!(batch.total, 2);
    assert_eq!(batch.job_ids.len(), 2);
    assert!(matches!(
        batch.state,
        BatchStateDto::Queued | BatchStateDto::Running
    ));
    assert!(batch_snapshot_is_listed(&env, &batch.id));
    let fetched = commands::get_batch_impl(&env.svc, &batch.id).unwrap();
    assert_eq!(fetched.total, 2);
    assert_eq!(
        batch_submit.job.batch_id.as_deref(),
        Some(batch.id.as_str())
    );
    assert_eq!(batch_submit.job.action, JobActionDto::Upgrade);
    assert!(commands::list_batches_impl(&env.svc)
        .iter()
        .any(|b| b.id == batch.id));

    let first_job = batch.job_ids[0].clone();
    let running = wait_until(TEST_TIMEOUT, || async {
        commands::get_job_impl(&env.svc, &first_job)
            .await
            .is_ok_and(|job| job.state == JobStateDto::Running)
    })
    .await;
    assert!(running, "first batch job must reach Running");

    let cancelling_batch = commands::cancel_batch_impl(&env.svc, &batch.id)
        .await
        .expect("cancel batch");
    assert!(matches!(
        cancelling_batch.state,
        BatchStateDto::Running | BatchStateDto::Cancelled
    ));
    env.svc.wait_idle().await;

    let final_batch = commands::get_batch_impl(&env.svc, &batch.id).unwrap();
    assert_eq!(final_batch.state, BatchStateDto::Cancelled);
    assert_eq!(final_batch.total, 2);
    assert_eq!(final_batch.done, 2);
    assert_eq!(final_batch.cancelled, 2);
    assert_eq!(final_batch.failed, 0);
    assert_eq!(final_batch.succeeded, 0);
    assert!(final_batch.finished_at.is_some());
    for job_id in &batch.job_ids {
        let job = commands::get_job_impl(&env.svc, job_id).await.unwrap();
        assert_eq!(job.state, JobStateDto::Cancelled);
    }
    // Cancelled batch jobs are persisted with their batch id and can be filtered in history.
    let history = commands::list_history_impl(
        &env.svc,
        HistoryQueryDto {
            batch_id: Some(batch.id.clone()),
            ..HistoryQueryDto::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(history.total, 2);
    assert!(history
        .items
        .iter()
        .all(|job| job.batch_id.as_deref() == Some(batch.id.as_str())));

    // Unknown provider for upgrade_all is rejected with provider_not_found.
    let unknown_provider = commands::submit_job_impl(
        &env.svc,
        SubmitRequestDto::UpgradeAll {
            provider: "winget".into(),
            targets: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(unknown_provider.code, "provider_not_found");

    // Invalid DTO payloads never reach the runtime.
    let bad_package = commands::submit_job_impl(
        &env.svc,
        SubmitRequestDto::Install(InstallRequestDto {
            package: package_ref("fake", "bad\nid"),
            version: None,
            scope: InstallScopeDto::Any,
            mode: InstallModeDto::Default,
            install_location: None,
            accept_package_agreements: false,
            skip_dependencies: false,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(bad_package.code, "invalid_request");
}

fn batch_snapshot_is_listed(env: &TestEnv, batch_id: &str) -> bool {
    commands::list_batches_impl(&env.svc)
        .iter()
        .any(|batch| batch.id == batch_id)
}

#[tokio::test]
async fn settings_round_trip_validation_and_reload() {
    let env = env();
    let current = commands::get_settings_impl(&env.svc);
    assert_eq!(current.schema_version, 1);
    assert_eq!(current.ui.theme, ThemeDto::System);
    assert_eq!(current.ui.language, LanguageDto::Ru);
    assert_eq!(current.install.default_scope, InstallScopeDto::Any);
    assert_eq!(current.history.retention_days, 90);
    assert_eq!(current.advanced.log_level, LogLevelDto::Info);
    assert_eq!(current, SettingsDto::from(env.svc.get_settings()));

    let mut next = current.clone();
    next.ui.theme = ThemeDto::Dark;
    next.ui.language = LanguageDto::En;
    next.ui.notifications = false;
    next.install.default_scope = InstallScopeDto::User;
    next.install.default_mode = InstallModeDto::Silent;
    next.install.accept_package_agreements = true;
    next.history.retention_days = 30;
    next.history.max_entries = 500;
    next.advanced.log_level = LogLevelDto::Debug;

    let updated = commands::update_settings_impl(&env.svc, next.clone()).expect("update settings");
    assert_eq!(updated, next);
    assert_eq!(commands::get_settings_impl(&env.svc), next);
    assert_eq!(commands::app_snapshot_impl(&env.svc).settings, next);

    // Persisted: a new service on the same data directory loads the updated document.
    let reloaded = AppService::builder(env.dir.path())
        .with_provider(Arc::new(FakeProvider::demo()))
        .build()
        .expect("reload service");
    assert_eq!(commands::get_settings_impl(&reloaded), next);
    assert!(reloaded.settings_load_warning().is_none());

    // Invalid settings are rejected by the runtime and leave the stored value untouched.
    let mut invalid = next.clone();
    invalid.history.retention_days = 0;
    let error = commands::update_settings_impl(&env.svc, invalid).unwrap_err();
    assert_eq!(error.code, "invalid_request");
    assert!(!error.retryable);
    assert!(error.details.is_none());
    assert!(error.message.contains("retention_days"));
    assert_eq!(commands::get_settings_impl(&env.svc), next);

    let mut wrong_schema = next.clone();
    wrong_schema.schema_version = 2;
    let error = commands::update_settings_impl(&env.svc, wrong_schema).unwrap_err();
    assert_eq!(error.code, "invalid_request");
    assert_eq!(commands::get_settings_impl(&env.svc), next);
}

#[tokio::test]
async fn shutdown_maps_subsequent_mutations_to_shutdown_error() {
    let env = env();
    env.svc.start().await.unwrap();
    env.svc.shutdown().await;

    let error = commands::submit_job_impl(&env.svc, install_request("fake", "7zip.7zip"))
        .await
        .unwrap_err();
    assert_eq!(error.code, "shutdown");
    assert!(!error.retryable);
    assert!(error.details.is_none());
}
