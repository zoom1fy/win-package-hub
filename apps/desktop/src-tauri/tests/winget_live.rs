//! Gated read-only live test: the desktop backend (`bootstrap::create_service` in
//! [`RuntimeMode::Winget`] + the `*_impl` command functions) wired to the real winget
//! provider. No Tauri runtime, window or WebView is started; no mutations are performed.
//!
//! Ignored by default because it needs Desktop App Installer (winget) on the machine.
//! Run with:
//!
//! ```powershell
//! $env:WINGUI_TEST_WINGET='1'
//! cargo test -p wingui-desktop --test winget_live -- --ignored --nocapture
//! ```
//!
//! The test verifies that:
//! * the default mode registers the lazy `winget` provider and the background health check
//!   started by `AppService::start()` publishes `ProviderStatusChanged(Ready)` and updates
//!   `app_snapshot()`;
//! * `refresh_provider_status`, `search_packages`, `get_package_details`, `list_installed`
//!   and `list_upgrades` work through the desktop DTO commands;
//! * every installed package id (including ARP/MSIX ids with spaces, backslashes and braces)
//!   passes DTO → `PackageRef` validation, and `get_package_details` on an ARP id returns a
//!   typed error instead of `invalid_request`.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tokio::sync::broadcast;
use wingui_core::{PackageRef, ProviderStatus};
use wingui_desktop_lib::bootstrap::{self, RuntimeMode};
use wingui_desktop_lib::commands;
use wingui_desktop_lib::ipc::*;
use wingui_runtime::{AppEvent, EventEnvelope};
use wingui_testkit::tempdir;

const WINMD_NAME: &str = "Microsoft.Management.Deployment.winmd";
/// Relative to this crate's manifest directory (`apps/desktop/src-tauri`).
const WINMD_REL: &str = "../../../crates/winget/third_party/microsoft.windowspackagemanager.cominterop.1.29.380/Microsoft.Management.Deployment.winmd";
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

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires installed winget and WINGUI_TEST_WINGET=1; read-only"]
async fn winget_provider_live_through_desktop_commands() {
    if std::env::var("WINGUI_TEST_WINGET").as_deref() != Ok("1") {
        println!("skip: set WINGUI_TEST_WINGET=1 to run the live desktop winget test");
        return;
    }
    let started = Instant::now();
    tokio::time::timeout(LIVE_TIMEOUT, run_live(started))
        .await
        .unwrap_or_else(|_| panic!("live desktop winget test timed out after {LIVE_TIMEOUT:?}"));
}

async fn wait_for_status_event(
    rx: &mut broadcast::Receiver<EventEnvelope>,
    timeout: Duration,
) -> ProviderStatus {
    tokio::time::timeout(timeout, async {
        loop {
            match rx.recv().await {
                Ok(envelope) => {
                    if let AppEvent::ProviderStatusChanged(status) = envelope.event {
                        if !matches!(status, ProviderStatus::Checking) {
                            return status;
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => panic!("event bus closed"),
            }
        }
    })
    .await
    .expect("timed out waiting for the background ProviderStatusChanged event")
}

async fn run_live(started: Instant) {
    ensure_winmd_next_to_test_exe().expect("copy WinMD next to the test executable");
    let dir = tempdir();
    let svc = bootstrap::create_service(dir.path(), RuntimeMode::Winget).expect("create service");
    let mut rx = svc.subscribe();

    // 0. Default mode registers exactly one lazy winget provider in `Checking`.
    let before = commands::app_snapshot_impl(&svc);
    assert_eq!(before.providers.len(), 1);
    assert_eq!(before.providers[0].id, "winget");
    assert_eq!(before.providers[0].status, ProviderStatusDto::Checking);
    assert!(before.providers[0].capabilities.search);
    assert!(before.providers[0].capabilities.details);
    assert!(before.providers[0].capabilities.install);
    assert!(before.providers[0].capabilities.uninstall);
    assert!(before.providers[0].capabilities.upgrade);
    assert!(!before.providers[0].capabilities.source_management);
    println!(
        "[snapshot +{:.2?}] provider=winget status=checking",
        started.elapsed()
    );

    svc.start().await.expect("start AppService");

    // 1. Background health check spawned by start(): ProviderStatusChanged(Ready) is
    // published and cached in the snapshot; no explicit refresh was needed.
    let status = wait_for_status_event(&mut rx, Duration::from_secs(30)).await;
    match &status {
        ProviderStatus::Ready(info) => {
            assert_eq!(info.id.as_str(), "winget");
            let version = info.version.as_deref().unwrap_or("");
            assert!(!version.is_empty(), "winget version must not be empty");
            println!(
                "[health +{:.2?}] ProviderStatusChanged(Ready) version={version} cli_available={:?}",
                started.elapsed(),
                info.cli_available
            );
        }
        other => panic!("expected ProviderStatus::Ready from start() health check, got {other:?}"),
    }
    let after_start = commands::app_snapshot_impl(&svc);
    assert_eq!(after_start.providers.len(), 1);
    match &after_start.providers[0].status {
        ProviderStatusDto::Ready(info) => {
            assert_eq!(info.id, "winget");
            assert!(info.version.as_deref().is_some_and(|v| !v.is_empty()));
        }
        other => panic!("expected Ready in app_snapshot after start(), got {other:?}"),
    }
    assert!(
        after_start.seq >= 1,
        "status event must advance the sequence"
    );

    // Explicit refresh keeps working and reports the same Ready status.
    let refreshed = commands::refresh_provider_status_impl(&svc, "winget")
        .await
        .expect("refresh winget status");
    assert!(
        matches!(refreshed, ProviderStatusDto::Ready(_)),
        "{refreshed:?}"
    );
    println!(
        "[refresh +{:.2?}] refresh_provider_status -> Ready",
        started.elapsed()
    );

    // 2. search_packages("git", limit 5).
    let search = commands::search_packages_impl(
        &svc,
        SearchRequestDto {
            provider: "winget".into(),
            query: SearchQueryDto {
                text: "git".into(),
                sources: None,
                limit: 5,
                exact_id: false,
            },
        },
    )
    .await
    .expect("search git");
    assert!(!search.hits.is_empty(), "search git must return hits");
    assert!(search.hits.len() <= 5, "search must respect the limit");
    assert!(search
        .hits
        .iter()
        .all(|hit| hit.package.provider == "winget"));
    println!(
        "[search +{:.2?}] git: {} hits, truncated={}",
        started.elapsed(),
        search.hits.len(),
        search.truncated
    );

    // 3. get_package_details(Git.Git @ winget).
    let git = PackageRefDto {
        provider: "winget".into(),
        id: "Git.Git".into(),
        source: Some("winget".into()),
    };
    let details = commands::get_package_details_impl(&svc, "winget", git)
        .await
        .expect("details Git.Git");
    assert_eq!(details.package.id, "Git.Git");
    assert!(!details.name.is_empty());
    println!(
        "[details +{:.2?}] Git.Git name={:?} versions={}",
        started.elapsed(),
        details.name,
        details.versions.len()
    );

    // 4. list_installed: every DTO converts back to a valid `PackageRef` (ARP/MSIX ids
    // included); the cache is bypassed with force=true.
    let installed = commands::list_installed_impl(
        &svc,
        ListInstalledRequestDto {
            provider: Some("winget".into()),
            force: true,
        },
    )
    .await
    .expect("list installed");
    assert!(!installed.is_empty(), "installed list must not be empty");
    let mut arp_like: Vec<PackageRef> = Vec::new();
    let mut invalid: Vec<String> = Vec::new();
    for item in &installed {
        assert_eq!(item.package.provider, "winget");
        match PackageRef::try_from(item.package.clone()) {
            Ok(package) => {
                if package.id.starts_with("ARP\\")
                    || package.id.starts_with("MSIX\\")
                    || package.id.starts_with('{')
                {
                    arp_like.push(package);
                }
            }
            Err(error) => invalid.push(format!("{}: {}", item.package.id, error.message)),
        }
    }
    println!(
        "[installed +{:.2?}] {} packages, {} ARP/MSIX-style, {} fail DTO->PackageRef validation",
        started.elapsed(),
        installed.len(),
        arp_like.len(),
        invalid.len()
    );
    assert!(
        invalid.is_empty(),
        "every installed DTO must convert to PackageRef: {invalid:?}"
    );
    assert!(
        !arp_like.is_empty(),
        "expected ARP/MSIX-style installed ids on a real Windows machine"
    );
    for sample in arp_like.iter().take(3) {
        println!("  ARP/MSIX sample: {}", sample.id);
    }

    // 5. details on ARP ids through the desktop command: the id passes validation and reaches
    // the provider (typed `not_found` from the remote catalog, never `invalid_request`).
    for package in arp_like.iter().take(2) {
        let dto = PackageRefDto::from(package.clone());
        let outcome = commands::get_package_details_impl(&svc, "winget", dto).await;
        match &outcome {
            Ok(details) => println!(
                "[details ARP +{:.2?}] {} -> Ok({:?})",
                started.elapsed(),
                package.id,
                details.name
            ),
            Err(error) => {
                println!(
                    "[details ARP +{:.2?}] {} -> Err(code={}, retryable={})",
                    started.elapsed(),
                    package.id,
                    error.code,
                    error.retryable
                );
                assert_ne!(
                    error.code, "invalid_request",
                    "ARP id must pass IPC validation: {}",
                    error.message
                );
                assert_eq!(
                    error.code, "not_found",
                    "unexpected error for ARP details: {}",
                    error.message
                );
            }
        }
    }

    // 6. list_upgrades: every candidate DTO is a valid PackageRef.
    let upgrades = commands::list_upgrades_impl(
        &svc,
        ListUpgradesRequestDto {
            provider: Some("winget".into()),
            force: true,
        },
    )
    .await
    .expect("list upgrades");
    let invalid_upgrades: Vec<&str> = upgrades
        .iter()
        .filter(|candidate| PackageRef::try_from(candidate.package.clone()).is_err())
        .map(|candidate| candidate.package.id.as_str())
        .collect();
    println!(
        "[upgrades +{:.2?}] {} candidates, {} fail DTO->PackageRef validation",
        started.elapsed(),
        upgrades.len(),
        invalid_upgrades.len()
    );
    assert!(
        invalid_upgrades.is_empty(),
        "upgrade candidates must be valid PackageRefs: {invalid_upgrades:?}"
    );

    // 7. Read-only: explicit reads never emit DataChanged.
    let mut events = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(envelope) => events.push(envelope),
            Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(_) => break,
        }
    }
    let data_changed = events
        .iter()
        .filter(|envelope| matches!(envelope.event, AppEvent::DataChanged { .. }))
        .count();
    assert_eq!(
        data_changed, 0,
        "explicit reads must not emit DataChanged: {events:?}"
    );
    println!(
        "[events +{:.2?}] {} events total, 0 DataChanged (explicit reads are silent)",
        started.elapsed(),
        events.len()
    );

    svc.shutdown().await;
    println!("[shutdown +{:.2?}] done (read-only)", started.elapsed());
}
