//! Event bus behaviour through `AppService`: global monotonic `seq`, revisions, debounced
//! `DataChanged`, refresh failures and `ResyncRequired` after subscriber lag.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{collect_until, fake_id, install, wait_job_terminal, TestApp, TIMEOUT};
use wingui_core::ProviderError;
use wingui_runtime::{AppEvent, AppService, DataScope, JobState, Settings, Theme};
use wingui_testkit::{tempdir, wait_until, FakeCall, FakeProvider};

#[tokio::test(flavor = "multi_thread")]
async fn seq_is_globally_monotonic_across_all_event_kinds() {
    let dir = tempdir();
    let fake = Arc::new(FakeProvider::demo());
    let service = AppService::builder(dir.path())
        .with_provider(fake.clone())
        .with_progress_interval(Duration::from_millis(5))
        .with_refresh_debounce(Duration::from_millis(30))
        .build()
        .unwrap();

    // Subscribe before start: no event emitted from `start` onwards can be missed.
    let mut rx = service.subscribe();
    service.start().await.unwrap();
    service.refresh_provider_status(&fake_id()).await.unwrap();

    let job = service.submit(install("7zip.7zip")).await.unwrap().job;
    wait_job_terminal(&service, job.id).await;

    let events = collect_until(&mut rx, TIMEOUT, |event| {
        matches!(
            event,
            AppEvent::DataChanged {
                scope: DataScope::Upgrades
            }
        )
    })
    .await;
    assert!(!events.is_empty());
    assert_eq!(events[0].seq, 1, "seq starts at 1");
    for pair in events.windows(2) {
        assert_eq!(
            pair[1].seq,
            pair[0].seq + 1,
            "seq must be gap-free and monotonic across all event kinds"
        );
    }
    assert!(events
        .iter()
        .any(|envelope| matches!(&envelope.event, AppEvent::ProviderStatusChanged(status) if status.is_ready())));
    assert!(events.iter().any(|envelope| matches!(
        &envelope.event,
        AppEvent::JobUpdated(snapshot) if snapshot.id == job.id && snapshot.state == JobState::Succeeded
    )));
    assert!(events.iter().any(|envelope| matches!(
        envelope.event,
        AppEvent::DataChanged {
            scope: DataScope::Installed
        }
    )));
    let installed_pos = events
        .iter()
        .position(|envelope| {
            matches!(
                envelope.event,
                AppEvent::DataChanged {
                    scope: DataScope::Installed
                }
            )
        })
        .unwrap();
    let upgrades_pos = events
        .iter()
        .position(|envelope| {
            matches!(
                envelope.event,
                AppEvent::DataChanged {
                    scope: DataScope::Upgrades
                }
            )
        })
        .unwrap();
    assert!(installed_pos < upgrades_pos);
    assert_eq!(service.snapshot().seq, events.last().unwrap().seq);

    // Settings events continue the same global sequence.
    let mut settings = Settings::default();
    settings.ui.theme = Theme::Dark;
    service.update_settings(settings.clone()).unwrap();
    let envelope = common::next_event(&mut rx, TIMEOUT, |event| {
        matches!(event, AppEvent::SettingsChanged(_))
    })
    .await;
    assert_eq!(envelope.seq, events.last().unwrap().seq + 1);
    assert_eq!(envelope.event, AppEvent::SettingsChanged(settings));
    assert_eq!(service.snapshot().seq, envelope.seq);

    service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn data_changed_is_debounced_for_a_series_of_mutations() {
    let app = TestApp::start(FakeProvider::demo(), |builder| {
        builder.with_refresh_debounce(Duration::from_millis(120))
    })
    .await;
    let mut rx = app.service.subscribe();

    // Two quick installs: both finish within a few ms, well inside the 120 ms debounce.
    let first = app.service.submit(install("7zip.7zip")).await.unwrap().job;
    let second = app
        .service
        .submit(install("Notepad++.Notepad++"))
        .await
        .unwrap()
        .job;
    wait_job_terminal(&app.service, first.id).await;
    wait_job_terminal(&app.service, second.id).await;

    // No refresh has run immediately after the last job finished: the installs were
    // coalesced into one trailing refresh pair.
    let events = collect_until(&mut rx, TIMEOUT, |event| {
        matches!(
            event,
            AppEvent::DataChanged {
                scope: DataScope::Upgrades
            }
        )
    })
    .await;
    let installed_events = events
        .iter()
        .filter(|envelope| {
            matches!(
                envelope.event,
                AppEvent::DataChanged {
                    scope: DataScope::Installed
                }
            )
        })
        .count();
    let upgrades_events = events
        .iter()
        .filter(|envelope| {
            matches!(
                envelope.event,
                AppEvent::DataChanged {
                    scope: DataScope::Upgrades
                }
            )
        })
        .count();
    assert_eq!(
        installed_events, 1,
        "series of mutations must coalesce into one refresh"
    );
    assert_eq!(upgrades_events, 1);

    // The refresh updated the cache: a non-forced read now returns both new packages
    // without calling the provider again.
    let installed_calls_before =
        common::count_calls(&app.fake, |call| matches!(call, FakeCall::Installed));
    let installed = app.service.installed(false).await.unwrap();
    let installed_calls_after =
        common::count_calls(&app.fake, |call| matches!(call, FakeCall::Installed));
    assert_eq!(installed_calls_before, installed_calls_after);
    let ids: Vec<&str> = installed
        .iter()
        .map(|package| package.package.id.as_str())
        .collect();
    assert!(ids.contains(&"7zip.7zip"), "{ids:?}");
    assert!(ids.contains(&"Notepad++.Notepad++"), "{ids:?}");

    // The cache of upgrades was refreshed as well: 7zip/Notepad were not installed before,
    // so the cached value from the refresh has 2 candidates (Git, Firefox) and is fresh.
    let upgrades_calls_before =
        common::count_calls(&app.fake, |call| matches!(call, FakeCall::Upgrades));
    let upgrades = app.service.upgrades(false).await.unwrap();
    let upgrades_calls_after =
        common::count_calls(&app.fake, |call| matches!(call, FakeCall::Upgrades));
    assert_eq!(upgrades_calls_before, upgrades_calls_after);
    assert_eq!(upgrades.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_refresh_emits_no_data_changed_and_worker_keeps_working() {
    let app = TestApp::start(FakeProvider::demo(), |builder| {
        builder.with_refresh_debounce(Duration::from_millis(40))
    })
    .await;
    let mut rx = app.service.subscribe();

    // Upgrades listing fails, installed listing succeeds.
    app.fake
        .set_upgrades_failure(Some(ProviderError::unavailable("source index busy")));
    let job = app.service.submit(install("7zip.7zip")).await.unwrap().job;
    wait_job_terminal(&app.service, job.id).await;

    let events = collect_until(&mut rx, TIMEOUT, |event| {
        matches!(
            event,
            AppEvent::DataChanged {
                scope: DataScope::Installed
            }
        )
    })
    .await;
    assert!(events.iter().any(|envelope| matches!(
        envelope.event,
        AppEvent::DataChanged {
            scope: DataScope::Installed
        }
    )));
    assert!(!events.iter().any(|envelope| matches!(
        envelope.event,
        AppEvent::DataChanged {
            scope: DataScope::Upgrades
        }
    )));

    // The worker and the refresh task survive the failed refresh: after the provider
    // recovers, the next mutation produces both DataChanged signals again.
    app.fake.set_upgrades_failure(None);
    let job2 = app
        .service
        .submit(install("Notepad++.Notepad++"))
        .await
        .unwrap()
        .job;
    wait_job_terminal(&app.service, job2.id).await;
    let events = collect_until(&mut rx, TIMEOUT, |event| {
        matches!(
            event,
            AppEvent::DataChanged {
                scope: DataScope::Upgrades
            }
        )
    })
    .await;
    assert!(events.iter().any(|envelope| matches!(
        envelope.event,
        AppEvent::DataChanged {
            scope: DataScope::Installed
        }
    )));
    assert!(events.iter().any(|envelope| matches!(
        envelope.event,
        AppEvent::DataChanged {
            scope: DataScope::Upgrades
        }
    )));
    let upgrades = app.service.upgrades(false).await.unwrap();
    assert_eq!(upgrades.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn lagged_subscriber_is_resynchronized_with_resync_required() {
    let dir = tempdir();
    let fake = Arc::new(FakeProvider::demo());
    let service = AppService::builder(dir.path())
        .with_provider(fake.clone())
        // Tiny broadcast buffer: the queued/running/succeeded events of one job already
        // overflow it when nobody reads in between.
        .with_event_capacity(2)
        .with_progress_interval(Duration::ZERO)
        .with_refresh_debounce(Duration::from_millis(30))
        .build()
        .unwrap();
    let mut rx = service.subscribe();
    service.start().await.unwrap();

    // Generate more events than the buffer holds without reading from `rx`.
    let job = service.submit(install("7zip.7zip")).await.unwrap().job;
    let done = wait_job_terminal(&service, job.id).await;
    assert_eq!(done.state, JobState::Succeeded);
    let seq_before_pump = service.snapshot().seq;
    assert!(seq_before_pump > 2, "buffer must have overflowed already");

    // Run the event pump pattern (`EventBus::recv_or_resync`) until it forwards the
    // ResyncRequired marker.
    let bus = service.events();
    let mut forwarded = Vec::new();
    tokio::time::timeout(TIMEOUT, async {
        while let Some(envelope) = bus.recv_or_resync(&mut rx).await {
            let is_resync = matches!(envelope.event, AppEvent::ResyncRequired);
            forwarded.push(envelope);
            if is_resync {
                break;
            }
        }
    })
    .await
    .expect("resync event must arrive in time");

    // The stale backlog (queued/running/succeeded) was skipped and replaced by a single
    // freshly emitted resync marker.
    assert_eq!(
        forwarded.len(),
        1,
        "the only forwarded envelope must be ResyncRequired, got: {:?}",
        forwarded
            .iter()
            .map(|envelope| envelope.seq)
            .collect::<Vec<_>>()
    );
    let resync = forwarded.pop().unwrap();
    assert_eq!(resync.event, AppEvent::ResyncRequired);
    assert!(
        resync.seq > seq_before_pump,
        "resync ({}) must be newer than the last event before the pump ({seq_before_pump})",
        resync.seq
    );

    // The snapshot answers the resync: it is at least as new as the resync event and
    // contains the final job state.
    let snapshot = service.snapshot();
    assert!(snapshot.seq >= resync.seq);
    assert!(snapshot.active_jobs.is_empty());
    let stored = service.get_job(job.id).await.unwrap();
    assert_eq!(stored.state, JobState::Succeeded);

    service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn events_survive_without_subscribers() {
    // No subscriber at all: emitting is a no-op, yet seq keeps counting.
    let dir = tempdir();
    let fake = Arc::new(FakeProvider::demo());
    let service = AppService::builder(dir.path())
        .with_provider(fake.clone())
        .with_refresh_debounce(Duration::from_millis(20))
        .build()
        .unwrap();
    service.start().await.unwrap();
    let job = service.submit(install("Git.Git")).await.unwrap().job;
    wait_job_terminal(&service, job.id).await;
    let seq_without_subscribers = service.snapshot().seq;
    assert!(
        seq_without_subscribers >= 4,
        "queued/running/succeeded events must still consume seq numbers, got {seq_without_subscribers}"
    );
    assert!(
        wait_until(TIMEOUT, || async {
            service.snapshot().seq > seq_without_subscribers
        })
        .await,
        "post-mutation refresh must emit DataChanged even without subscribers"
    );

    // A late subscriber only sees events emitted after it subscribed.
    let seq_before = service.snapshot().seq;
    let mut late = service.subscribe();
    service.resync_required();
    let envelope = common::next_event(&mut late, TIMEOUT, |event| {
        matches!(event, AppEvent::ResyncRequired)
    })
    .await;
    assert_eq!(envelope.seq, seq_before + 1);
    assert_eq!(envelope.seq, service.snapshot().seq);
    service.shutdown().await;
}
