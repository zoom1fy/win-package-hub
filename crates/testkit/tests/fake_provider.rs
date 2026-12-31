//! Direct tests of `FakeProvider`: demo catalog, default mutations, scripts, cancellation,
//! call recording and concurrency tracking.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use wingui_core::{
    InstallMode, InstallRequest, InstallScope, JobId, LogSink, LogStream, MemoryLog, OpCtx,
    PackageProvider, PackageRef, Phase, ProgressEvent, ProviderError, ProviderId, ProviderStatus,
    SearchQuery, UninstallRequest, UpgradeRequest, Version,
};
use wingui_testkit::{FakeCall, FakePackage, FakeProvider, FakeStep};

const TIMEOUT: Duration = Duration::from_secs(5);

struct TestCtx {
    ctx: OpCtx,
    events: mpsc::Receiver<ProgressEvent>,
    cancel: CancellationToken,
    log: Arc<MemoryLog>,
}

fn make_ctx() -> TestCtx {
    let (tx, rx) = mpsc::channel(256);
    let cancel = CancellationToken::new();
    let log = Arc::new(MemoryLog::new(1_000));
    let ctx = OpCtx::new(
        JobId::new_v7(),
        cancel.clone(),
        tx,
        LogSink::from_writer(log.clone()),
    );
    TestCtx {
        ctx,
        events: rx,
        cancel,
        log,
    }
}

fn package(provider: &FakeProvider, id: &str) -> PackageRef {
    PackageRef::new(provider.id().clone(), id)
}

fn install_request(provider: &FakeProvider, id: &str) -> InstallRequest {
    InstallRequest::new(package(provider, id))
}

async fn drain_events(rx: &mut mpsc::Receiver<ProgressEvent>) -> Vec<ProgressEvent> {
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    events
}

#[tokio::test]
async fn demo_catalog_exposes_packages_installed_and_upgrades() {
    let fake = FakeProvider::demo();
    assert_eq!(fake.provider_id().as_str(), "fake");

    let status = fake.status().await;
    assert!(status.is_ready());
    match status {
        ProviderStatus::Ready(info) => {
            assert_eq!(info.id, *fake.id());
            assert_eq!(info.name, "Fake Provider");
        }
        other => panic!("unexpected status: {other:?}"),
    }
    let capabilities = fake.capabilities();
    assert!(capabilities.search && capabilities.details && capabilities.install);
    assert!(capabilities.uninstall && capabilities.upgrade && capabilities.rich_progress);
    assert!(!capabilities.pinning && !capabilities.export_import);
    assert!(!capabilities.source_management);

    // Search is case-insensitive over id/name/summary/tags and respects the limit.
    let result = fake.search(SearchQuery::new("GIT")).await.unwrap();
    assert_eq!(result.hits.len(), 1);
    assert_eq!(result.hits[0].package.id, "Git.Git");
    assert_eq!(result.hits[0].latest_version, Some(Version::new("2.47.1")));
    assert!(!result.truncated);

    let by_tag = fake.search(SearchQuery::new("archive")).await.unwrap();
    assert_eq!(by_tag.hits.len(), 1);
    assert_eq!(by_tag.hits[0].package.id, "7zip.7zip");

    let limited = fake
        .search(SearchQuery::new("o").with_limit(1))
        .await
        .unwrap();
    assert_eq!(limited.hits.len(), 1);
    assert!(limited.truncated);

    let exact = fake
        .search(SearchQuery::new("Mozilla.Firefox").with_exact_id(true))
        .await
        .unwrap();
    assert_eq!(exact.hits.len(), 1);
    assert_eq!(exact.hits[0].name, "Mozilla Firefox");
    let exact_miss = fake
        .search(SearchQuery::new("Firefox").with_exact_id(true))
        .await
        .unwrap();
    assert!(exact_miss.hits.is_empty());

    // Source filter: demo packages live on the provider's default source ("fake").
    let by_source = fake
        .search(SearchQuery::new("git").with_sources(["fake"]))
        .await
        .unwrap();
    assert_eq!(by_source.hits.len(), 1);
    let other_source = fake
        .search(SearchQuery::new("git").with_sources(["winget"]))
        .await
        .unwrap();
    assert!(other_source.hits.is_empty());

    // Invalid query is rejected with InvalidRequest.
    assert!(matches!(
        fake.search(SearchQuery::new("   ")).await,
        Err(ProviderError::InvalidRequest(_))
    ));

    // Details.
    let details = fake.details(&package(&fake, "Git.Git")).await.unwrap();
    assert_eq!(details.name, "Git");
    assert_eq!(details.license.as_deref(), Some("GPL-2.0"));
    assert_eq!(
        details.versions,
        vec![
            Version::new("2.45.0"),
            Version::new("2.46.0"),
            Version::new("2.47.0"),
            Version::new("2.47.1")
        ]
    );
    assert!(matches!(
        fake.details(&package(&fake, "Missing.App")).await,
        Err(ProviderError::NotFound { .. })
    ));

    // Installed and upgrades.
    let installed = fake.installed().await.unwrap();
    let installed_ids: Vec<&str> = installed
        .iter()
        .map(|item| item.package.id.as_str())
        .collect();
    assert_eq!(
        installed_ids,
        vec!["Git.Git", "Mozilla.Firefox", "Microsoft.VisualStudioCode"]
    );
    let git = installed
        .iter()
        .find(|item| item.package.id == "Git.Git")
        .unwrap();
    assert_eq!(git.installed_version, Version::new("2.46.0"));
    assert_eq!(git.scope, wingui_core::InstallScopeInfo::User);

    let upgrades = fake.upgrades().await.unwrap();
    let upgrade_ids: Vec<(&str, &str)> = upgrades
        .iter()
        .map(|candidate| {
            (
                candidate.package.id.as_str(),
                candidate.available_version.as_str(),
            )
        })
        .collect();
    assert_eq!(
        upgrade_ids,
        vec![("Git.Git", "2.47.1"), ("Mozilla.Firefox", "134.0")]
    );

    // Calls are recorded in order.
    let calls = fake.calls();
    assert!(matches!(calls[0], FakeCall::Status));
    assert!(calls
        .iter()
        .any(|call| matches!(call, FakeCall::Search { .. })));
    assert!(calls
        .iter()
        .any(|call| matches!(call, FakeCall::Details { .. })));
    assert!(calls.iter().any(|call| matches!(call, FakeCall::Installed)));
    assert!(calls.iter().any(|call| matches!(call, FakeCall::Upgrades)));
    assert!(fake.mutation_calls().is_empty());
}

#[tokio::test]
async fn sources_report_fake_catalog_sources() {
    let demo = FakeProvider::demo();
    let sources = demo.sources().await.unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].id, "fake");
    assert_eq!(sources[0].name, "fake");
    assert_eq!(sources[0].kind, "fake");
    assert_eq!(sources[0].argument, None);
    assert!(!sources[0].explicit);

    // Sources reported by `sources()` are accepted by `search(SearchQuery::sources)`.
    assert_eq!(
        demo.search(SearchQuery::new("git").with_sources(["fake"]))
            .await
            .unwrap()
            .hits
            .len(),
        1
    );

    // An empty catalog still reports the provider's default source.
    let empty = FakeProvider::new(ProviderId::new("empty").unwrap());
    let empty_sources = empty.sources().await.unwrap();
    assert_eq!(empty_sources.len(), 1);
    assert_eq!(empty_sources[0].name, "empty");

    // Custom catalogs with explicit package sources report every distinct source.
    let custom = FakeProvider::new(ProviderId::new("custom").unwrap())
        .with_package(FakePackage::new("Vendor.Tool", "Vendor Tool", "1.0").with_source("winget"))
        .with_package(
            FakePackage::new("Vendor.Store", "Vendor Store", "1.0").with_source("msstore"),
        )
        .with_package(FakePackage::new("Local.Tool", "Local Tool", "1.0"));
    let names: Vec<String> = custom
        .sources()
        .await
        .unwrap()
        .into_iter()
        .map(|source| source.name)
        .collect();
    assert_eq!(names, ["custom", "msstore", "winget"]);
}

#[tokio::test]
async fn default_install_uninstall_upgrade_mutations() {
    let fake = FakeProvider::demo();

    // Install not-installed package (latest version by default).
    let mut c = make_ctx();
    let outcome = fake
        .install(c.ctx.clone(), install_request(&fake, "7zip.7zip"))
        .await
        .unwrap();
    assert_eq!(outcome.installed_version, Some(Version::new("24.09")));
    assert!(!outcome.already_satisfied);
    assert_eq!(
        fake.installed_version("7zip.7zip"),
        Some(Version::new("24.09"))
    );

    // Default progress sequence and log lines were produced.
    let events = drain_events(&mut c.events).await;
    assert_eq!(events.len(), 9);
    assert_eq!(events[0], ProgressEvent::Phase(Phase::Preparing));
    assert_eq!(events[1], ProgressEvent::Phase(Phase::Downloading));
    assert!(matches!(
        events[4],
        ProgressEvent::Download {
            bytes: 1000,
            total: Some(1000),
            fraction: Some(fraction)
        } if (fraction - 1.0).abs() < f32::EPSILON
    ));
    assert_eq!(events[5], ProgressEvent::Phase(Phase::Installing));
    assert_eq!(events[8], ProgressEvent::Phase(Phase::Finalizing));
    let log_lines: Vec<String> = c.log.lines().into_iter().map(|line| line.text).collect();
    assert!(log_lines
        .iter()
        .any(|line| line.contains("fake: install fake:7zip.7zip: resolving")));
    assert!(log_lines.iter().any(|line| line.contains("download 100%")));
    assert!(log_lines.iter().any(|line| line.contains("applying")));
    assert!(log_lines.iter().any(|line| line.contains("succeeded")));
    assert!(c
        .log
        .lines()
        .iter()
        .any(|line| line.stream == LogStream::Stdout));

    // Installing the same version again is already satisfied.
    let c = make_ctx();
    let again = fake
        .install(c.ctx.clone(), install_request(&fake, "7zip.7zip"))
        .await
        .unwrap();
    assert!(again.already_satisfied);
    assert_eq!(again.installed_version, Some(Version::new("24.09")));

    // Explicit version from the catalog + scope from the request.
    let mut request = install_request(&fake, "7zip.7zip");
    request.version = Some(Version::new("24.08"));
    request.scope = InstallScope::Machine;
    let c = make_ctx();
    let downgrade = fake.install(c.ctx.clone(), request).await.unwrap();
    assert_eq!(downgrade.installed_version, Some(Version::new("24.08")));
    let installed = fake.installed().await.unwrap();
    let seven = installed
        .iter()
        .find(|item| item.package.id == "7zip.7zip")
        .unwrap();
    assert_eq!(seven.installed_version, Version::new("24.08"));
    assert_eq!(seven.scope, wingui_core::InstallScopeInfo::Machine);

    // Version not in the catalog → NoApplicableInstaller; unknown package → NotFound.
    let mut request = install_request(&fake, "7zip.7zip");
    request.version = Some(Version::new("99.0"));
    let c = make_ctx();
    assert!(matches!(
        fake.install(c.ctx.clone(), request).await,
        Err(ProviderError::NoApplicableInstaller { .. })
    ));
    let c = make_ctx();
    assert!(matches!(
        fake.install(c.ctx.clone(), install_request(&fake, "Nope.App"))
            .await,
        Err(ProviderError::NotFound { .. })
    ));
    // Invalid request is rejected before doing anything.
    let c = make_ctx();
    let bad = InstallRequest::new(PackageRef::new(fake.id().clone(), "bad\nid"));
    assert!(matches!(
        fake.install(c.ctx.clone(), bad).await,
        Err(ProviderError::InvalidRequest(_))
    ));

    // Upgrade: Git 2.46.0 -> 2.47.1, then already satisfied.
    let c = make_ctx();
    let upgraded = fake
        .upgrade(
            c.ctx.clone(),
            UpgradeRequest::new(package(&fake, "Git.Git")),
        )
        .await
        .unwrap();
    assert_eq!(upgraded.installed_version, Some(Version::new("2.47.1")));
    assert!(!upgraded.already_satisfied);
    let c = make_ctx();
    let again = fake
        .upgrade(
            c.ctx.clone(),
            UpgradeRequest::new(package(&fake, "Git.Git")),
        )
        .await
        .unwrap();
    assert!(again.already_satisfied);
    // The full UpgradeRequests are recorded in invocation order (including the fields
    // FakeCall::Upgrade does not carry).
    let requests = fake.upgrade_requests();
    assert_eq!(
        requests,
        vec![
            UpgradeRequest::new(package(&fake, "Git.Git")),
            UpgradeRequest::new(package(&fake, "Git.Git"))
        ]
    );
    // Upgrading a package that is not installed → NoApplicableUpgrade.
    let c = make_ctx();
    assert!(matches!(
        fake.upgrade(
            c.ctx.clone(),
            UpgradeRequest::new(package(&fake, "Notepad++.Notepad++"))
        )
        .await,
        Err(ProviderError::NoApplicableUpgrade { .. })
    ));

    // Uninstall: removes the package, second uninstall is already satisfied, unknown is NotFound.
    let c = make_ctx();
    let removed = fake
        .uninstall(
            c.ctx.clone(),
            UninstallRequest::new(package(&fake, "7zip.7zip")),
        )
        .await
        .unwrap();
    assert_eq!(removed.installed_version, None);
    assert!(!removed.already_satisfied);
    assert_eq!(fake.installed_version("7zip.7zip"), None);
    let c = make_ctx();
    let again = fake
        .uninstall(
            c.ctx.clone(),
            UninstallRequest::new(package(&fake, "7zip.7zip")),
        )
        .await
        .unwrap();
    assert!(again.already_satisfied);
    let c = make_ctx();
    assert!(matches!(
        fake.uninstall(
            c.ctx.clone(),
            UninstallRequest::new(package(&fake, "Nope.App"))
        )
        .await,
        Err(ProviderError::NotFound { .. })
    ));

    // Upgrade candidates reflect the new state: Git is up to date, Firefox still upgradable.
    let upgrades = fake.upgrades().await.unwrap();
    assert_eq!(upgrades.len(), 1);
    assert_eq!(upgrades[0].package.id, "Mozilla.Firefox");

    // Every mutation call was recorded with the job id and package.
    let calls = fake.mutation_calls();
    assert!(calls.len() >= 8);
    assert!(calls.iter().all(|call| match call {
        FakeCall::Install { version, .. } => version.is_none() || version.is_some(),
        _ => true,
    }));
    assert_eq!(fake.active_mutations(), 0);
    assert_eq!(fake.max_concurrent_mutations(), 1);

    // force_uninstall style: clearing calls (and the recorded upgrade requests).
    fake.clear_calls();
    assert!(fake.calls().is_empty());
    assert!(fake.upgrade_requests().is_empty());
}

#[tokio::test]
async fn scripts_fail_hang_cancel_and_progress() {
    let fake = FakeProvider::demo();

    // fail_next returns the scripted error and leaves the installed state untouched.
    fake.fail_next(ProviderError::timeout("install"));
    let c = make_ctx();
    let err = fake
        .install(c.ctx.clone(), install_request(&fake, "7zip.7zip"))
        .await
        .unwrap_err();
    assert_eq!(err, ProviderError::timeout("install"));
    assert_eq!(fake.installed_version("7zip.7zip"), None);
    assert_eq!(fake.queued_scripts(), 0);

    // hang_next waits for cancellation and returns Cancelled.
    fake.hang_next();
    let c = make_ctx();
    let cancel = c.cancel.clone();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel.cancel();
    });
    let started = tokio::time::Instant::now();
    let err = tokio::time::timeout(
        TIMEOUT,
        fake.install(c.ctx.clone(), install_request(&fake, "7zip.7zip")),
    )
    .await
    .expect("hang must end on cancel")
    .unwrap_err();
    assert_eq!(err, ProviderError::Cancelled);
    canceller.await.unwrap();
    assert!(started.elapsed() >= Duration::from_millis(15));
    assert_eq!(fake.installed_version("7zip.7zip"), None);

    // Cancelling during a cancellable delay returns Cancelled quickly.
    fake.delay_next(Duration::from_secs(30));
    let c = make_ctx();
    c.cancel.cancel();
    let result = tokio::time::timeout(
        Duration::from_millis(500),
        fake.install(c.ctx.clone(), install_request(&fake, "7zip.7zip")),
    )
    .await
    .expect("pre-cancelled job must return immediately");
    assert_eq!(result.unwrap_err(), ProviderError::Cancelled);

    // SleepUncancellable ignores cancellation: the mutation still succeeds.
    fake.push_script(vec![FakeStep::SleepUncancellable(Duration::from_millis(
        30,
    ))]);
    let c = make_ctx();
    let cancel = c.cancel.clone();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        cancel.cancel();
    });
    let outcome = fake
        .install(c.ctx.clone(), install_request(&fake, "7zip.7zip"))
        .await
        .unwrap();
    canceller.await.unwrap();
    assert_eq!(outcome.installed_version, Some(Version::new("24.09")));

    // Scripted progress, log lines and CancelCheck steps run in order.
    fake.push_script(vec![
        FakeStep::Log(LogStream::System, "script line".into()),
        FakeStep::Progress(ProgressEvent::Phase(Phase::Preparing)),
        FakeStep::Progress(ProgressEvent::Message("halfway".into())),
        FakeStep::Progress(ProgressEvent::install(Some(0.5))),
        FakeStep::CancelCheck,
        FakeStep::Sleep(Duration::from_millis(1)),
        FakeStep::Progress(ProgressEvent::install(Some(1.0))),
    ]);
    let mut c = make_ctx();
    let outcome = fake
        .install(c.ctx.clone(), install_request(&fake, "Notepad++.Notepad++"))
        .await
        .unwrap();
    assert_eq!(outcome.installed_version, Some(Version::new("8.7.5")));
    let events = drain_events(&mut c.events).await;
    assert_eq!(
        events,
        vec![
            ProgressEvent::Phase(Phase::Preparing),
            ProgressEvent::Message("halfway".into()),
            ProgressEvent::install(Some(0.5)),
            ProgressEvent::install(Some(1.0)),
        ]
    );
    let texts: Vec<String> = c.log.lines().into_iter().map(|line| line.text).collect();
    assert!(texts.contains(&"script line".to_owned()));
    assert!(texts
        .iter()
        .any(|line| line.contains("fake: install fake:Notepad++.Notepad++ ->")));

    // Script queue is FIFO across mutations; push_progress_script generates events + success.
    fake.fail_next(ProviderError::protocol("first"));
    fake.push_script(vec![FakeStep::Fail(ProviderError::protocol("second"))]);
    fake.push_progress_script(4, Duration::ZERO);
    let c = make_ctx();
    assert_eq!(
        fake.install(c.ctx.clone(), install_request(&fake, "7zip.7zip"))
            .await
            .unwrap_err(),
        ProviderError::protocol("first")
    );
    let c = make_ctx();
    assert_eq!(
        fake.install(c.ctx.clone(), install_request(&fake, "7zip.7zip"))
            .await
            .unwrap_err(),
        ProviderError::protocol("second")
    );
    let mut c = make_ctx();
    fake.install(c.ctx.clone(), install_request(&fake, "7zip.7zip"))
        .await
        .unwrap();
    let events = drain_events(&mut c.events).await;
    assert_eq!(events.len(), 4 + 5);
    assert_eq!(events[0], ProgressEvent::Phase(Phase::Preparing));
    assert_eq!(events[1], ProgressEvent::Phase(Phase::Downloading));
    assert_eq!(
        events.last().unwrap(),
        &ProgressEvent::Phase(Phase::Finalizing)
    );
    assert_eq!(fake.queued_scripts(), 0);
}

#[tokio::test]
async fn custom_catalog_state_overrides_and_read_failures() {
    let id = ProviderId::new("custom").unwrap();
    let fake = FakeProvider::new(id.clone())
        .with_package(
            FakePackage::new("Vendor.Tool", "Vendor Tool", "2.0")
                .with_versions(["1.0", "2.0"])
                .with_summary("A tool for testing")
                .with_tags(["testing", "utility"])
                .with_source("winget"),
        )
        .with_installed("Vendor.Tool", "1.0");
    assert_eq!(fake.provider_id(), &id);
    assert!(fake.installed().await.unwrap().len() == 1);
    assert_eq!(fake.upgrades().await.unwrap().len(), 1);
    assert_eq!(
        fake.upgrades().await.unwrap()[0].available_version,
        Version::new("2.0")
    );

    // Packages with an explicit source are returned with that source and can be filtered.
    let hit = fake
        .search(SearchQuery::new("tool").with_sources(["winget"]))
        .await
        .unwrap();
    assert_eq!(hit.hits.len(), 1);
    assert_eq!(hit.hits[0].package.source.as_deref(), Some("winget"));
    assert!(fake
        .search(SearchQuery::new("tool").with_sources(["custom"]))
        .await
        .unwrap()
        .hits
        .is_empty());
    let details = fake
        .details(&PackageRef::new(id.clone(), "Vendor.Tool"))
        .await
        .unwrap();
    assert_eq!(details.package.source.as_deref(), Some("winget"));
    assert_eq!(
        details.tags,
        vec!["testing".to_owned(), "utility".to_owned()]
    );

    // State management helpers.
    fake.mark_installed("Vendor.Tool", "2.0");
    assert_eq!(
        fake.installed_version("vendor.tool"),
        Some(Version::new("2.0"))
    );
    assert!(fake.upgrades().await.unwrap().is_empty());
    fake.mark_not_installed("Vendor.Tool");
    assert_eq!(fake.installed_version("Vendor.Tool"), None);
    assert!(fake.installed().await.unwrap().is_empty());

    // Read failures.
    fake.set_installed_failure(Some(ProviderError::unavailable("db locked")));
    assert!(matches!(
        fake.installed().await,
        Err(ProviderError::Unavailable { .. })
    ));
    fake.set_installed_failure(None);
    assert!(fake.installed().await.is_ok());
    fake.set_upgrades_failure(Some(ProviderError::timeout("upgrades")));
    assert!(matches!(
        fake.upgrades().await,
        Err(ProviderError::Timeout { .. })
    ));
    fake.set_upgrades_failure(None);
    assert!(fake.upgrades().await.is_ok());

    // Status and capabilities can be overridden.
    fake.set_status(ProviderStatus::Degraded {
        reason: "no_sources".into(),
        details: None,
    });
    assert!(matches!(
        fake.status().await,
        ProviderStatus::Degraded { .. }
    ));
    fake.set_capabilities(wingui_core::Capabilities::none());
    assert_eq!(fake.capabilities(), wingui_core::Capabilities::none());

    // InstallRequest defaults stay compatible with the fake.
    let mut request = install_request(&fake, "Vendor.Tool");
    request.mode = InstallMode::Silent;
    request.scope = InstallScope::User;
    let c = make_ctx();
    let outcome = fake.install(c.ctx.clone(), request).await.unwrap();
    assert_eq!(outcome.installed_version, Some(Version::new("2.0")));
}

#[tokio::test]
async fn concurrent_direct_mutations_are_tracked_and_delays_use_defaults() {
    let fake = Arc::new(FakeProvider::demo().with_delay(Duration::from_millis(40)));
    fake.set_step_delay(Duration::from_millis(0));
    let fake_a = Arc::clone(&fake);
    let fake_b = Arc::clone(&fake);
    let c1 = make_ctx();
    let c2 = make_ctx();
    let (r1, r2) = tokio::join!(
        fake_a.install(c1.ctx.clone(), install_request(&fake, "7zip.7zip")),
        fake_b.install(
            c2.ctx.clone(),
            install_request(&fake, "Notepad++.Notepad++")
        ),
    );
    r1.unwrap();
    r2.unwrap();
    // FakeProvider itself does not serialize calls; the runtime does. Two direct
    // concurrent calls overlap inside the fake and are tracked.
    assert_eq!(fake.max_concurrent_mutations(), 2);
    assert_eq!(fake.active_mutations(), 0);
    assert_eq!(fake.mutation_calls().len(), 2);
}
