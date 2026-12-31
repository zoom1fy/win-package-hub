//! `QueryService`: caching, force refresh, single-flight, staleness and error handling.

mod common;

use std::time::Duration;

use common::{count_calls, TestApp};
use wingui_core::ProviderError;
use wingui_runtime::{AppError, QueryConfig, DEFAULT_REFRESH_DEBOUNCE, DEFAULT_STALE_AFTER};
use wingui_testkit::{FakeCall, FakeProvider};

#[test]
fn defaults_match_architecture() {
    let config = QueryConfig::default();
    assert_eq!(config.stale_after, Duration::from_secs(600));
    assert_eq!(config.stale_after, DEFAULT_STALE_AFTER);
    assert_eq!(config.debounce, Duration::from_millis(500));
    assert_eq!(config.debounce, DEFAULT_REFRESH_DEBOUNCE);
}

#[tokio::test(flavor = "multi_thread")]
async fn installed_and_upgrades_are_cached_until_forced_or_invalidated() {
    let app = TestApp::start_demo().await;
    app.fake.clear_calls();

    let first = app.service.installed(false).await.unwrap();
    assert_eq!(first.len(), 3);
    let second = app.service.installed(false).await.unwrap();
    assert_eq!(second, first);
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Installed)),
        1,
        "second non-forced call must be served from cache"
    );

    let forced = app.service.installed(true).await.unwrap();
    assert_eq!(forced, first);
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Installed)),
        2
    );

    let upgrades_first = app.service.upgrades(false).await.unwrap();
    assert_eq!(upgrades_first.len(), 2);
    let upgrades_second = app.service.upgrades(false).await.unwrap();
    assert_eq!(upgrades_second, upgrades_first);
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Upgrades)),
        1
    );
    let _ = app.service.upgrades(true).await.unwrap();
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Upgrades)),
        2
    );

    // Explicit invalidation forces the next non-forced call to hit the provider again.
    app.service.query().invalidate_installed();
    let _ = app.service.installed(false).await.unwrap();
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Installed)),
        3
    );
    app.service.query().invalidate_upgrades();
    let _ = app.service.upgrades(false).await.unwrap();
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Upgrades)),
        3
    );

    // Installed and upgrades caches are independent.
    app.service.query().invalidate_all();
    let _ = app.service.installed(false).await.unwrap();
    let _ = app.service.upgrades(false).await.unwrap();
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Installed)),
        4
    );
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Upgrades)),
        4
    );

    // Explicit calls never emit DataChanged on their own (no event loop with the UI);
    // only the debounced post-mutation refresh does.
    let mut rx = app.service.subscribe();
    common::drain_events(&mut rx);
    let _ = app.service.installed(true).await.unwrap();
    let _ = app.service.upgrades(true).await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    let events = common::drain_events(&mut rx);
    assert!(
        events.is_empty(),
        "explicit refreshes must not emit DataChanged: {events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_refreshes_are_single_flight() {
    let app = TestApp::start_demo().await;
    app.fake.clear_calls();
    // Make provider reads slow so that all concurrent callers overlap on the gate.
    app.fake.set_read_delay(Duration::from_millis(40));

    let (i1, i2, i3, u1, u2) = tokio::join!(
        app.service.installed(true),
        app.service.installed(true),
        app.service.installed(false),
        app.service.upgrades(true),
        app.service.upgrades(true),
    );
    assert_eq!(i1.unwrap().len(), 3);
    assert_eq!(i2.unwrap().len(), 3);
    assert_eq!(i3.unwrap().len(), 3);
    assert_eq!(u1.unwrap().len(), 2);
    assert_eq!(u2.unwrap().len(), 2);

    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Installed)),
        1,
        "three concurrent installed refreshes must call the provider once"
    );
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Upgrades)),
        1,
        "two concurrent upgrades refreshes must call the provider once"
    );

    // A later forced refresh (after the previous one finished) does call the provider again.
    let _ = app.service.installed(true).await.unwrap();
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Installed)),
        2
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_cache_is_refreshed_on_next_read() {
    let app = TestApp::start(FakeProvider::demo(), |builder| {
        builder.with_cache_stale_after(Duration::from_millis(30))
    })
    .await;
    app.fake.clear_calls();

    let _ = app.service.installed(false).await.unwrap();
    let _ = app.service.installed(false).await.unwrap();
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Installed)),
        1
    );

    tokio::time::sleep(Duration::from_millis(45)).await;
    let _ = app.service.installed(false).await.unwrap();
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Installed)),
        2,
        "entry older than stale_after must be refreshed"
    );
    // The refreshed entry is fresh again.
    let _ = app.service.installed(false).await.unwrap();
    assert_eq!(
        count_calls(&app.fake, |call| matches!(call, FakeCall::Installed)),
        2
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_errors_are_propagated_and_keep_previous_cache_untouched() {
    let app = TestApp::start_demo().await;
    app.fake.clear_calls();

    let cached = app.service.installed(false).await.unwrap();
    assert_eq!(cached.len(), 3);

    app.fake
        .set_installed_failure(Some(ProviderError::unavailable("winget missing")));
    let error = app.service.installed(true).await.unwrap_err();
    assert!(
        matches!(error, AppError::Provider(ProviderError::Unavailable { .. })),
        "{error:?}"
    );
    assert_eq!(error.code(), "unavailable");

    // The failed forced refresh did not corrupt the cache: a fresh cached value is still
    // served for non-forced reads.
    let still_cached = app.service.installed(false).await.unwrap();
    assert_eq!(still_cached, cached);

    // Upgrades still work while installed reads fail.
    let upgrades = app.service.upgrades(true).await.unwrap();
    assert_eq!(upgrades.len(), 2);

    // After recovery, a forced refresh succeeds again.
    app.fake.set_installed_failure(None);
    let refreshed = app.service.installed(true).await.unwrap();
    assert_eq!(refreshed, cached);
}
