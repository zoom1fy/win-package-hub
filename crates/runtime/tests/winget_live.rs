//! Gated read-only integration test: the runtime (`AppService` + `JobQueue` +
//! `QueryService`) wired to the real [`WingetProvider`].
//!
//! Ignored by default because it needs Desktop App Installer (winget) on the machine.
//! Run with:
//!
//! ```powershell
//! $env:WINGUI_TEST_WINGET='1'
//! cargo test -p wingui-runtime --test winget_live -- --ignored --nocapture
//! ```
//!
//! The test never submits jobs and never calls install/uninstall/upgrade: it only checks
//! provider status, search, details, installed, upgrades, that every installed id (including
//! ARP/MSIX-style ids) satisfies `PackageRef::validate()`, read-only `details` on ARP ids,
//! the query cache and that no `DataChanged` events are emitted by explicit reads.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use wingui_core::{PackageProvider, PackageRef, ProviderId, ProviderStatus, SearchQuery};
use wingui_runtime::{AppEvent, AppService, HistoryQuery};
use wingui_testkit::tempdir;
use wingui_winget::WingetProvider;

const WINMD_NAME: &str = "Microsoft.Management.Deployment.winmd";
/// Relative to this crate's manifest directory (`crates/runtime`).
const WINMD_REL: &str = "../winget/third_party/microsoft.windowspackagemanager.cominterop.1.29.380/Microsoft.Management.Deployment.winmd";
/// Upper bound for the whole live scenario.
const LIVE_TIMEOUT: Duration = Duration::from_secs(120);

/// COM needs the WinMD next to the executable for Metadata-Based Marshaling.
fn ensure_winmd_next_to_test_exe() -> Result<(), Box<dyn std::error::Error>> {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(WINMD_REL);
    let exe = std::env::current_exe()?;
    let exe_dir = exe
        .parent()
        .ok_or("test executable has no parent directory")?;
    let destination = exe_dir.join(WINMD_NAME);
    let source_bytes = fs::read(&source)?;
    let up_to_date = fs::read(&destination)
        .map(|existing| existing == source_bytes)
        .unwrap_or(false);
    if !up_to_date {
        fs::copy(&source, &destination)?;
    }
    Ok(())
}

fn winget_id() -> ProviderId {
    ProviderId::new("winget").expect("static provider id `winget` is valid")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires installed winget and WINGUI_TEST_WINGET=1; read-only"]
async fn winget_provider_live_through_app_service() {
    if std::env::var("WINGUI_TEST_WINGET").as_deref() != Ok("1") {
        println!("skip: set WINGUI_TEST_WINGET=1 to run the live winget integration test");
        return;
    }
    let started = Instant::now();
    tokio::time::timeout(LIVE_TIMEOUT, run_live(started))
        .await
        .unwrap_or_else(|_| panic!("live winget test timed out after {LIVE_TIMEOUT:?}"));
}

async fn run_live(started: Instant) {
    ensure_winmd_next_to_test_exe().expect("copy WinMD next to the test executable");
    let dir = tempdir();
    let provider = Arc::new(WingetProvider::new());
    let service = AppService::builder(dir.path())
        .with_provider(provider as Arc<dyn PackageProvider>)
        .build()
        .expect("build AppService");
    let mut rx = service.subscribe();
    service.start().await.expect("start AppService");
    let winget = winget_id();

    // 1. Provider status: explicit refresh reports Ready with a non-empty version.
    let status = service
        .refresh_provider_status(&winget)
        .await
        .expect("refresh winget provider status");
    println!("[status +{:.2?}] {status:?}", started.elapsed());
    match &status {
        ProviderStatus::Ready(info) => {
            assert_eq!(info.id, winget);
            let version = info.version.as_deref().unwrap_or("");
            assert!(!version.is_empty(), "winget version must not be empty");
            println!(
                "[status +{:.2?}] ready: version={version} cli_available={:?}",
                started.elapsed(),
                info.cli_available
            );
        }
        other => panic!("expected ProviderStatus::Ready, got {other:?}"),
    }
    let snapshot = service.snapshot();
    assert!(snapshot
        .providers
        .iter()
        .any(|entry| entry.id == winget && entry.status.is_ready()));
    assert!(snapshot.providers[0].capabilities.install);
    assert!(snapshot.providers[0].capabilities.uninstall);
    assert!(snapshot.providers[0].capabilities.upgrade);

    // 2. Search "git" with limit 5.
    let search = service
        .search(&winget, SearchQuery::new("git").with_limit(5))
        .await
        .expect("search git");
    assert!(!search.hits.is_empty(), "search git must return hits");
    assert!(search.hits.len() <= 5, "search must respect the limit");
    println!(
        "[search +{:.2?}] git: {} hits, truncated={}",
        started.elapsed(),
        search.hits.len(),
        search.truncated
    );
    for hit in &search.hits {
        println!(
            "  {} ({}) latest={:?}",
            hit.package.id, hit.name, hit.latest_version
        );
    }

    // 3. Details of Git.Git.
    let git = PackageRef::new(winget.clone(), "Git.Git");
    let details = service.details(&git).await.expect("details Git.Git");
    assert!(!details.name.is_empty(), "details name must not be empty");
    println!(
        "[details +{:.2?}] {} name={:?} latest={:?} versions={} package={}",
        started.elapsed(),
        details.package.id,
        details.name,
        details.latest_version,
        details.versions.len(),
        details.package
    );

    // 4. Installed packages (fresh read, bypassing the cache).
    let installed = service.installed(true).await.expect("installed list");
    assert!(
        !installed.is_empty(),
        "at least one package must be installed on the test machine"
    );
    assert!(installed
        .iter()
        .all(|package| package.package.provider == winget));
    let arp_like = installed
        .iter()
        .filter(|package| {
            package.package.id.starts_with("ARP\\")
                || package.package.id.starts_with("MSIX\\")
                || package.package.id.starts_with('{')
        })
        .collect::<Vec<_>>();
    // Every installed entry must be a valid `PackageRef`, including ARP/MSIX ids with
    // backslashes, braces, inner spaces and non-ASCII letters: the UI must be able to pass
    // any installed package id back into commands (`details`, `uninstall`, ...).
    let invalid_installed: Vec<&str> = installed
        .iter()
        .filter(|package| package.package.validate().is_err())
        .map(|package| package.package.id.as_str())
        .collect();
    println!(
        "[installed +{:.2?}] {} packages ({} ARP/MSIX-style ids, {} fail PackageRef::validate)",
        started.elapsed(),
        installed.len(),
        arp_like.len(),
        invalid_installed.len()
    );
    assert!(
        invalid_installed.is_empty(),
        "installed packages must be valid PackageRefs: {invalid_installed:?}"
    );
    assert!(
        !arp_like.is_empty(),
        "expected at least one ARP/MSIX-style installed id on a real Windows machine"
    );
    for sample in arp_like.iter().take(3) {
        println!(
            "  ARP/MSIX-id sample: {} (source={:?})",
            sample.package.id, sample.package.source
        );
    }
    for package in installed.iter().take(5) {
        println!(
            "  {} version={} source={:?} scope={:?}",
            package.package.id, package.installed_version, package.package.source, package.scope
        );
    }
    // Repeated non-forced reads are served from the runtime cache.
    let installed_cached = service.installed(false).await.expect("cached installed");
    assert_eq!(installed_cached, installed);

    // 5. Available upgrades (fresh read, then cached).
    let upgrades = service.upgrades(true).await.expect("upgrades list");
    assert!(upgrades
        .iter()
        .all(|candidate| candidate.package.provider == winget));
    let invalid_upgrades: Vec<&str> = upgrades
        .iter()
        .filter(|candidate| candidate.package.validate().is_err())
        .map(|candidate| candidate.package.id.as_str())
        .collect();
    println!(
        "[upgrades +{:.2?}] {} candidates ({} fail PackageRef::validate: {:?})",
        started.elapsed(),
        upgrades.len(),
        invalid_upgrades.len(),
        invalid_upgrades
    );
    assert!(
        invalid_upgrades.is_empty(),
        "upgrade candidates must be valid PackageRefs: {invalid_upgrades:?}"
    );
    for candidate in upgrades.iter().take(5) {
        println!(
            "  {} {} -> {} scope={:?}",
            candidate.package.id,
            candidate.installed_version,
            candidate.available_version,
            candidate.scope
        );
    }
    let upgrades_cached = service.upgrades(false).await.expect("cached upgrades");
    assert_eq!(upgrades_cached, upgrades);

    // 5b. ARP ids now pass request validation and reach the provider instead of failing
    // with `invalid_request`. `details` on an ARP id (source = None) looks in the remote
    // catalog, which does not contain local-only ARP entries: the expected outcome is a
    // typed `NotFound` (or details if winget correlates it), never `InvalidRequest`.
    for package in arp_like.iter().take(2) {
        let outcome = service.details(&package.package).await;
        match &outcome {
            Ok(details) => println!(
                "[details ARP +{:.2?}] {} -> Ok({:?})",
                started.elapsed(),
                package.package.id,
                details.name
            ),
            Err(error) => {
                println!(
                    "[details ARP +{:.2?}] {} -> Err({error:?})",
                    started.elapsed(),
                    package.package.id
                );
                assert!(
                    matches!(
                        error,
                        wingui_runtime::AppError::Provider(
                            wingui_core::ProviderError::NotFound { .. }
                        )
                    ),
                    "details on an ARP id must be NotFound (not invalid_request): {error:?}"
                );
            }
        }
    }

    // 6. Read-only: explicit reads never emit DataChanged and leave history empty.
    assert_eq!(
        service
            .list_history(HistoryQuery::default())
            .await
            .expect("history")
            .total,
        0
    );
    let mut events = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(envelope) => events.push(envelope),
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(_) => break,
        }
    }
    let data_changed: Vec<_> = events
        .iter()
        .filter(|envelope| matches!(envelope.event, AppEvent::DataChanged { .. }))
        .collect();
    assert!(
        data_changed.is_empty(),
        "explicit reads must not emit DataChanged: {data_changed:?}"
    );
    println!(
        "[events +{:.2?}] {} events total, 0 DataChanged (explicit reads are silent)",
        started.elapsed(),
        events.len()
    );

    service.shutdown().await;
    println!("[shutdown +{:.2?}] done (read-only)", started.elapsed());
}
