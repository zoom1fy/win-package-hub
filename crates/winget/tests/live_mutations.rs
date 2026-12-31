//! Gated live tests for the T3.1/T3.4 provider surface:
//!
//! * `export` (read-only `winget export`, CLI only);
//! * `live_provider_installed_refreshes_after_mutations` (T3.4a): installs and removes the
//!   safe test package `BurntSushi.ripgrep.MSVC` (user scope, silent) through one
//!   long-lived [`WingetProvider`] and verifies that `installed()`/`upgrades()` in the same
//!   provider see the result without recreating the provider, client or process. Requires
//!   the test package to be absent beforehand and cleans it up even when a step fails.
//!
//! Ignored by default. Run from the repository root:
//!
//! ```powershell
//! $env:WINGUI_TEST_WINGET = '1'
//! cargo test -p wingui-winget --test live_mutations -- --ignored --nocapture
//! ```
//!
//! Without `WINGUI_TEST_WINGET=1` every test skips itself even when `--ignored` is passed.
//! `export` only needs `winget.exe` (it does not touch COM); the provider refresh test
//! needs COM and copies the WinMD next to the test executable.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use wingui_core::{
    InstallMode, InstallRequest, InstallScope, InstalledPackage, JobId, LogSink, LogStream,
    MemoryLog, OpCtx, PackageProvider, PackageRef, ProviderId, UninstallRequest,
};
use wingui_winget::{WingetClient, WingetProvider};

/// The only package the live mutation tests are allowed to install on a real machine.
const TEST_PACKAGE_ID: &str = "BurntSushi.ripgrep.MSVC";
const TEST_PACKAGE_SOURCE: &str = "winget";
const TEST_PACKAGE_VERSION: &str = "16.0.0";

fn live_enabled() -> bool {
    match std::env::var("WINGUI_TEST_WINGET") {
        Ok(value) if value == "1" => true,
        _ => {
            eprintln!("skipping live winget mutation test: set WINGUI_TEST_WINGET=1 to run it");
            false
        }
    }
}

fn op_ctx() -> (
    OpCtx,
    mpsc::Receiver<wingui_core::ProgressEvent>,
    Arc<MemoryLog>,
) {
    let (tx, rx) = mpsc::channel(64);
    let log = Arc::new(MemoryLog::new(20_000));
    let ctx = OpCtx::new(
        JobId::new_v7(),
        CancellationToken::new(),
        tx,
        LogSink::from_writer(log.clone()),
    );
    (ctx, rx, log)
}

fn export_output_path(log: &MemoryLog) -> Option<PathBuf> {
    let prefix = "winget export started: output=";
    log.lines().into_iter().find_map(|line| {
        if line.stream != LogStream::System {
            return None;
        }
        let rest = line.text.strip_prefix(prefix)?;
        let path = rest.split(" job_id=").next()?;
        Some(PathBuf::from(path))
    })
}

#[tokio::test]
#[ignore = "requires installed winget CLI and WINGUI_TEST_WINGET=1"]
async fn live_export_returns_sources_and_packages() {
    if !live_enabled() {
        return;
    }
    let provider = WingetProvider::new();
    assert_eq!(provider.id(), &ProviderId::new("winget").unwrap());
    let (ctx, _rx, log) = op_ctx();
    let doc = provider
        .export(ctx)
        .await
        .expect("winget export via provider");

    assert_eq!(doc.provider, ProviderId::new("winget").unwrap());
    assert_eq!(doc.format, "winget-export");

    let sources = doc
        .raw_json
        .get("Sources")
        .and_then(|value| value.as_array())
        .expect("export JSON has a Sources array");
    let mut package_count = 0usize;
    let mut sources_with_packages = 0usize;
    for source in sources {
        if let Some(packages) = source.get("Packages").and_then(|value| value.as_array()) {
            if !packages.is_empty() {
                sources_with_packages += 1;
            }
            package_count += packages.len();
        }
    }
    // Some winget export schemas also carry a top-level Packages array; accept it too.
    let top_level_packages = doc
        .raw_json
        .get("Packages")
        .and_then(|value| value.as_array())
        .map(|packages| packages.len())
        .unwrap_or(0);
    let total_packages = package_count + top_level_packages;
    println!(
        "export: {} sources ({} with packages), {} packages, log lines={}",
        sources.len(),
        sources_with_packages,
        total_packages,
        log.len()
    );
    assert!(
        !sources.is_empty(),
        "export must contain at least one source"
    );
    assert!(
        total_packages > 0,
        "export must contain at least one package on this machine"
    );

    let lines = log.lines();
    assert!(
        lines
            .iter()
            .any(|line| line.stream == LogStream::System
                && line.text.contains("winget export started")),
        "start line must be logged"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.stream == LogStream::System
                && line.text.contains("winget export finished")),
        "finish line must be logged; log tail: {:?}",
        lines
            .iter()
            .rev()
            .take(5)
            .map(|line| &line.text)
            .collect::<Vec<_>>()
    );
    let output_path =
        export_output_path(&log).expect("start log contains the temporary export path");
    assert!(
        !output_path.exists(),
        "temporary export file must be deleted: {}",
        output_path.display()
    );
    println!("export temp file removed: {}", output_path.display());
    if let Some(schema) = doc.raw_json.get("$schema").and_then(|value| value.as_str()) {
        println!("export schema: {schema}");
    }
    if let Some(version) = doc
        .raw_json
        .get("WinGetVersion")
        .and_then(|value| value.as_str())
    {
        println!("export WinGetVersion: {version}");
    }
}

fn winget_id() -> ProviderId {
    ProviderId::new("winget").unwrap()
}

fn test_package() -> PackageRef {
    PackageRef::new(winget_id(), TEST_PACKAGE_ID).with_source(TEST_PACKAGE_SOURCE)
}

fn find_installed<'a>(installed: &'a [InstalledPackage], id: &str) -> Option<&'a InstalledPackage> {
    installed
        .iter()
        .find(|entry| entry.package.id.eq_ignore_ascii_case(id))
}

/// T3.4a regression test: after install/uninstall through a long-lived [`WingetProvider`],
/// `installed()` and `upgrades()` in the very same provider (same `WingetClient`, same
/// process) must reflect the new machine state without a restart.
#[tokio::test]
#[ignore = "requires installed winget, WINGUI_TEST_WINGET=1 and an absent BurntSushi.ripgrep.MSVC; installs and removes it (user scope)"]
async fn live_provider_installed_refreshes_after_mutations() {
    if !live_enabled() {
        return;
    }
    common::ensure_winmd_next_to_test_exe().expect("copy WinMD next to test exe");
    let provider = WingetProvider::new();
    let package = test_package();

    let started = Instant::now();
    let baseline = provider
        .installed()
        .await
        .expect("baseline provider.installed()");
    let baseline_count = baseline.len();
    println!(
        "baseline: installed={baseline_count} entries in {} ms",
        started.elapsed().as_millis()
    );
    if let Some(entry) = find_installed(&baseline, TEST_PACKAGE_ID) {
        eprintln!(
            "skipping live refresh test: {TEST_PACKAGE_ID} is already installed \
             ({}); the test only runs when the test package is absent beforehand",
            entry.installed_version
        );
        return;
    }

    let started = Instant::now();
    let baseline_upgrades = provider
        .upgrades()
        .await
        .expect("baseline provider.upgrades()");
    let baseline_upgrades_count = baseline_upgrades.len();
    println!(
        "baseline: upgrades={baseline_upgrades_count} entries in {} ms",
        started.elapsed().as_millis()
    );
    assert!(
        !baseline_upgrades
            .iter()
            .any(|entry| entry.package.id.eq_ignore_ascii_case(TEST_PACKAGE_ID)),
        "absent package must not appear in baseline upgrades"
    );

    let scenario = refresh_scenario(&provider, &package, baseline_count).await;
    // The test only starts when the package was absent, so anything installed now was
    // installed by this test. Always clean up, even after a failed assertion.
    let cleanup = ensure_uninstalled(&provider, &package).await;
    match (scenario, cleanup) {
        (Ok(()), Ok(())) => {}
        (Err(scenario_err), Ok(())) => panic!("live refresh scenario failed: {scenario_err}"),
        (Ok(()), Err(cleanup_err)) => panic!("live refresh cleanup failed: {cleanup_err}"),
        (Err(scenario_err), Err(cleanup_err)) => panic!(
            "live refresh scenario failed: {scenario_err}; cleanup also failed: {cleanup_err}"
        ),
    }
}

/// Runs install, in-provider reads, uninstall and in-provider reads. Returns a descriptive
/// error instead of panicking so the caller can always run cleanup first.
async fn refresh_scenario(
    provider: &WingetProvider,
    package: &PackageRef,
    baseline_count: usize,
) -> Result<(), String> {
    let (ctx, _rx, _log) = op_ctx();
    let mut request = InstallRequest::new(package.clone());
    request.version = None;
    request.scope = InstallScope::User;
    request.mode = InstallMode::Silent;
    request.accept_package_agreements = true;
    request.skip_dependencies = false;
    let started = Instant::now();
    let outcome = provider
        .install(ctx, request)
        .await
        .map_err(|err| format!("provider.install failed: {err}"))?;
    println!(
        "install: succeeded in {} ms, outcome={outcome:?}",
        started.elapsed().as_millis()
    );
    let installed_version = outcome
        .installed_version
        .as_ref()
        .map(|version| version.as_str().to_owned());
    if installed_version.as_deref() != Some(TEST_PACKAGE_VERSION) {
        return Err(format!(
            "install outcome installed_version={installed_version:?}, expected Some({TEST_PACKAGE_VERSION:?})"
        ));
    }

    // Same provider, same WingetClient: no restart and no client recreation.
    let started = Instant::now();
    let after_install = provider
        .installed()
        .await
        .map_err(|err| format!("provider.installed() after install failed: {err}"))?;
    println!(
        "after install: installed={} entries in {} ms (baseline {baseline_count})",
        after_install.len(),
        started.elapsed().as_millis()
    );
    if after_install.len() != baseline_count + 1 {
        return Err(format!(
            "installed() after install returned {} entries, expected {}",
            after_install.len(),
            baseline_count + 1
        ));
    }
    let entry = find_installed(&after_install, TEST_PACKAGE_ID).ok_or_else(|| {
        format!(
            "installed() after install does not contain {TEST_PACKAGE_ID} ({} entries); \
             stale session after mutation",
            after_install.len()
        )
    })?;
    println!(
        "after install: found {} | {} | {}",
        entry.package.id, entry.name, entry.installed_version
    );
    if entry.installed_version.as_str() != TEST_PACKAGE_VERSION {
        return Err(format!(
            "installed version after install is {}, expected {TEST_PACKAGE_VERSION}",
            entry.installed_version
        ));
    }

    // upgrades() also goes through the refreshed local catalog; the package is at the
    // latest version, so it must not be offered as an upgrade.
    let started = Instant::now();
    let upgrades_after_install = provider
        .upgrades()
        .await
        .map_err(|err| format!("provider.upgrades() after install failed: {err}"))?;
    println!(
        "after install: upgrades={} entries in {} ms",
        upgrades_after_install.len(),
        started.elapsed().as_millis()
    );
    if upgrades_after_install
        .iter()
        .any(|entry| entry.package.id.eq_ignore_ascii_case(TEST_PACKAGE_ID))
    {
        return Err(format!(
            "{TEST_PACKAGE_ID} {TEST_PACKAGE_VERSION} must not be offered as an upgrade"
        ));
    }

    // Repeat installed() after upgrades(): still stable on the refreshed session.
    let started = Instant::now();
    let after_install_again = provider
        .installed()
        .await
        .map_err(|err| format!("repeated provider.installed() after install failed: {err}"))?;
    println!(
        "after upgrades: installed={} entries in {} ms",
        after_install_again.len(),
        started.elapsed().as_millis()
    );
    if after_install_again.len() != baseline_count + 1 {
        return Err(format!(
            "repeated installed() after install returned {} entries, expected {}",
            after_install_again.len(),
            baseline_count + 1
        ));
    }
    match find_installed(&after_install_again, TEST_PACKAGE_ID) {
        Some(entry) if entry.installed_version.as_str() == TEST_PACKAGE_VERSION => {}
        Some(entry) => {
            return Err(format!(
                "repeated installed() reports {} {TEST_PACKAGE_VERSION} as {}",
                entry.package.id, entry.installed_version
            ))
        }
        None => {
            return Err(format!(
                "repeated installed() lost {TEST_PACKAGE_ID} ({} entries)",
                after_install_again.len()
            ))
        }
    }

    let (ctx, _rx, _log) = op_ctx();
    let request = UninstallRequest::new(package.clone());
    let started = Instant::now();
    let outcome = provider
        .uninstall(ctx, request)
        .await
        .map_err(|err| format!("provider.uninstall failed: {err}"))?;
    println!(
        "uninstall: succeeded in {} ms, outcome={outcome:?}",
        started.elapsed().as_millis()
    );

    let started = Instant::now();
    let after_uninstall = provider
        .installed()
        .await
        .map_err(|err| format!("provider.installed() after uninstall failed: {err}"))?;
    println!(
        "after uninstall: installed={} entries in {} ms (baseline {baseline_count})",
        after_uninstall.len(),
        started.elapsed().as_millis()
    );
    if after_uninstall.len() != baseline_count {
        return Err(format!(
            "installed() after uninstall returned {} entries, expected {baseline_count}",
            after_uninstall.len()
        ));
    }
    if find_installed(&after_uninstall, TEST_PACKAGE_ID).is_some() {
        return Err(format!(
            "installed() after uninstall still contains {TEST_PACKAGE_ID} ({} entries); \
             stale session after mutation",
            after_uninstall.len()
        ));
    }

    let started = Instant::now();
    let upgrades_after_uninstall = provider
        .upgrades()
        .await
        .map_err(|err| format!("provider.upgrades() after uninstall failed: {err}"))?;
    println!(
        "after uninstall: upgrades={} entries in {} ms",
        upgrades_after_uninstall.len(),
        started.elapsed().as_millis()
    );
    if upgrades_after_uninstall
        .iter()
        .any(|entry| entry.package.id.eq_ignore_ascii_case(TEST_PACKAGE_ID))
    {
        return Err(format!(
            "upgrades() after uninstall still contains {TEST_PACKAGE_ID}"
        ));
    }

    let started = Instant::now();
    let after_uninstall_again = provider
        .installed()
        .await
        .map_err(|err| format!("repeated provider.installed() after uninstall failed: {err}"))?;
    println!(
        "after uninstall+upgrades: installed={} entries in {} ms",
        after_uninstall_again.len(),
        started.elapsed().as_millis()
    );
    if after_uninstall_again.len() != baseline_count
        || find_installed(&after_uninstall_again, TEST_PACKAGE_ID).is_some()
    {
        return Err(format!(
            "repeated installed() after uninstall returned {} entries (baseline {baseline_count}), \
             package present={}",
            after_uninstall_again.len(),
            find_installed(&after_uninstall_again, TEST_PACKAGE_ID).is_some()
        ));
    }

    // Final check with a brand-new client (fresh COM session).
    let fresh =
        WingetClient::new().map_err(|err| format!("fresh WingetClient::new failed: {err}"))?;
    let started = Instant::now();
    let fresh_installed = fresh
        .installed(0)
        .map_err(|err| format!("fresh client installed() failed: {err}"))?;
    println!(
        "fresh client: installed={} entries in {} ms",
        fresh_installed.items.len(),
        started.elapsed().as_millis()
    );
    if fresh_installed.items.len() != baseline_count
        || fresh_installed
            .items
            .iter()
            .any(|hit| hit.id.eq_ignore_ascii_case(TEST_PACKAGE_ID))
    {
        return Err(format!(
            "fresh client sees {} entries (baseline {baseline_count}), package present={}",
            fresh_installed.items.len(),
            fresh_installed
                .items
                .iter()
                .any(|hit| hit.id.eq_ignore_ascii_case(TEST_PACKAGE_ID))
        ));
    }

    verify_machine_clean()
}

/// Best-effort cleanup used after the scenario: if the test package is still installed,
/// uninstall it through the provider and verify the machine is clean again.
async fn ensure_uninstalled(provider: &WingetProvider, package: &PackageRef) -> Result<(), String> {
    let installed = provider
        .installed()
        .await
        .map_err(|err| format!("cleanup: provider.installed() failed: {err}"))?;
    if find_installed(&installed, &package.id).is_none() {
        return verify_machine_clean();
    }
    eprintln!(
        "cleanup: {TEST_PACKAGE_ID} is present after the scenario; uninstalling it through the provider"
    );
    let (ctx, _rx, _log) = op_ctx();
    let outcome = provider
        .uninstall(ctx, UninstallRequest::new(package.clone()))
        .await
        .map_err(|err| format!("cleanup: provider.uninstall failed: {err}"))?;
    println!("cleanup: uninstall outcome={outcome:?}");
    let installed_after = provider
        .installed()
        .await
        .map_err(|err| format!("cleanup: provider.installed() after uninstall failed: {err}"))?;
    if find_installed(&installed_after, &package.id).is_some() {
        return Err(format!(
            "cleanup: {TEST_PACKAGE_ID} is still present after cleanup uninstall ({} entries)",
            installed_after.len()
        ));
    }
    verify_machine_clean()
}

/// Independent checks that the machine has no trace of the test package: `winget list`,
/// the WinGet portable `Packages` directory and the WinGet `Links` directory.
fn verify_machine_clean() -> Result<(), String> {
    let status = std::process::Command::new("winget")
        .args([
            "list",
            "--id",
            TEST_PACKAGE_ID,
            "--exact",
            "--disable-interactivity",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|err| format!("failed to launch winget list: {err}"))?;
    println!(
        "machine check: winget list --id {TEST_PACKAGE_ID} --exact exit code = {:?}",
        status.code()
    );
    if status.success() {
        return Err(format!("winget list still finds {TEST_PACKAGE_ID}"));
    }

    let local_app_data =
        std::env::var_os("LOCALAPPDATA").ok_or_else(|| "LOCALAPPDATA is not set".to_owned())?;
    let winget_dir = PathBuf::from(local_app_data)
        .join("Microsoft")
        .join("WinGet");
    let packages_dir = winget_dir.join("Packages");
    let links_dir = winget_dir.join("Links");

    let mut leftovers = Vec::new();
    scan_dir_for(&packages_dir, &mut leftovers, |name| {
        let lower = name.to_ascii_lowercase();
        lower.contains("burntsushi") || lower.contains("ripgrep")
    })?;
    scan_dir_for(&links_dir, &mut leftovers, |name| {
        let lower = name.to_ascii_lowercase();
        lower == "rg" || lower == "rg.exe"
    })?;
    if !leftovers.is_empty() {
        return Err(format!(
            "leftover WinGet files after uninstall: {leftovers:?}"
        ));
    }
    println!("machine check: WinGet Packages and Links have no test package leftovers");
    Ok(())
}

fn scan_dir_for(
    dir: &Path,
    matches: &mut Vec<String>,
    predicate: impl Fn(&str) -> bool,
) -> Result<(), String> {
    if !dir.exists() {
        return Ok(());
    }
    let entries =
        std::fs::read_dir(dir).map_err(|err| format!("failed to read {}: {err}", dir.display()))?;
    for entry in entries {
        let entry =
            entry.map_err(|err| format!("failed to read {} entry: {err}", dir.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if predicate(&name) {
            matches.push(entry.path().display().to_string());
        }
    }
    Ok(())
}
