//! T4.2 elevation broker tests with a scripted fake transport (no helper process, no UAC).

#[path = "../common/fake_helper.rs"]
mod fake;

use std::sync::Arc;
use std::time::Duration;

use fake::{FakeLaunch, FakeTransport, HandshakeMode, JobBehavior};
use helper_proto::{
    HelperError, InstallMode as WireInstallMode, OpOutcome as WireOutcome, OpSpec,
    ProgressEvent as WireProgress, Scope as WireScope,
};
use serde_json::json;
use tokio::sync::broadcast;
use wingui_core::{
    InstallMode, InstallRequest, InstallScope, JobId, PackageRef, Phase, ProviderId,
    UninstallRequest, UpgradeRequest, Version,
};
use wingui_runtime::{
    AppError, AppEvent, AppService, DataScope, ElevationConfig, EventEnvelope, ExecutionLane,
    HelperLaunchError, HelperState, InterruptReason, JobSnapshot, JobState, SubmitRequest,
    SubmitResult,
};
use wingui_testkit::{tempdir, wait_until, FakeProvider, TempDir};

const TIMEOUT: Duration = Duration::from_secs(10);
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

fn test_config() -> ElevationConfig {
    ElevationConfig {
        launch_timeout: Duration::from_millis(500),
        handshake_timeout: Duration::from_millis(500),
        accepted_timeout: Duration::from_millis(500),
        heartbeat_interval: Duration::from_secs(10),
        cancel_timeout: Duration::from_millis(500),
        shutdown_timeout: Duration::from_millis(500),
        ..ElevationConfig::default()
    }
}

fn package(id: &str) -> PackageRef {
    PackageRef::new(ProviderId::new("fake").unwrap(), id)
}

fn machine_install(id: &str) -> SubmitRequest {
    SubmitRequest::Install(InstallRequest {
        package: package(id),
        version: Some(Version::new("2.47.1")),
        scope: InstallScope::Machine,
        mode: InstallMode::Silent,
        install_location: Some(r"C:\Program Files\Git".into()),
        accept_package_agreements: true,
        skip_dependencies: true,
    })
}

struct TestApp {
    svc: AppService,
    fake: Arc<FakeProvider>,
    transport: Arc<FakeTransport>,
    events: broadcast::Receiver<EventEnvelope>,
    _dir: TempDir,
}

impl TestApp {
    async fn start(transport: Arc<FakeTransport>, config: ElevationConfig) -> Self {
        let dir = tempdir();
        let fake = Arc::new(FakeProvider::demo());
        let svc = AppService::builder(dir.path())
            .with_provider(fake.clone())
            .with_progress_interval(Duration::from_millis(1))
            .with_refresh_debounce(Duration::from_millis(10))
            .with_helper_transport(transport.clone())
            .with_elevation_config(config)
            .build()
            .expect("build service");
        let events = svc.subscribe();
        svc.start().await.expect("start service");
        Self {
            svc,
            fake,
            transport,
            events,
            _dir: dir,
        }
    }

    async fn submit(&self, request: SubmitRequest) -> SubmitResult {
        self.svc.submit(request).await.expect("submit job")
    }

    async fn wait_idle(&self) {
        tokio::time::timeout(TIMEOUT, self.svc.wait_idle())
            .await
            .expect("wait_idle timed out");
    }

    async fn wait_job(&self, id: JobId, predicate: impl Fn(&JobSnapshot) -> bool) -> JobSnapshot {
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            if let Ok(snapshot) = self.svc.get_job(id).await {
                if predicate(&snapshot) {
                    return snapshot;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for job {id} state"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn drain_events(&mut self) -> Vec<EventEnvelope> {
        let mut events = Vec::new();
        while let Ok(envelope) = self.events.try_recv() {
            events.push(envelope);
        }
        events
    }

    async fn collect_until(
        &mut self,
        mut predicate: impl FnMut(&[EventEnvelope]) -> bool,
    ) -> Vec<EventEnvelope> {
        let mut collected = Vec::new();
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            while let Ok(envelope) = self.events.try_recv() {
                collected.push(envelope);
            }
            if predicate(&collected) {
                return collected;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out collecting events ({} collected)",
                collected.len()
            );
            match tokio::time::timeout(remaining.min(Duration::from_millis(50)), self.events.recv())
                .await
            {
                Ok(Ok(envelope)) => collected.push(envelope),
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    panic!("event bus closed while collecting events")
                }
                Err(_) => {}
            }
        }
    }
}

fn job_transitions(events: &[EventEnvelope], id: JobId) -> Vec<JobState> {
    let mut states = Vec::new();
    for envelope in events {
        if let AppEvent::JobUpdated(job) = &envelope.event {
            if job.id == id && states.last() != Some(&job.state) {
                states.push(job.state.clone());
            }
        }
    }
    states
}

fn helper_state_changes(events: &[EventEnvelope]) -> Vec<HelperState> {
    events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            AppEvent::HelperStateChanged(state) => Some(state.clone()),
            _ => None,
        })
        .collect()
}

fn data_scopes(events: &[EventEnvelope]) -> Vec<DataScope> {
    events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            AppEvent::DataChanged { scope } => Some(*scope),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn local_scoped_jobs_never_touch_the_helper() {
    let transport = Arc::new(FakeTransport::new());
    let mut app = TestApp::start(transport.clone(), test_config()).await;
    assert_eq!(app.svc.helper_state(), HelperState::Inactive);
    assert_eq!(app.svc.snapshot().helper_state, HelperState::Inactive);

    let mut install = InstallRequest::new(package("Notepad++.Notepad++"));
    install.scope = InstallScope::User;
    let job1 = app.submit(SubmitRequest::Install(install)).await.job;
    assert_eq!(job1.execution, ExecutionLane::Local);
    app.wait_idle().await;

    let mut uninstall = UninstallRequest::new(package("Git.Git"));
    uninstall.scope = InstallScope::Any;
    let job2 = app.submit(SubmitRequest::Uninstall(uninstall)).await.job;
    assert_eq!(job2.execution, ExecutionLane::Local);
    app.wait_idle().await;

    let mut upgrade = UpgradeRequest::new(package("Microsoft.VisualStudioCode"));
    upgrade.scope = InstallScope::User;
    let job3 = app.submit(SubmitRequest::Upgrade(upgrade)).await.job;
    assert_eq!(job3.execution, ExecutionLane::Local);
    app.wait_idle().await;

    for (id, expected) in [
        (job1.id, JobState::Succeeded),
        (job2.id, JobState::Succeeded),
        (job3.id, JobState::Succeeded),
    ] {
        let done = app.svc.get_job(id).await.unwrap();
        assert_eq!(done.state, expected, "job {id}");
    }
    assert_eq!(app.transport.launch_count(), 0);
    assert_eq!(app.fake.mutation_calls().len(), 3);
    assert_eq!(app.svc.helper_state(), HelperState::Inactive);
    let events = app.drain_events();
    assert!(helper_state_changes(&events).is_empty());
    for id in [job1.id, job2.id, job3.id] {
        assert_eq!(
            job_transitions(&events, id),
            vec![JobState::Queued, JobState::Running, JobState::Succeeded]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn machine_scope_jobs_route_to_helper_reuse_connection_and_map_opspecs() {
    let transport = Arc::new(FakeTransport::with_launches([FakeLaunch::success()
        .job(JobBehavior::success())
        .job(JobBehavior::success())
        .job(JobBehavior::success())]));
    let mut app = TestApp::start(transport.clone(), test_config()).await;

    let install = InstallRequest {
        package: package("Notepad++.Notepad++"),
        version: Some(Version::new("8.7.5")),
        scope: InstallScope::Machine,
        mode: InstallMode::Silent,
        install_location: Some(r"C:\Program Files\Notepad++".into()),
        accept_package_agreements: true,
        skip_dependencies: true,
    };
    let job1 = app.submit(SubmitRequest::Install(install)).await.job;
    assert_eq!(job1.execution, ExecutionLane::Elevated);
    assert_eq!(job1.state, JobState::Queued);
    app.wait_idle().await;
    let done1 = app.svc.get_job(job1.id).await.unwrap();
    assert_eq!(done1.state, JobState::Succeeded);
    assert_eq!(done1.execution, ExecutionLane::Elevated);

    let uninstall = UninstallRequest {
        package: package("Mozilla.Firefox"),
        scope: InstallScope::Machine,
        mode: InstallMode::Interactive,
    };
    let job2 = app.submit(SubmitRequest::Uninstall(uninstall)).await.job;
    assert_eq!(job2.execution, ExecutionLane::Elevated);
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job2.id).await.unwrap().state,
        JobState::Succeeded
    );

    let upgrade = UpgradeRequest {
        package: package("Git.Git"),
        version: Some(Version::new("2.48.0")),
        scope: InstallScope::Machine,
        mode: InstallMode::Default,
        accept_package_agreements: true,
        skip_dependencies: true,
    };
    let job3 = app.submit(SubmitRequest::Upgrade(upgrade)).await.job;
    assert_eq!(job3.execution, ExecutionLane::Elevated);
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job3.id).await.unwrap().state,
        JobState::Succeeded
    );

    assert_eq!(
        transport.launch_count(),
        1,
        "connection is reused across jobs"
    );
    let requests = transport.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(
        requests[0],
        (
            "install".to_owned(),
            job1.id.as_uuid(),
            OpSpec {
                provider: "fake".into(),
                id: "Notepad++.Notepad++".into(),
                source: None,
                version: Some("8.7.5".into()),
                scope: WireScope::Machine,
                mode: WireInstallMode::Silent,
                install_location: Some(r"C:\Program Files\Notepad++".into()),
                accept_package_agreements: true,
                skip_dependencies: true,
            }
        )
    );
    assert_eq!(
        requests[1],
        (
            "uninstall".to_owned(),
            job2.id.as_uuid(),
            OpSpec {
                provider: "fake".into(),
                id: "Mozilla.Firefox".into(),
                source: None,
                version: None,
                scope: WireScope::Machine,
                mode: WireInstallMode::Interactive,
                install_location: None,
                accept_package_agreements: false,
                skip_dependencies: false,
            }
        )
    );
    assert_eq!(
        requests[2],
        (
            "upgrade".to_owned(),
            job3.id.as_uuid(),
            OpSpec {
                provider: "fake".into(),
                id: "Git.Git".into(),
                source: None,
                version: Some("2.48.0".into()),
                scope: WireScope::Machine,
                mode: WireInstallMode::Default,
                install_location: None,
                accept_package_agreements: true,
                skip_dependencies: true,
            }
        )
    );
    assert!(
        app.fake.mutation_calls().is_empty(),
        "provider mutations must not run locally for elevated jobs"
    );
    let launch = &transport.launches()[0];
    assert!(launch
        .pipe_name
        .starts_with(&format!("win-package-hub-helper-{}-", std::process::id())));
    assert_eq!(launch.nonce.len(), 64);
    assert_eq!(launch.app_version, APP_VERSION);
    assert!(
        launch.client_sid.starts_with("S-1-"),
        "sid: {}",
        launch.client_sid
    );
    assert_eq!(launch.connect_timeout, Duration::from_millis(500));

    match app.svc.helper_state() {
        HelperState::Active {
            version,
            winget_version,
            pid,
        } => {
            assert_eq!(version, APP_VERSION);
            assert_eq!(winget_version.as_deref(), Some("1.9.25200"));
            assert!(pid.is_some());
        }
        other => panic!("unexpected helper state: {other:?}"),
    }
    assert_eq!(app.svc.snapshot().helper_state, app.svc.helper_state());

    let events = app.drain_events();
    for id in [job1.id, job2.id, job3.id] {
        assert_eq!(
            job_transitions(&events, id),
            vec![
                JobState::Queued,
                JobState::WaitingForElevation,
                JobState::Running,
                JobState::Succeeded
            ],
            "job {id}"
        );
    }
    let changes = helper_state_changes(&events);
    assert_eq!(changes.first(), Some(&HelperState::Starting));
    assert_eq!(
        changes.len(),
        2,
        "one Starting and one Active for three jobs"
    );
    assert!(matches!(
        changes.last(),
        Some(HelperState::Active { version, winget_version, pid: Some(_) })
            if version == APP_VERSION && winget_version.as_deref() == Some("1.9.25200")
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn elevated_install_forwards_progress_and_logs_and_refreshes_lists() {
    let behavior = JobBehavior::success()
        .with_progress(vec![
            WireProgress::Phase {
                phase: "downloading".into(),
            },
            WireProgress::Download {
                bytes: 50,
                total: Some(100),
                fraction: Some(0.5),
            },
            WireProgress::Phase {
                phase: "installing".into(),
            },
            WireProgress::Install {
                fraction: Some(0.75),
            },
            WireProgress::Message {
                text: "almost done".into(),
            },
        ])
        .with_logs(&[
            "[stdout] hello from installer",
            "[stderr] oops from installer",
            "[system] provider note",
        ])
        .with_outcome(WireOutcome {
            installed_version: Some("2.47.1".into()),
            reboot_required: true,
            already_satisfied: false,
            message: Some("installed".into()),
        });
    let transport = Arc::new(FakeTransport::with_launches([
        FakeLaunch::success().job(behavior)
    ]));
    let mut app = TestApp::start(transport.clone(), test_config()).await;
    let job = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_idle().await;

    let done = app.svc.get_job(job.id).await.unwrap();
    assert_eq!(done.state, JobState::Succeeded);
    assert_eq!(done.execution, ExecutionLane::Elevated);
    assert!(done.error.is_none());
    let outcome = done.outcome.clone().expect("outcome");
    assert_eq!(outcome.installed_version, Some(Version::new("2.47.1")));
    assert!(outcome.reboot_required);
    assert!(!outcome.already_satisfied);
    assert_eq!(outcome.message.as_deref(), Some("installed"));

    assert_eq!(done.progress.phase, Some(Phase::Installing));
    assert_eq!(done.progress.fraction, Some(0.75));
    assert_eq!(done.progress.message.as_deref(), Some("almost done"));
    assert_eq!(done.progress.bytes, None);
    assert_eq!(done.progress.total, None);

    let log = app.svc.get_job_log(job.id, None).await.unwrap();
    assert!(
        log.contains("[system] job started: Install fake:Notepad++.Notepad++"),
        "{log}"
    );
    assert!(log.contains("[system] elevated helper requested"), "{log}");
    assert!(log.contains("[stdout] hello from installer"), "{log}");
    assert!(log.contains("[stderr] oops from installer"), "{log}");
    assert!(log.contains("[system] provider note"), "{log}");
    assert!(!log.contains("[stdout] [stdout]"), "{log}");
    assert_eq!(log.matches("hello from installer").count(), 1);
    assert!(
        log.contains("job succeeded: Install fake:Notepad++.Notepad++"),
        "{log}"
    );
    assert!(log.contains("installed_version=2.47.1"), "{log}");
    assert!(log.contains("reboot_required=true"), "{log}");

    let events = app
        .collect_until(|events| {
            let scopes = data_scopes(events);
            scopes.contains(&DataScope::Installed) && scopes.contains(&DataScope::Upgrades)
        })
        .await;
    let scopes = data_scopes(&events);
    assert!(scopes.contains(&DataScope::History), "scopes: {scopes:?}");
    assert!(scopes.contains(&DataScope::Installed), "scopes: {scopes:?}");
    assert!(scopes.contains(&DataScope::Upgrades), "scopes: {scopes:?}");
    assert_eq!(
        job_transitions(&events, job.id),
        vec![
            JobState::Queued,
            JobState::WaitingForElevation,
            JobState::Running,
            JobState::Succeeded
        ]
    );
    let changes = helper_state_changes(&events);
    assert_eq!(changes.first(), Some(&HelperState::Starting));
    assert!(matches!(changes.last(), Some(HelperState::Active { .. })));
    let state_seqs: Vec<u64> = events
        .iter()
        .filter(|envelope| matches!(envelope.event, AppEvent::HelperStateChanged(_)))
        .map(|envelope| envelope.seq)
        .collect();
    assert!(state_seqs.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(events.windows(2).all(|pair| pair[0].seq < pair[1].seq));
}

#[tokio::test(flavor = "multi_thread")]
async fn helper_terminal_error_maps_to_failed_job_and_keeps_connection() {
    let error = HelperError::new("installer_failed", "msi failed with 1603", false)
        .with_details(json!({"installer_failed": {"exit_code": 1603, "message": "msi failed"}}));
    let transport = Arc::new(FakeTransport::with_launches([FakeLaunch::success()
        .job(JobBehavior::error(error).with_logs(&["[stderr] fatal"]))
        .job(JobBehavior::success())]));
    let mut app = TestApp::start(transport.clone(), test_config()).await;
    let job1 = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_idle().await;

    let done = app.svc.get_job(job1.id).await.unwrap();
    assert_eq!(done.state, JobState::Failed);
    let err = done.error.clone().expect("job error");
    assert_eq!(err.code, "installer_failed");
    assert_eq!(err.message, "msi failed with 1603");
    assert!(!err.retryable);
    assert_eq!(
        err.details.as_ref().unwrap()["installer_failed"]["exit_code"],
        1603
    );
    assert!(matches!(
        app.svc.retry_job(job1.id).await,
        Err(AppError::NotRetryable(_))
    ));
    assert!(
        app.svc.helper_state().is_active(),
        "helper stays active on terminal error"
    );
    assert!(!transport.process(0).terminated());
    let log = app.svc.get_job_log(job1.id, None).await.unwrap();
    assert!(log.contains("[stderr] fatal"), "{log}");
    assert!(
        log.contains("job failed [installer_failed]: msi failed with 1603"),
        "{log}"
    );

    let job2 = app.submit(machine_install("Git.Git")).await.job;
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job2.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(
        transport.launch_count(),
        1,
        "connection is reused after helper error"
    );
    let events = app.drain_events();
    assert_eq!(
        job_transitions(&events, job1.id),
        vec![
            JobState::Queued,
            JobState::WaitingForElevation,
            JobState::Running,
            JobState::Failed
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn helper_rejection_before_accept_maps_busy_and_invalid_request() {
    // busy: drops the connection, retryable, retry launches a new helper.
    let transport = Arc::new(FakeTransport::with_launches([
        FakeLaunch::success().job(JobBehavior::reject(HelperError::new(
            "busy",
            "another job is already active",
            true,
        ))),
        FakeLaunch::success(),
    ]));
    let mut app = TestApp::start(transport.clone(), test_config()).await;
    let job1 = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_idle().await;
    let done1 = app.svc.get_job(job1.id).await.unwrap();
    assert_eq!(done1.state, JobState::Failed);
    let err = done1.error.clone().unwrap();
    assert_eq!(err.code, "helper_busy");
    assert!(err.retryable);
    assert!(matches!(
        app.svc.helper_state(),
        HelperState::Unavailable { ref code, .. } if code == "helper_busy"
    ));
    assert!(transport.process(0).terminated());

    let retried = app
        .svc
        .retry_job(job1.id)
        .await
        .expect("helper_busy is retryable");
    assert_ne!(retried.job.id, job1.id);
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(retried.job.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(transport.launch_count(), 2);
    assert!(app.svc.helper_state().is_active());
    let events = app.drain_events();
    assert_eq!(
        job_transitions(&events, job1.id),
        vec![
            JobState::Queued,
            JobState::WaitingForElevation,
            JobState::Failed
        ]
    );
    assert!(helper_state_changes(&events).iter().any(
        |state| matches!(state, HelperState::Unavailable { code, .. } if code == "helper_busy")
    ));
    app.svc.shutdown().await;

    // invalid_request: keeps the connection, non-retryable, next job reuses it.
    let transport = Arc::new(FakeTransport::with_launches([FakeLaunch::success()
        .job(JobBehavior::reject(HelperError::new(
            "invalid_request",
            "bad spec",
            false,
        )))
        .job(JobBehavior::success())]));
    let app = TestApp::start(transport.clone(), test_config()).await;
    let job1 = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_idle().await;
    let done1 = app.svc.get_job(job1.id).await.unwrap();
    assert_eq!(done1.state, JobState::Failed);
    let err = done1.error.clone().unwrap();
    assert_eq!(err.code, "invalid_request");
    assert_eq!(err.message, "bad spec");
    assert!(!err.retryable);
    assert!(app.svc.helper_state().is_active());
    assert!(!transport.process(0).terminated());
    let job2 = app.submit(machine_install("Git.Git")).await.job;
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job2.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(transport.launch_count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_running_elevated_job_sends_cancel_and_reuses_connection() {
    let transport = Arc::new(FakeTransport::with_launches([FakeLaunch::success()
        .job(JobBehavior::success_with_delay(Duration::from_secs(5)))
        .job(JobBehavior::success())]));
    let mut app = TestApp::start(transport.clone(), test_config()).await;
    let job1 = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_job(job1.id, |job| job.state == JobState::Running)
        .await;
    let cancelling = app.svc.cancel_job(job1.id).await.unwrap();
    assert_eq!(cancelling.state, JobState::Cancelling);
    app.wait_idle().await;
    let done = app.svc.get_job(job1.id).await.unwrap();
    assert_eq!(done.state, JobState::Cancelled);
    assert!(done.error.is_none());
    assert_eq!(transport.cancels(), vec![job1.id.as_uuid()]);
    assert!(app.svc.helper_state().is_active());
    assert!(!transport.process(0).terminated());
    let log = app.svc.get_job_log(job1.id, None).await.unwrap();
    assert!(
        log.contains("job cancelled: Install fake:Notepad++.Notepad++"),
        "{log}"
    );

    let job2 = app.submit(machine_install("Git.Git")).await.job;
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job2.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(transport.launch_count(), 1);
    let events = app.drain_events();
    assert_eq!(
        job_transitions(&events, job1.id),
        vec![
            JobState::Queued,
            JobState::WaitingForElevation,
            JobState::Running,
            JobState::Cancelling,
            JobState::Cancelled
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_queued_elevated_job_never_launches_helper_for_it() {
    let transport = Arc::new(FakeTransport::with_launches([FakeLaunch::success()
        .job(JobBehavior::success_with_delay(Duration::from_millis(200)))
        .job(JobBehavior::success())]));
    let mut app = TestApp::start(transport.clone(), test_config()).await;
    let job1 = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_job(job1.id, |job| job.state == JobState::Running)
        .await;
    let job2 = app.submit(machine_install("Git.Git")).await.job;
    assert_eq!(job2.state, JobState::Queued);
    assert_eq!(job2.execution, ExecutionLane::Elevated);
    let cancelled = app.svc.cancel_job(job2.id).await.unwrap();
    assert_eq!(cancelled.state, JobState::Cancelled);
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job1.id).await.unwrap().state,
        JobState::Succeeded
    );
    let done2 = app.svc.get_job(job2.id).await.unwrap();
    assert_eq!(done2.state, JobState::Cancelled);
    assert!(done2.error.is_none());
    assert_eq!(transport.launch_count(), 1);
    assert_eq!(transport.requests().len(), 1);
    let events = app.drain_events();
    assert_eq!(
        job_transitions(&events, job2.id),
        vec![JobState::Queued, JobState::Cancelled]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_while_waiting_for_elevation_terminates_a_late_helper() {
    let transport = Arc::new(FakeTransport::with_launches([FakeLaunch::success()
        .launch_delay(Duration::from_millis(150))
        .job(JobBehavior::success())]));
    let mut app = TestApp::start(transport.clone(), test_config()).await;
    let job = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    assert!(
        wait_until(TIMEOUT, || async {
            transport.launch_count() == 1
                && app
                    .svc
                    .get_job(job.id)
                    .await
                    .map(|snapshot| snapshot.state == JobState::WaitingForElevation)
                    .unwrap_or(false)
        })
        .await,
        "job must reach WaitingForElevation while launch is delayed"
    );
    let cancelling = app.svc.cancel_job(job.id).await.unwrap();
    assert_eq!(cancelling.state, JobState::Cancelling);
    app.wait_idle().await;
    let done = app.svc.get_job(job.id).await.unwrap();
    assert_eq!(done.state, JobState::Cancelled);
    assert!(done.error.is_none());
    assert!(
        wait_until(TIMEOUT, || async {
            transport.process_count() == 1 && transport.process(0).terminated()
        })
        .await,
        "a helper connection completed after cancellation must be terminated"
    );
    assert_eq!(app.svc.snapshot().helper_state, HelperState::Inactive);
    assert!(
        transport.requests().is_empty(),
        "no job request may be sent after cancellation during launch"
    );
    let events = app.drain_events();
    assert_eq!(
        job_transitions(&events, job.id),
        vec![
            JobState::Queued,
            JobState::WaitingForElevation,
            JobState::Cancelling,
            JobState::Cancelled
        ]
    );
    let changes = helper_state_changes(&events);
    assert_eq!(
        changes,
        vec![HelperState::Starting, HelperState::Inactive],
        "cancel during launch resets the helper state"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn uac_declined_maps_to_helper_uac_declined_and_next_job_relaunches() {
    let transport = Arc::new(FakeTransport::with_launches([
        FakeLaunch::launch_error(HelperLaunchError::Cancelled),
        FakeLaunch::success(),
    ]));
    let mut app = TestApp::start(transport.clone(), test_config()).await;
    let job1 = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_idle().await;
    let done1 = app.svc.get_job(job1.id).await.unwrap();
    assert_eq!(done1.state, JobState::Failed);
    let err = done1.error.clone().unwrap();
    assert_eq!(err.code, "helper_uac_declined");
    assert!(!err.retryable);
    assert!(matches!(
        app.svc.helper_state(),
        HelperState::Unavailable { ref code, .. } if code == "helper_uac_declined"
    ));
    assert_eq!(transport.process_count(), 0);
    assert!(matches!(
        app.svc.retry_job(job1.id).await,
        Err(AppError::NotRetryable(_))
    ));
    let log = app.svc.get_job_log(job1.id, None).await.unwrap();
    assert!(log.contains("job failed [helper_uac_declined]"), "{log}");

    let job2 = app.submit(machine_install("Git.Git")).await.job;
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job2.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(transport.launch_count(), 2);
    assert!(app.svc.helper_state().is_active());
    let events = app.drain_events();
    assert_eq!(
        job_transitions(&events, job1.id),
        vec![
            JobState::Queued,
            JobState::WaitingForElevation,
            JobState::Failed
        ]
    );
    let changes = helper_state_changes(&events);
    assert_eq!(
        changes
            .iter()
            .filter(|state| matches!(state, HelperState::Starting))
            .count(),
        2
    );
    assert!(changes
        .iter()
        .any(|state| matches!(state, HelperState::Unavailable { code, .. } if code == "helper_uac_declined")));
    assert!(changes.last().is_some_and(HelperState::is_active));
}

#[tokio::test(flavor = "multi_thread")]
async fn launch_failures_map_to_helper_error_codes() {
    let cases = [
        (
            HelperLaunchError::NotFound(r"C:\win-package-hub\win-package-hub-helper.exe".into()),
            "helper_not_found",
            false,
        ),
        (
            HelperLaunchError::LaunchFailed("ShellExecuteExW failed".into()),
            "helper_launch_failed",
            true,
        ),
        (
            HelperLaunchError::ConnectTimeout("pipe".into()),
            "helper_connect_timeout",
            true,
        ),
        (
            HelperLaunchError::Other("access denied".into()),
            "helper_launch_failed",
            true,
        ),
    ];
    for (launch_error, expected_code, retryable) in cases {
        let transport = Arc::new(FakeTransport::with_launches([FakeLaunch::launch_error(
            launch_error.clone(),
        )]));
        let app = TestApp::start(transport.clone(), test_config()).await;
        let job = app.submit(machine_install("Notepad++.Notepad++")).await.job;
        app.wait_idle().await;
        let done = app.svc.get_job(job.id).await.unwrap();
        assert_eq!(done.state, JobState::Failed, "case {launch_error:?}");
        let err = done.error.clone().unwrap();
        assert_eq!(err.code, expected_code, "case {launch_error:?}");
        assert_eq!(err.retryable, retryable, "case {launch_error:?}");
        let state = app.svc.snapshot().helper_state;
        assert!(
            matches!(state, HelperState::Unavailable { ref code, .. } if code == expected_code),
            "case {launch_error:?}: {state:?}"
        );
        assert_eq!(transport.process_count(), 0);
        app.svc.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_timeout_is_retryable_and_retry_launches_again() {
    let transport = Arc::new(FakeTransport::with_launches([
        FakeLaunch::launch_error(HelperLaunchError::ConnectTimeout("pipe".into())),
        FakeLaunch::success(),
    ]));
    let app = TestApp::start(transport.clone(), test_config()).await;
    let job = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_idle().await;
    let done = app.svc.get_job(job.id).await.unwrap();
    assert_eq!(done.state, JobState::Failed);
    let err = done.error.clone().unwrap();
    assert_eq!(err.code, "helper_connect_timeout");
    assert!(err.retryable);
    let retried = app
        .svc
        .retry_job(job.id)
        .await
        .expect("helper_connect_timeout is retryable");
    assert_ne!(retried.job.id, job.id);
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(retried.job.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(transport.launch_count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn handshake_mismatch_terminates_helper_and_fails_job() {
    let cases = [
        (HandshakeMode::WrongVersion, "helper_version_mismatch"),
        (HandshakeMode::WrongProtocol, "helper_protocol_error"),
        (
            HandshakeMode::Error(HelperError::new(
                "version_mismatch",
                "app version mismatch",
                false,
            )),
            "helper_version_mismatch",
        ),
        (
            HandshakeMode::Error(HelperError::new(
                "protocol_mismatch",
                "protocol mismatch",
                false,
            )),
            "helper_protocol_error",
        ),
        (
            HandshakeMode::Error(HelperError::new("bad_nonce", "bad nonce", false)),
            "helper_handshake_failed",
        ),
    ];
    for (mode, expected_code) in cases {
        let transport = Arc::new(FakeTransport::with_launches([
            FakeLaunch::success().handshake(mode.clone())
        ]));
        let mut app = TestApp::start(transport.clone(), test_config()).await;
        let job = app.submit(machine_install("Notepad++.Notepad++")).await.job;
        app.wait_idle().await;
        let done = app.svc.get_job(job.id).await.unwrap();
        assert_eq!(done.state, JobState::Failed, "mode {mode:?}");
        let err = done.error.clone().unwrap();
        assert_eq!(err.code, expected_code, "mode {mode:?}");
        assert!(!err.retryable, "mode {mode:?}");
        assert!(
            transport.process(0).terminated(),
            "helper process must be terminated for {mode:?}"
        );
        assert!(
            matches!(app.svc.helper_state(), HelperState::Unavailable { ref code, .. } if code == expected_code),
            "mode {mode:?}: {:?}",
            app.svc.helper_state()
        );
        assert!(matches!(
            app.svc.retry_job(job.id).await,
            Err(AppError::NotRetryable(_))
        ));
        let events = app.drain_events();
        assert_eq!(
            job_transitions(&events, job.id),
            vec![
                JobState::Queued,
                JobState::WaitingForElevation,
                JobState::Failed
            ],
            "mode {mode:?}"
        );
        app.svc.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn accepted_timeout_fails_job_and_terminates_helper() {
    let mut config = test_config();
    config.accepted_timeout = Duration::from_millis(60);
    config.heartbeat_interval = Duration::from_millis(20);
    let transport = Arc::new(FakeTransport::with_launches([
        FakeLaunch::success().job(JobBehavior::hang_accepted())
    ]));
    let mut app = TestApp::start(transport.clone(), config).await;
    let job = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_idle().await;
    let done = app.svc.get_job(job.id).await.unwrap();
    assert_eq!(done.state, JobState::Failed);
    let err = done.error.clone().unwrap();
    assert_eq!(err.code, "helper_timeout");
    assert!(err.retryable);
    assert!(transport.process(0).terminated());
    assert!(matches!(
        app.svc.helper_state(),
        HelperState::Unavailable { ref code, .. } if code == "helper_timeout"
    ));
    assert!(
        transport.pings() >= 1,
        "heartbeat pings while waiting for Accepted"
    );
    let events = app.drain_events();
    assert_eq!(
        job_transitions(&events, job.id),
        vec![
            JobState::Queued,
            JobState::WaitingForElevation,
            JobState::Failed
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn helper_lost_interrupts_job_refreshes_lists_and_next_job_relaunches() {
    let transport = Arc::new(FakeTransport::with_launches([
        FakeLaunch::success().job(JobBehavior::lost_after(Duration::from_millis(30))),
        FakeLaunch::success(),
    ]));
    let mut app = TestApp::start(transport.clone(), test_config()).await;
    let job1 = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_idle().await;
    let done1 = app.svc.get_job(job1.id).await.unwrap();
    assert_eq!(
        done1.state,
        JobState::Interrupted {
            reason: InterruptReason::HelperLost
        }
    );
    let err = done1.error.clone().unwrap();
    assert_eq!(err.code, "interrupted.helper_lost");
    assert!(!err.retryable);
    assert!(matches!(
        app.svc.retry_job(job1.id).await,
        Err(AppError::NotRetryable(_))
    ));
    assert!(matches!(
        app.svc.helper_state(),
        HelperState::Unavailable { ref code, .. } if code == "helper_lost"
    ));
    let log = app.svc.get_job_log(job1.id, None).await.unwrap();
    assert!(
        log.contains("job interrupted [interrupted.helper_lost]"),
        "{log}"
    );

    let events = app
        .collect_until(|events| {
            let scopes = data_scopes(events);
            scopes.contains(&DataScope::History)
                && scopes.contains(&DataScope::Installed)
                && scopes.contains(&DataScope::Upgrades)
        })
        .await;
    let scopes = data_scopes(&events);
    assert!(scopes.contains(&DataScope::History), "scopes: {scopes:?}");
    assert!(scopes.contains(&DataScope::Installed), "scopes: {scopes:?}");
    assert!(scopes.contains(&DataScope::Upgrades), "scopes: {scopes:?}");
    assert_eq!(
        job_transitions(&events, job1.id),
        vec![
            JobState::Queued,
            JobState::WaitingForElevation,
            JobState::Running,
            JobState::Interrupted {
                reason: InterruptReason::HelperLost
            }
        ]
    );
    assert!(helper_state_changes(&events).iter().any(
        |state| matches!(state, HelperState::Unavailable { code, .. } if code == "helper_lost")
    ));

    let job2 = app.submit(machine_install("Git.Git")).await.job;
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job2.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(
        transport.launch_count(),
        2,
        "next job relaunches the helper"
    );
    assert!(app.svc.helper_state().is_active());
}

#[tokio::test(flavor = "multi_thread")]
async fn heartbeat_sends_pings_while_job_runs_and_stops_afterwards() {
    let mut config = test_config();
    config.heartbeat_interval = Duration::from_millis(20);
    let transport =
        Arc::new(FakeTransport::with_launches([FakeLaunch::success().job(
            JobBehavior::success_with_delay(Duration::from_millis(120)),
        )]));
    let app = TestApp::start(transport.clone(), config).await;
    let job = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job.id).await.unwrap().state,
        JobState::Succeeded
    );
    let pings = transport.pings();
    assert!(
        pings >= 2,
        "expected at least 2 pings during 120 ms job, got {pings}"
    );
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(transport.pings(), pings, "heartbeat stops between jobs");
    assert!(app.svc.helper_state().is_active());
}

#[tokio::test(flavor = "multi_thread")]
async fn helper_stop_and_restart_shutdown_helper_and_relaunch_lazily() {
    let transport = Arc::new(FakeTransport::with_launches([
        FakeLaunch::success(),
        FakeLaunch::success(),
        FakeLaunch::success(),
    ]));
    let mut app = TestApp::start(transport.clone(), test_config()).await;
    assert_eq!(app.svc.helper_state(), HelperState::Inactive);

    let job1 = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job1.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert!(app.svc.helper_state().is_active());
    assert_eq!(transport.launch_count(), 1);

    let state = app.svc.helper_stop().await.expect("stop helper");
    assert_eq!(state, HelperState::Inactive);
    assert_eq!(transport.shutdowns(), 1);
    assert!(transport.process(0).exited());
    assert!(
        !transport.process(0).terminated(),
        "idle helper exits gracefully on Shutdown"
    );
    // Stopping an inactive helper is a no-op.
    assert_eq!(app.svc.helper_stop().await.unwrap(), HelperState::Inactive);
    assert_eq!(transport.shutdowns(), 1);

    let job2 = app.submit(machine_install("Git.Git")).await.job;
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job2.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(transport.launch_count(), 2);
    assert!(app.svc.helper_state().is_active());

    let state = app.svc.helper_restart().await.expect("restart helper");
    assert_eq!(state, HelperState::Inactive);
    assert_eq!(transport.shutdowns(), 2);
    assert!(transport.process(1).exited());
    // Restarting when already stopped does not launch anything.
    assert_eq!(
        app.svc.helper_restart().await.unwrap(),
        HelperState::Inactive
    );
    assert_eq!(transport.shutdowns(), 2);
    assert_eq!(transport.launch_count(), 2);

    let job3 = app
        .submit(machine_install("Microsoft.VisualStudioCode"))
        .await
        .job;
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job3.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(transport.launch_count(), 3);

    let events = app.drain_events();
    let changes = helper_state_changes(&events);
    assert_eq!(
        changes
            .iter()
            .filter(|state| matches!(state, HelperState::Starting))
            .count(),
        3
    );
    assert!(
        changes
            .iter()
            .filter(|state| **state == HelperState::Inactive)
            .count()
            >= 2
    );
    assert!(changes.last().is_some_and(HelperState::is_active));
}

#[tokio::test(flavor = "multi_thread")]
async fn helper_stop_and_restart_are_rejected_while_a_job_is_active() {
    let transport =
        Arc::new(FakeTransport::with_launches([FakeLaunch::success().job(
            JobBehavior::success_with_delay(Duration::from_millis(150)),
        )]));
    let app = TestApp::start(transport.clone(), test_config()).await;
    let job = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_job(job.id, |job| job.state == JobState::Running)
        .await;
    let err = app.svc.helper_stop().await.unwrap_err();
    assert!(matches!(err, AppError::Conflict(_)));
    assert_eq!(err.code(), "conflict");
    let err = app.svc.helper_restart().await.unwrap_err();
    assert!(matches!(err, AppError::Conflict(_)));
    assert_eq!(err.code(), "conflict");
    app.wait_idle().await;
    assert_eq!(
        app.svc.get_job(job.id).await.unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(app.svc.helper_stop().await.unwrap(), HelperState::Inactive);
}

#[tokio::test(flavor = "multi_thread")]
async fn service_shutdown_interrupts_active_elevated_job_and_stops_helper() {
    let transport = Arc::new(FakeTransport::with_launches([
        FakeLaunch::success().job(JobBehavior::success_with_delay(Duration::from_secs(5)))
    ]));
    let app = TestApp::start(transport.clone(), test_config()).await;
    let job = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_job(job.id, |job| job.state == JobState::Running)
        .await;
    tokio::time::timeout(TIMEOUT, app.svc.shutdown())
        .await
        .expect("shutdown must not hang");
    let done = app.svc.get_job(job.id).await.unwrap();
    assert_eq!(
        done.state,
        JobState::Interrupted {
            reason: InterruptReason::AppExit
        }
    );
    assert_eq!(done.error.unwrap().code, "interrupted.app_exit");
    assert_eq!(app.svc.helper_state(), HelperState::Inactive);
    assert!(transport.shutdowns() >= 1 || transport.process(0).terminated());
    assert!(transport.process(0).exited());
    // Idempotent.
    tokio::time::timeout(TIMEOUT, app.svc.shutdown())
        .await
        .expect("second shutdown must not hang");
}

#[tokio::test(flavor = "multi_thread")]
async fn service_shutdown_aborts_stuck_helper_job_and_terminates_helper() {
    let mut config = test_config();
    config.cancel_timeout = Duration::from_secs(5);
    let transport = Arc::new(FakeTransport::with_launches([
        FakeLaunch::success().job(JobBehavior::stuck_after_accept())
    ]));
    let app = TestApp::start(transport.clone(), config).await;
    let job = app.submit(machine_install("Notepad++.Notepad++")).await.job;
    app.wait_job(job.id, |job| job.state == JobState::Running)
        .await;
    tokio::time::timeout(TIMEOUT, app.svc.shutdown())
        .await
        .expect("shutdown must not hang on a stuck helper job");
    let done = app.svc.get_job(job.id).await.unwrap();
    assert_eq!(
        done.state,
        JobState::Interrupted {
            reason: InterruptReason::AppExit
        }
    );
    assert!(
        wait_until(TIMEOUT, || async { transport.process(0).terminated() }).await,
        "stuck helper must be terminated after shutdown"
    );
    assert_eq!(app.svc.snapshot().helper_state, HelperState::Inactive);
}

#[tokio::test(flavor = "multi_thread")]
async fn elevated_jobs_keep_dedupe_and_conflict_rules() {
    let transport =
        Arc::new(FakeTransport::with_launches([FakeLaunch::success().job(
            JobBehavior::success_with_delay(Duration::from_millis(150)),
        )]));
    let app = TestApp::start(transport.clone(), test_config()).await;
    let first = app.submit(machine_install("Notepad++.Notepad++")).await;
    app.wait_job(first.job.id, |job| job.state == JobState::Running)
        .await;
    let second = app.submit(machine_install("Notepad++.Notepad++")).await;
    assert!(second.deduplicated);
    assert_eq!(second.job.id, first.job.id);
    let uninstall = UninstallRequest {
        package: package("Notepad++.Notepad++"),
        scope: InstallScope::Machine,
        mode: InstallMode::Default,
    };
    let conflict = app
        .svc
        .submit(SubmitRequest::Uninstall(uninstall))
        .await
        .unwrap_err();
    assert!(matches!(conflict, AppError::Conflict(_)));
    app.wait_idle().await;
    assert_eq!(transport.launch_count(), 1);
    assert_eq!(transport.requests().len(), 1);
}
