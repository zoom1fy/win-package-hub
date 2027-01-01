//! Live read-only contract tests for [`wingui_winget::WingetProvider`] against the
//! installed winget COM server. No mutations are performed.
//!
//! Ignored by default. Run from the repository root:
//!
//! ```powershell
//! $env:WPH_TEST_WINGET = '1'
//! cargo test -p wingui-winget --test live_provider -- --ignored --nocapture
//! ```
//!
//! Without `WPH_TEST_WINGET=1` every test skips itself even when `--ignored` is
//! passed. The WinMD is copied next to the test executable automatically.

mod common;

use std::sync::Arc;

use wingui_core::{
    Capabilities, InstallScopeInfo, PackageProvider, PackageRef, ProviderError, ProviderId,
    ProviderStatus, SearchQuery, Version,
};
use wingui_winget::{WingetClient, WingetProvider};

fn live_enabled() -> bool {
    match std::env::var("WPH_TEST_WINGET") {
        Ok(value) if value == "1" => true,
        _ => {
            eprintln!("skipping live winget provider test: set WPH_TEST_WINGET=1 to run it");
            false
        }
    }
}

fn setup() -> Option<WingetProvider> {
    if !live_enabled() {
        return None;
    }
    common::ensure_winmd_next_to_test_exe().expect("copy WinMD next to test exe");
    Some(WingetProvider::new())
}

fn winget_id() -> ProviderId {
    ProviderId::new("winget").unwrap()
}

#[tokio::test]
#[ignore = "requires installed winget and WPH_TEST_WINGET=1; copies WinMD next to the test executable"]
async fn live_status_reports_ready_with_version() {
    let Some(provider) = setup() else {
        return;
    };

    let status = provider.status().await;
    println!("provider status: {status:?}");
    match &status {
        ProviderStatus::Ready(info) => {
            assert_eq!(info.id, winget_id());
            assert!(!info.name.is_empty());
            let version = info.version.as_deref().expect("version must be present");
            assert!(!version.is_empty());
            println!(
                "winget version via provider: {version}, name={:?}, cli_available={:?}",
                info.name, info.cli_available
            );
            assert!(
                info.cli_available.is_some(),
                "status must report CLI availability as Some(bool)"
            );
        }
        other => panic!("expected Ready, got {other:?}"),
    }

    assert_eq!(provider.id(), &winget_id());
    assert_eq!(
        provider.capabilities(),
        Capabilities {
            search: true,
            details: true,
            install: true,
            uninstall: true,
            upgrade: true,
            pinning: true,
            export_import: false,
            source_management: false,
            rich_progress: true,
        }
    );

    // The second call reuses the cached client and must stay Ready.
    assert!(provider.status().await.is_ready());

    // Injection constructor with an externally owned client.
    let client = WingetClient::new().expect("activate winget COM server");
    let injected = WingetProvider::from_client(Arc::new(client));
    let injected_status = injected.status().await;
    println!("injected provider status: {injected_status:?}");
    assert!(injected_status.is_ready());
}

#[tokio::test]
#[ignore = "requires installed winget and WPH_TEST_WINGET=1; copies WinMD next to the test executable"]
async fn live_list_sources_maps_sources() {
    let Some(provider) = setup() else {
        return;
    };
    let sources = provider.list_sources().await.expect("list sources");
    assert!(!sources.is_empty());
    println!("sources: {}", sources.len());
    for source in &sources {
        println!(
            "  {} ({}) kind={} argument={:?} explicit={}",
            source.name, source.id, source.kind, source.argument, source.explicit
        );
        assert!(!source.id.is_empty());
        assert!(!source.name.is_empty());
        assert!(!source.kind.is_empty());
    }
    assert!(
        sources
            .iter()
            .any(|source| source.name == "winget" || source.name == "msstore"),
        "expected the default winget sources"
    );
}

#[tokio::test]
#[ignore = "requires installed winget and WPH_TEST_WINGET=1; copies WinMD next to the test executable"]
async fn live_sources_trait_lists_at_least_three_sources() {
    let Some(provider) = setup() else {
        return;
    };
    // Call through the `PackageProvider` trait (not the inherent helper).
    let sources = PackageProvider::sources(&provider)
        .await
        .expect("sources via trait");
    println!("trait sources: {}", sources.len());
    for source in &sources {
        println!(
            "  {} ({}) kind={} argument={:?} explicit={}",
            source.name, source.id, source.kind, source.argument, source.explicit
        );
        assert!(!source.id.is_empty());
        assert!(!source.name.is_empty());
        assert!(!source.kind.is_empty());
    }
    assert!(
        sources.len() >= 3,
        "expected at least 3 configured winget sources, got {}: {:?}",
        sources.len(),
        sources
            .iter()
            .map(|source| source.name.as_str())
            .collect::<Vec<_>>()
    );
    assert!(
        sources.iter().any(|source| source.name == "winget"),
        "expected the default `winget` source, got {:?}",
        sources
            .iter()
            .map(|source| source.name.as_str())
            .collect::<Vec<_>>()
    );
    assert!(
        sources
            .iter()
            .any(|source| source.name == "msstore" || source.name == "winget-font"),
        "expected additional configured sources besides `winget`"
    );
    // The inherent helper and the trait method return the same read-only listing.
    let inherent = provider
        .list_sources()
        .await
        .expect("inherent list_sources");
    assert_eq!(inherent, sources);
}

#[tokio::test]
#[ignore = "requires installed winget and WPH_TEST_WINGET=1; copies WinMD next to the test executable"]
async fn live_search_git_returns_hits_and_truncated() {
    let Some(provider) = setup() else {
        return;
    };
    let result = provider
        .search(SearchQuery::new("git").with_limit(5))
        .await
        .expect("search git");
    println!(
        "search(git, limit 5): {} hits, truncated={}",
        result.hits.len(),
        result.truncated
    );
    for hit in &result.hits {
        println!(
            "  {} | {} | version={:?} | publisher={:?} | source={:?}",
            hit.package.id, hit.name, hit.latest_version, hit.publisher, hit.package.source
        );
        assert_eq!(hit.package.provider, winget_id());
        assert!(!hit.package.id.is_empty());
        assert!(!hit.name.is_empty());
        assert!(
            hit.package.source.is_some(),
            "composite search hits must carry a source display name"
        );
        hit.package.validate().expect("provider emits valid refs");
    }
    assert!(!result.hits.is_empty(), "search git must return hits");
    assert!(result.hits.len() <= 5, "search must respect the limit");
    assert!(result.truncated, "git with limit 5 must report truncated");
}

#[tokio::test]
#[ignore = "requires installed winget and WPH_TEST_WINGET=1; copies WinMD next to the test executable"]
async fn live_search_exact_id_and_source_filter() {
    let Some(provider) = setup() else {
        return;
    };

    let exact = provider
        .search(
            SearchQuery::new("Git.Git")
                .with_exact_id(true)
                .with_limit(10),
        )
        .await
        .expect("exact search");
    println!(
        "exact search(Git.Git): {} hits, truncated={}",
        exact.hits.len(),
        exact.truncated
    );
    for hit in &exact.hits {
        println!(
            "  {} | {} | source={:?}",
            hit.package.id, hit.name, hit.package.source
        );
        assert!(
            hit.package.id.eq_ignore_ascii_case("Git.Git"),
            "exact_id search returned a non-matching id: {}",
            hit.package.id
        );
    }
    assert!(
        exact.hits.iter().any(|hit| hit.package.id == "Git.Git"),
        "exact_id search must find Git.Git"
    );

    // Diagnostic only: documents how winget's `Equals` treats case for exact ids.
    let lowercase = provider
        .search(
            SearchQuery::new("git.git")
                .with_exact_id(true)
                .with_limit(10),
        )
        .await
        .expect("lowercase exact search");
    println!(
        "exact search(git.git): {} hits {:?}",
        lowercase.hits.len(),
        lowercase
            .hits
            .iter()
            .map(|hit| hit.package.id.as_str())
            .collect::<Vec<_>>()
    );

    let winget_only = provider
        .search(
            SearchQuery::new("git")
                .with_sources(["winget"])
                .with_limit(5),
        )
        .await
        .expect("winget-only search");
    println!(
        "search(git, sources=[winget], limit 5): {} hits, truncated={}",
        winget_only.hits.len(),
        winget_only.truncated
    );
    for hit in &winget_only.hits {
        println!(
            "  {} | {} | source={:?}",
            hit.package.id, hit.name, hit.package.source
        );
        assert_eq!(
            hit.package.source.as_deref(),
            Some("winget"),
            "source filter must restrict hits to winget"
        );
    }
    assert!(!winget_only.hits.is_empty());

    let unknown_source = provider
        .search(SearchQuery::new("git").with_sources(["no-such-source"]))
        .await
        .unwrap_err();
    println!("search with unknown source: {unknown_source:?}");
    assert!(matches!(unknown_source, ProviderError::InvalidRequest(_)));
}

#[tokio::test]
#[ignore = "requires installed winget and WPH_TEST_WINGET=1; copies WinMD next to the test executable"]
async fn live_details_git_git() {
    let Some(provider) = setup() else {
        return;
    };

    let package = PackageRef::new(winget_id(), "Git.Git").with_source("winget");
    let started = std::time::Instant::now();
    let details = provider.details(&package).await.expect("details Git.Git");
    println!("details(Git.Git) took {:?}", started.elapsed());
    println!("  package={:?}", details.package);
    println!("  name={:?}", details.name);
    println!("  publisher={:?}", details.publisher);
    println!("  latest_version={:?}", details.latest_version);
    println!(
        "  versions={} first5={:?}",
        details.versions.len(),
        details.versions.iter().take(5).collect::<Vec<_>>()
    );
    println!(
        "  description={:?}",
        details
            .description
            .as_deref()
            .map(|text| text.chars().take(80).collect::<String>())
    );
    println!("  homepage={:?}", details.homepage);
    println!("  license={:?}", details.license);
    println!("  license_url={:?}", details.license_url);
    println!("  installer_types={:?}", details.installer_types);
    println!("  tags={:?}", details.tags);
    println!("  icon_url={:?}", details.icon_url);

    assert_eq!(details.package.provider, winget_id());
    assert_eq!(details.package.id, "Git.Git");
    assert_eq!(details.package.source.as_deref(), Some("winget"));
    assert!(!details.name.is_empty());
    assert!(
        details.publisher.is_some(),
        "publisher must be filled for Git.Git"
    );
    assert!(
        details.latest_version.is_some(),
        "latest version must be filled for Git.Git"
    );
    assert!(!details.versions.is_empty());
    let latest = details.latest_version.as_ref().unwrap();
    assert!(
        details.versions.contains(latest),
        "versions must contain the latest version"
    );

    // Same package resolved through the default composite catalog (no explicit source).
    let composite = provider
        .details(&PackageRef::new(winget_id(), "Git.Git"))
        .await
        .expect("details without explicit source");
    println!(
        "details(Git.Git, composite): package={:?}, versions={}, installer_types={:?}",
        composite.package,
        composite.versions.len(),
        composite.installer_types
    );
    assert_eq!(composite.package.source.as_deref(), Some("winget"));
    assert_eq!(composite.package.id, "Git.Git");
    assert!(!composite.versions.is_empty());

    // Unknown package id → NotFound.
    let missing = PackageRef::new(winget_id(), "WinPackageHub.DoesNotExist").with_source("winget");
    let error = provider.details(&missing).await.unwrap_err();
    println!("details of missing package: {error:?}");
    assert!(matches!(error, ProviderError::NotFound { .. }));

    // Unknown source → NotFound (package context is attached).
    let unknown_source = PackageRef::new(winget_id(), "Git.Git").with_source("no-such-source");
    let error = provider.details(&unknown_source).await.unwrap_err();
    println!("details with unknown source: {error:?}");
    assert!(matches!(error, ProviderError::NotFound { .. }));
}

#[tokio::test]
#[ignore = "requires installed winget and WPH_TEST_WINGET=1; copies WinMD next to the test executable"]
async fn live_installed_returns_non_empty_list() {
    let Some(provider) = setup() else {
        return;
    };
    let installed = provider.installed().await.expect("installed");
    println!("installed: {} entries", installed.len());
    assert!(!installed.is_empty(), "installed list must not be empty");
    for entry in installed.iter().take(8) {
        println!(
            "  {} | {} | {} | publisher={:?} | source={:?}",
            entry.package.id,
            entry.name,
            entry.installed_version,
            entry.publisher,
            entry.package.source
        );
    }
    let unknown_versions = installed
        .iter()
        .filter(|entry| entry.installed_version == Version::new("Unknown"))
        .count();
    let with_source = installed
        .iter()
        .filter(|entry| entry.package.source.is_some())
        .count();
    let non_core_ids = installed
        .iter()
        .filter(|entry| entry.package.validate().is_err())
        .count();
    println!(
        "  with_source={with_source}, unknown_versions={unknown_versions}, non_core_ids={non_core_ids}"
    );
    assert_eq!(
        with_source,
        installed.len(),
        "installed() must expose only winget source-correlated packages"
    );
    assert!(
        installed
            .iter()
            .all(|entry| !entry.package.id.starts_with("ARP\\")
                && !entry.package.id.starts_with("MSIX\\")),
        "local ARP/MSIX registry entries must be filtered out"
    );
    for entry in &installed {
        assert_eq!(entry.package.provider, winget_id());
        assert!(!entry.package.id.is_empty());
        assert!(!entry.name.is_empty());
        assert!(!entry.installed_version.as_str().is_empty());
        assert_eq!(entry.scope, InstallScopeInfo::Unknown);
    }
}

#[tokio::test]
#[ignore = "requires installed winget and WPH_TEST_WINGET=1; copies WinMD next to the test executable"]
async fn live_upgrades_returns_list() {
    let Some(provider) = setup() else {
        return;
    };
    let upgrades = provider.upgrades().await.expect("upgrades");
    println!("upgrades: {} entries", upgrades.len());
    for upgrade in upgrades.iter().take(8) {
        println!(
            "  {} | {} | {} -> {} | source={:?}",
            upgrade.package.id,
            upgrade.name,
            upgrade.installed_version,
            upgrade.available_version,
            upgrade.package.source
        );
    }
    for upgrade in &upgrades {
        assert_eq!(upgrade.package.provider, winget_id());
        assert!(!upgrade.package.id.is_empty());
        assert!(!upgrade.available_version.as_str().is_empty());
        assert!(!upgrade.installed_version.as_str().is_empty());
        assert_eq!(upgrade.scope, InstallScopeInfo::Unknown);
        upgrade
            .package
            .validate()
            .expect("upgrade candidates must be valid package refs");
    }
}
