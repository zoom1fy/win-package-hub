//! Integration tests for the event pump (`app://event` payloads): lag → `ResyncRequired`,
//! ordering guarantees and DTO conversion of real service lifecycle events.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use wingui_desktop_lib::commands;
use wingui_desktop_lib::events::pump_events;
use wingui_desktop_lib::ipc::*;
use wingui_runtime::{AppEvent, AppService, DataScope};
use wingui_testkit::FakeProvider;

const TEST_TIMEOUT: Duration = Duration::from_secs(5);

async fn recv(out: &mut mpsc::UnboundedReceiver<EventEnvelopeDto>) -> EventEnvelopeDto {
    tokio::time::timeout(TEST_TIMEOUT, out.recv())
        .await
        .expect("pump must not hang")
        .expect("pump channel must stay open")
}

#[tokio::test]
async fn pump_emits_resync_required_when_receiver_lags() {
    let dir = wingui_testkit::tempdir();
    let svc = AppService::builder(dir.path())
        .with_provider(Arc::new(FakeProvider::demo()))
        .with_event_capacity(2)
        .build()
        .unwrap();

    let bus = svc.events();
    let rx = svc.subscribe();
    let (tx, mut out) = mpsc::unbounded_channel::<EventEnvelopeDto>();
    let pump = tokio::spawn(pump_events(bus.clone(), rx, move |envelope| {
        let _ = tx.send(envelope);
    }));

    // The current-thread test runtime has not polled the pump task yet, so the 2-slot receiver
    // lags immediately. `recv_or_resync` drains the backlog and emits ResyncRequired (seq 11).
    for _ in 0..10 {
        bus.emit(AppEvent::DataChanged {
            scope: DataScope::History,
        });
    }
    let first = recv(&mut out).await;
    assert_eq!(first.seq, 11);
    assert_eq!(first.event, AppEventDto::ResyncRequired);

    // Normal delivery resumes in order after the resync marker.
    bus.emit(AppEvent::DataChanged {
        scope: DataScope::Installed,
    });
    bus.emit(AppEvent::ResyncRequired);
    let second = recv(&mut out).await;
    let third = recv(&mut out).await;
    assert_eq!(second.seq, 12);
    assert_eq!(
        second.event,
        AppEventDto::DataChanged {
            scope: DataScopeDto::Installed
        }
    );
    assert_eq!(third.seq, 13);
    assert_eq!(third.event, AppEventDto::ResyncRequired);

    pump.abort();
}

#[tokio::test]
async fn pump_forwards_service_lifecycle_events_as_dtos() {
    let dir = wingui_testkit::tempdir();
    let fake = FakeProvider::demo();
    // Keep Firefox on the local provider lane (unknown scope -> Any): machine-scope
    // candidates are routed to the elevated helper, which this desktop test does not fake.
    fake.mark_not_installed("Mozilla.Firefox");
    fake.mark_installed("Mozilla.Firefox", "133.0");
    let fake = Arc::new(fake);
    let svc = AppService::builder(dir.path())
        .with_provider(fake.clone())
        .with_progress_interval(Duration::from_millis(5))
        .with_refresh_debounce(Duration::from_millis(10))
        .build()
        .unwrap();

    // Subscribe before start(): every event from the health check onwards must be forwarded.
    let bus = svc.events();
    let rx = svc.subscribe();
    let (tx, mut out) = mpsc::unbounded_channel::<EventEnvelopeDto>();
    let pump = tokio::spawn(pump_events(bus, rx, move |envelope| {
        let _ = tx.send(envelope);
    }));

    svc.start().await.unwrap();
    let submitted = commands::submit_job_impl(
        &svc,
        SubmitRequestDto::Install(InstallRequestDto {
            package: PackageRefDto {
                provider: "fake".into(),
                id: "7zip.7zip".into(),
                source: None,
            },
            version: None,
            scope: InstallScopeDto::Any,
            mode: InstallModeDto::Default,
            install_location: None,
            accept_package_agreements: false,
            skip_dependencies: false,
        }),
    )
    .await
    .unwrap();
    let job_id = submitted.job.id;

    let mut last_seq = 0_u64;
    let mut status_seen = false;
    let mut job_revisions: Vec<u64> = Vec::new();

    loop {
        let envelope = recv(&mut out).await;
        assert!(
            envelope.seq > last_seq,
            "event seq must be strictly increasing ({} after {})",
            envelope.seq,
            last_seq
        );
        last_seq = envelope.seq;
        match envelope.event {
            AppEventDto::ProviderStatusChanged(ProviderStatusDto::Ready(info)) => {
                assert_eq!(info.id, "fake");
                assert_eq!(info.name, "Fake Provider");
                status_seen = true;
            }
            AppEventDto::JobUpdated(job) if job.id == job_id => {
                assert_eq!(job.provider, "fake");
                assert_eq!(job.action, JobActionDto::Install);
                assert_eq!(job.target.as_ref().unwrap().id, "7zip.7zip");
                // Revisions must grow strictly on every forwarded job snapshot.
                assert!(
                    job_revisions.last().is_none_or(|last| job.revision > *last),
                    "job revision must grow: {:?} then {}",
                    job_revisions,
                    job.revision
                );
                job_revisions.push(job.revision);
                if job.state == JobStateDto::Succeeded {
                    let outcome = job.outcome.as_ref().expect("succeeded job has an outcome");
                    assert_eq!(outcome.installed_version.as_deref(), Some("24.09"));
                    assert!(job.finished_at.is_some());
                    break;
                }
            }
            AppEventDto::ResyncRequired => {
                panic!("unexpected ResyncRequired with the default event capacity");
            }
            _ => {}
        }
    }

    assert!(
        status_seen,
        "start() must emit ProviderStatusChanged(Ready)"
    );
    assert!(
        job_revisions.len() >= 2,
        "expected at least creation + terminal JobUpdated events, got {job_revisions:?}"
    );

    // A batch mutation emits BatchUpdated DTOs through the same pump.
    let batch = commands::submit_job_impl(
        &svc,
        SubmitRequestDto::UpgradeAll {
            provider: "fake".into(),
            targets: None,
        },
    )
    .await
    .unwrap()
    .batch
    .expect("upgrade_all batch");
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    let mut batch_succeeded = false;
    while tokio::time::Instant::now() < deadline && !batch_succeeded {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let envelope = match tokio::time::timeout(remaining, out.recv()).await {
            Ok(Some(envelope)) => envelope,
            _ => break,
        };
        assert!(envelope.seq > last_seq);
        last_seq = envelope.seq;
        if let AppEventDto::BatchUpdated(snapshot) = envelope.event {
            if snapshot.id == batch.id {
                assert_eq!(snapshot.kind, BatchKindDto::UpgradeAll);
                assert_eq!(snapshot.total, 2);
                if snapshot.state == BatchStateDto::Completed {
                    assert_eq!(snapshot.succeeded, 2);
                    assert_eq!(snapshot.done, 2);
                    batch_succeeded = true;
                }
            }
        }
    }
    assert!(
        batch_succeeded,
        "batch must complete and emit BatchUpdated(Completed)"
    );

    // Wait for the debounced post-mutation refresh to emit DataChanged.
    let mut data_changed = false;
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    while tokio::time::Instant::now() < deadline && !data_changed {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let envelope = match tokio::time::timeout(remaining, out.recv()).await {
            Ok(Some(envelope)) => envelope,
            _ => break,
        };
        assert!(envelope.seq > last_seq);
        last_seq = envelope.seq;
        if let AppEventDto::DataChanged { scope } = envelope.event {
            if matches!(scope, DataScopeDto::Installed | DataScopeDto::Upgrades) {
                data_changed = true;
            }
        }
    }
    assert!(data_changed, "post-mutation refresh must emit DataChanged");

    pump.abort();
    svc.shutdown().await;
}
