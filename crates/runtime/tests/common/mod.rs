//! Shared helpers for the runtime integration tests.
#![allow(dead_code)]

pub mod fake_helper;

use std::sync::Arc;
use std::time::Duration;

use chrono::{TimeZone, Utc};
use tokio::sync::broadcast;
use wingui_core::{
    InstallRequest, JobId, PackageRef, ProviderId, Timestamp, UninstallRequest, UpgradeRequest,
};
use wingui_runtime::{
    AppEvent, AppService, AppServiceBuilder, ElevationConfig, EventEnvelope, ExecutionLane,
    JobAction, JobProgress, JobRecord, JobRequest, JobSnapshot, JobState, SubmitRequest,
};
use wingui_testkit::{tempdir, wait_until, FakeProvider, TempDir};

/// Generous upper bound for any single asynchronous step in tests.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// Provider id of [`FakeProvider::demo`].
pub fn fake_id() -> ProviderId {
    ProviderId::new("fake").expect("valid provider id")
}

/// `fake:<id>` package reference.
pub fn package(id: &str) -> PackageRef {
    PackageRef::new(fake_id(), id)
}

/// Install request for `fake:<id>`.
pub fn install(id: &str) -> SubmitRequest {
    SubmitRequest::Install(InstallRequest::new(package(id)))
}

/// Uninstall request for `fake:<id>`.
pub fn uninstall(id: &str) -> SubmitRequest {
    SubmitRequest::Uninstall(UninstallRequest::new(package(id)))
}

/// Upgrade request for `fake:<id>` (latest version).
pub fn upgrade(id: &str) -> SubmitRequest {
    SubmitRequest::Upgrade(UpgradeRequest::new(package(id)))
}

/// `UpgradeAll` for the demo provider without target filter.
pub fn upgrade_all() -> SubmitRequest {
    SubmitRequest::UpgradeAll {
        provider: fake_id(),
        targets: None,
    }
}

/// `UpgradeAll` for the demo provider limited to the given package ids.
pub fn upgrade_all_targets(ids: &[&str]) -> SubmitRequest {
    SubmitRequest::UpgradeAll {
        provider: fake_id(),
        targets: Some(ids.iter().map(|id| package(id)).collect()),
    }
}

/// A running [`AppService`] wired to a [`FakeProvider`] in a temporary directory.
///
/// Timings are shortened for tests: progress events are at most 10 ms apart and the
/// post-mutation refresh debounce is 40 ms (override with [`TestApp::start`]).
pub struct TestApp {
    // Field order matters for drop order: the service (and its open database/log files)
    // must be dropped before the temporary directory is removed, so `dir` is last.
    pub service: AppService,
    pub fake: Arc<FakeProvider>,
    /// Scripted helper transport wired into the service by default (no UAC/helper.exe).
    pub helper: Arc<fake_helper::FakeTransport>,
    pub dir: TempDir,
}

impl TestApp {
    /// Starts the service with the demo fake provider and test-friendly timings.
    pub async fn start_demo() -> Self {
        Self::start(FakeProvider::demo(), |builder| builder).await
    }

    /// Like [`TestApp::start_demo`] but with a custom progress coalescing interval.
    pub async fn start_demo_with_progress(interval: Duration) -> Self {
        Self::start(FakeProvider::demo(), move |builder| {
            builder.with_progress_interval(interval)
        })
        .await
    }

    /// Starts the service with a configured fake and optional builder tweaks.
    pub async fn start(
        fake: FakeProvider,
        configure: impl FnOnce(AppServiceBuilder) -> AppServiceBuilder,
    ) -> Self {
        let dir = tempdir();
        let fake = Arc::new(fake);
        let helper = Arc::new(fake_helper::FakeTransport::new());
        let elevation = ElevationConfig {
            launch_timeout: Duration::from_secs(1),
            handshake_timeout: Duration::from_secs(1),
            accepted_timeout: Duration::from_secs(1),
            heartbeat_interval: Duration::from_secs(10),
            cancel_timeout: Duration::from_secs(1),
            shutdown_timeout: Duration::from_secs(1),
            ..ElevationConfig::default()
        };
        let builder = AppService::builder(dir.path())
            .with_provider(Arc::clone(&fake) as Arc<dyn wingui_core::PackageProvider>)
            .with_progress_interval(Duration::from_millis(10))
            .with_refresh_debounce(Duration::from_millis(40))
            .with_helper_transport(helper.clone())
            .with_elevation_config(elevation);
        let service = configure(builder).build().expect("build AppService");
        service.start().await.expect("start AppService");
        Self {
            dir,
            fake,
            helper,
            service,
        }
    }

    /// Shuts the service down (idempotent).
    pub async fn shutdown(&self) {
        self.service.shutdown().await;
    }
}

/// Waits for the next event matching `predicate`, panicking on timeout.
pub async fn next_event(
    rx: &mut broadcast::Receiver<EventEnvelope>,
    timeout: Duration,
    predicate: impl Fn(&AppEvent) -> bool,
) -> EventEnvelope {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out after {timeout:?} waiting for a matching event"
        );
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(envelope)) => {
                if predicate(&envelope.event) {
                    return envelope;
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(skipped))) => {
                panic!("subscriber lagged by {skipped} events while waiting for an event");
            }
            Ok(Err(broadcast::error::RecvError::Closed)) => panic!("event bus closed"),
            Err(_) => panic!("timed out after {timeout:?} waiting for a matching event"),
        }
    }
}

/// Collects events until `predicate` matches (inclusive), panicking on timeout.
pub async fn collect_until(
    rx: &mut broadcast::Receiver<EventEnvelope>,
    timeout: Duration,
    mut predicate: impl FnMut(&AppEvent) -> bool,
) -> Vec<EventEnvelope> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut events = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out after {timeout:?} collecting events ({} collected)",
            events.len()
        );
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(envelope)) => {
                let matched = predicate(&envelope.event);
                events.push(envelope);
                if matched {
                    return events;
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(skipped))) => {
                panic!("subscriber lagged by {skipped} events while collecting events");
            }
            Ok(Err(broadcast::error::RecvError::Closed)) => panic!("event bus closed"),
            Err(_) => panic!(
                "timed out after {timeout:?} collecting events ({} collected)",
                events.len()
            ),
        }
    }
}

/// Drains everything currently buffered in a receiver without waiting.
pub fn drain_events(rx: &mut broadcast::Receiver<EventEnvelope>) -> Vec<EventEnvelope> {
    let mut events = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(envelope) => events.push(envelope),
            Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(broadcast::error::TryRecvError::Empty)
            | Err(broadcast::error::TryRecvError::Closed) => return events,
        }
    }
}

/// Polls `get_job` until the job is in `state` (returns the matching snapshot).
pub async fn wait_job_state(service: &AppService, id: JobId, state: JobState) -> JobSnapshot {
    let expected = state.clone();
    let ok = wait_until(TIMEOUT, || async {
        match service.get_job(id).await {
            Ok(snapshot) => snapshot.state == expected,
            Err(_) => false,
        }
    })
    .await;
    assert!(
        ok,
        "job {id} did not reach state {} within {TIMEOUT:?} (current: {:?})",
        state.as_str(),
        service.get_job(id).await.map(|snapshot| snapshot.state)
    );
    service.get_job(id).await.expect("job exists")
}

/// Polls `get_job` until the job reaches a terminal state and returns it.
pub async fn wait_job_terminal(service: &AppService, id: JobId) -> JobSnapshot {
    let ok = wait_until(TIMEOUT, || async {
        match service.get_job(id).await {
            Ok(snapshot) => snapshot.is_terminal(),
            Err(_) => false,
        }
    })
    .await;
    assert!(ok, "job {id} did not finish within {TIMEOUT:?}");
    service.get_job(id).await.expect("job exists")
}

/// Counts recorded fake calls matching `predicate`.
pub fn count_calls(
    fake: &FakeProvider,
    predicate: impl Fn(&wingui_testkit::FakeCall) -> bool,
) -> usize {
    fake.calls().iter().filter(|call| predicate(call)).count()
}

/// Builds a history record for a synthetic job (used to test persistence and recovery).
pub fn job_record_with_state(package_id: &str, state: JobState) -> JobRecord {
    job_record_at(package_id, JobAction::Install, state, Utc::now())
}

/// Builds a history record with an explicit action and creation timestamp.
pub fn job_record_at(
    package_id: &str,
    action: JobAction,
    state: JobState,
    created_at: Timestamp,
) -> JobRecord {
    let provider = fake_id();
    let package = PackageRef::new(provider.clone(), package_id);
    let request = match action {
        JobAction::Install => JobRequest::Install(InstallRequest::new(package.clone())),
        JobAction::Uninstall => JobRequest::Uninstall(UninstallRequest::new(package.clone())),
        JobAction::Upgrade => JobRequest::Upgrade(UpgradeRequest::new(package.clone())),
        other => panic!("unsupported test action: {other:?}"),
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

/// Fixed UTC timestamp helper (`2026-01-01T00:00:00Z` plus `offset_secs`).
pub fn fixed_time(offset_secs: i64) -> Timestamp {
    Utc.timestamp_opt(1_767_225_600 + offset_secs, 0)
        .single()
        .expect("valid timestamp")
}
