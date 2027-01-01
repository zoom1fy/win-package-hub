//! Mutation operations (`install`, `uninstall`, `upgrade`) on a [`ComSession`].
//!
//! Each mutation resolves the `CatalogPackage` (remote for install, installed for
//! uninstall/upgrade), fills the COM options object, starts the WinRT
//! `IAsyncOperationWithProgress`, forwards progress events to [`MutationContext`], observes
//! [`CancelToken`] and calls `IAsyncInfo.Cancel()` when requested, then maps the
//! `InstallResult`/`UninstallResult` into a public [`MutationOutcome`].

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows_core::{Interface, RuntimeType, HRESULT};
use windows_future::{
    AsyncOperationProgressHandler, AsyncOperationWithProgressCompletedHandler, AsyncStatus,
    IAsyncOperationWithProgress,
};

use super::bindings::{
    CatalogPackage, IInstallOptions5, IInstallOptions6, IInstallResult2, IPackageManager3,
    IUninstallOptions2, InstallOptions, InstallProgress, InstallResult, PackageCatalog,
    PackageFieldMatchOption, PackageInstallMode, PackageInstallScope, PackageMatchField,
    PackageUninstallMode, PackageUninstallScope, PackageVersionId, UninstallOptions,
    UninstallProgress, UninstallResult,
};
use super::classes::{activate, CLSID_INSTALL_OPTIONS, CLSID_UNINSTALL_OPTIONS};
use super::session::{collect_matches, create_filter, create_find_options, run_find, ComSession};
use super::util::{check, com_error, non_empty, nullable, vector_items};
use crate::error::WingetError;
use crate::mutation::{
    MutationContext, MutationMode, MutationOptions, MutationOutcome, MutationPhase,
    MutationProgress, MutationScope, MutationStatus, UninstallOptions as PublicUninstallOptions,
};

/// `%TEMP%` subdirectory used when no explicit log path is supplied.
const DEFAULT_LOG_DIR: &str = "win-package-hub-poc-logs";

/// `E_ABORT`: returned by `GetResults()` for a cancelled WinRT async operation.
const E_ABORT: i32 = 0x8000_4004u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_CANCELLED)`: alternative cancellation HRESULT.
const HRESULT_ERROR_CANCELLED: i32 = 0x8007_04C7u32 as i32;
/// `E_UNEXPECTED`, used only if `GetResults()` unexpectedly succeeds in the error state.
const E_UNEXPECTED: i32 = 0x8000_FFFFu32 as i32;

static LOG_SEQUENCE: AtomicU64 = AtomicU64::new(0);

enum WaitOutcome<T> {
    Completed(T),
    Cancelled,
}

impl ComSession {
    /// Installs (or upgrades to a specific version of) a package identified by `id`.
    pub(crate) fn install(
        &mut self,
        id: &str,
        source: Option<&str>,
        options: &MutationOptions,
        ctx: &MutationContext,
    ) -> Result<MutationOutcome, WingetError> {
        let id = validate_id(id)?;
        let source = validate_source(source)?;
        let log_path = resolve_log_path(id, options.log_path.as_deref())?;
        let correlation = resolve_correlation_data(options.correlation_data.as_deref())?;
        validate_install_options(options)?;

        if ctx.is_cancelled() {
            return Ok(cancelled_outcome(Some(log_path), Some(correlation)));
        }

        let package = self.resolve_install_package(id, source)?;
        let version_id = match options.version.as_deref() {
            Some(version) => Some(resolve_version_id(&package, id, version)?),
            None => None,
        };
        let install_options =
            build_install_options(options, &log_path, &correlation, version_id.as_ref())?;

        if ctx.is_cancelled() {
            return Ok(cancelled_outcome(Some(log_path), Some(correlation)));
        }

        let operation = check(
            "IPackageManager.InstallPackageAsync",
            self.manager()
                .InstallPackageAsync(&package, &install_options),
        )?;
        let result = match wait_with_progress(&operation, ctx)? {
            WaitOutcome::Cancelled => {
                return Ok(cancelled_outcome(Some(log_path), Some(correlation)));
            }
            WaitOutcome::Completed(result) => result,
        };
        let mut outcome = map_install_result(&result, &log_path, &correlation)?;
        if outcome.status.is_success() {
            outcome.installed_version = self.lookup_installed_version(id);
        }
        Ok(outcome)
    }

    /// Uninstalls an installed package identified by `id`.
    pub(crate) fn uninstall(
        &mut self,
        id: &str,
        source: Option<&str>,
        options: &PublicUninstallOptions,
        ctx: &MutationContext,
    ) -> Result<MutationOutcome, WingetError> {
        let id = validate_id(id)?;
        let source = validate_source(source)?;
        let log_path = resolve_log_path(id, options.log_path.as_deref())?;
        let correlation = resolve_correlation_data(options.correlation_data.as_deref())?;

        if ctx.is_cancelled() {
            return Ok(cancelled_outcome(Some(log_path), Some(correlation)));
        }

        let package = self.resolve_installed_package(id, source)?;
        let uninstall_options = build_uninstall_options(options, &log_path, &correlation)?;

        if ctx.is_cancelled() {
            return Ok(cancelled_outcome(Some(log_path), Some(correlation)));
        }

        let manager3 = check(
            "QueryInterface(IPackageManager3)",
            self.manager().cast::<IPackageManager3>(),
        )?;
        let operation = check(
            "IPackageManager3.UninstallPackageAsync",
            manager3.UninstallPackageAsync(&package, &uninstall_options),
        )?;
        let result = match wait_with_progress(&operation, ctx)? {
            WaitOutcome::Cancelled => {
                return Ok(cancelled_outcome(Some(log_path), Some(correlation)));
            }
            WaitOutcome::Completed(result) => result,
        };
        map_uninstall_result(&result, &log_path, &correlation)
    }

    /// Upgrades an installed package identified by `id`.
    pub(crate) fn upgrade(
        &mut self,
        id: &str,
        source: Option<&str>,
        options: &MutationOptions,
        ctx: &MutationContext,
    ) -> Result<MutationOutcome, WingetError> {
        let id = validate_id(id)?;
        let source = validate_source(source)?;
        let log_path = resolve_log_path(id, options.log_path.as_deref())?;
        let correlation = resolve_correlation_data(options.correlation_data.as_deref())?;
        validate_install_options(options)?;

        if ctx.is_cancelled() {
            return Ok(cancelled_outcome(Some(log_path), Some(correlation)));
        }

        let package = self.resolve_installed_package(id, source)?;
        let version_id = match options.version.as_deref() {
            Some(version) => Some(self.resolve_upgrade_version(&package, id, source, version)?),
            None => None,
        };
        let install_options =
            build_install_options(options, &log_path, &correlation, version_id.as_ref())?;

        if ctx.is_cancelled() {
            return Ok(cancelled_outcome(Some(log_path), Some(correlation)));
        }

        let manager3 = check(
            "QueryInterface(IPackageManager3)",
            self.manager().cast::<IPackageManager3>(),
        )?;
        let operation = check(
            "IPackageManager3.UpgradePackageAsync",
            manager3.UpgradePackageAsync(&package, &install_options),
        )?;
        let result = match wait_with_progress(&operation, ctx)? {
            WaitOutcome::Cancelled => {
                return Ok(cancelled_outcome(Some(log_path), Some(correlation)));
            }
            WaitOutcome::Completed(result) => result,
        };
        let mut outcome = map_install_result(&result, &log_path, &correlation)?;
        if outcome.status.is_success() {
            outcome.installed_version = self.lookup_installed_version(id);
        }
        Ok(outcome)
    }

    /// Resolves a remote `CatalogPackage` for install by exact id.
    fn resolve_install_package(
        &mut self,
        id: &str,
        source: Option<&str>,
    ) -> Result<CatalogPackage, WingetError> {
        let catalog = match source {
            Some(source) => self.ensure_source_catalog(source)?.0,
            None => self.ensure_search_catalog()?.clone(),
        };
        find_exact_in_catalog(&catalog, id)?.ok_or_else(|| WingetError::PackageNotFound {
            id: id.to_owned(),
            requested_source: source.map(str::to_owned),
        })
    }

    /// Resolves an installed `CatalogPackage` for uninstall/upgrade by exact id.
    fn resolve_installed_package(
        &mut self,
        id: &str,
        source: Option<&str>,
    ) -> Result<CatalogPackage, WingetError> {
        let catalog = match source {
            Some(source) => self.ensure_local_catalog_for_source(source)?.0,
            None => self.ensure_local_catalog()?.clone(),
        };
        let package = find_exact_in_catalog(&catalog, id)?
            .ok_or_else(|| WingetError::PackageNotInstalled { id: id.to_owned() })?;
        let installed = nullable(
            "CatalogPackage.InstalledVersion",
            package.InstalledVersion(),
        )?;
        if installed.is_none() {
            return Err(WingetError::PackageNotInstalled { id: id.to_owned() });
        }
        Ok(package)
    }

    /// Resolves the exact target version for an upgrade. Tries the installed/correlated
    /// package first and falls back to the remote package with the same id.
    fn resolve_upgrade_version(
        &mut self,
        installed: &CatalogPackage,
        id: &str,
        source: Option<&str>,
        version: &str,
    ) -> Result<PackageVersionId, WingetError> {
        if let Ok(version_id) = resolve_version_id(installed, id, version) {
            return Ok(version_id);
        }
        let remote = self.resolve_install_package(id, source)?;
        resolve_version_id(&remote, id, version)
    }

    /// Best-effort read-back of the installed version after a successful install/upgrade.
    ///
    /// The composite local catalog snapshots installed state when it is connected, so each
    /// attempt reconnects it first; the second attempt is a retry when the first read does
    /// not yet see the result of the mutation.
    fn lookup_installed_version(&mut self, id: &str) -> Option<String> {
        for _ in 0..2 {
            self.reset_local_catalog();
            let catalog = match self.ensure_local_catalog() {
                Ok(catalog) => catalog.clone(),
                Err(_) => continue,
            };
            let package = match find_exact_in_catalog(&catalog, id) {
                Ok(Some(package)) => package,
                _ => continue,
            };
            let installed = match nullable(
                "CatalogPackage.InstalledVersion",
                package.InstalledVersion(),
            ) {
                Ok(Some(installed)) => installed,
                _ => continue,
            };
            if let Some(version) = installed.Version().ok().and_then(non_empty) {
                return Some(version);
            }
        }
        None
    }
}

/// Finds a package by exact id (preferring case-sensitive equality, then
/// case-insensitive) in a single catalog.
///
/// Shared by the read-side `details` lookup so reads and mutations resolve package ids
/// the same way.
pub(super) fn find_exact_in_catalog(
    catalog: &PackageCatalog,
    id: &str,
) -> Result<Option<CatalogPackage>, WingetError> {
    let options = create_find_options(32)?;
    let filter = create_filter(
        PackageMatchField::Id,
        PackageFieldMatchOption::EqualsCaseInsensitive,
        id,
    )?;
    let selectors = check("FindPackagesOptions.Selectors", options.Selectors())?;
    check("Selectors.Append", selectors.Append(&filter))?;
    let result = run_find(catalog, &options)?;
    let (_, packages) = collect_matches(&result)?;
    let mut case_insensitive = None;
    for package in packages {
        let package_id = check("CatalogPackage.Id", package.Id())?;
        if package_id == id {
            return Ok(Some(package));
        }
        if case_insensitive.is_none() && package_id.eq_ignore_ascii_case(id) {
            case_insensitive = Some(package);
        }
    }
    Ok(case_insensitive)
}

/// Resolves an exact version string through `CatalogPackage.AvailableVersions`.
fn resolve_version_id(
    package: &CatalogPackage,
    id: &str,
    version: &str,
) -> Result<PackageVersionId, WingetError> {
    let vector = check(
        "CatalogPackage.AvailableVersions",
        package.AvailableVersions(),
    )?;
    let versions = vector_items(&vector, "AvailableVersions")?;
    for candidate in &versions {
        let candidate_version = check("PackageVersionId.Version", candidate.Version())?;
        if candidate_version == version {
            return Ok(candidate.clone());
        }
    }
    Err(WingetError::VersionNotFound {
        id: id.to_owned(),
        version: version.to_owned(),
    })
}

fn validate_id(id: &str) -> Result<&str, WingetError> {
    let id = id.trim();
    if id.is_empty() {
        return Err(WingetError::InvalidArgument("package id must not be empty"));
    }
    Ok(id)
}

fn validate_source(source: Option<&str>) -> Result<Option<&str>, WingetError> {
    match source {
        Some(source) => {
            let source = source.trim();
            if source.is_empty() {
                return Err(WingetError::InvalidArgument(
                    "source must not be empty when provided",
                ));
            }
            Ok(Some(source))
        }
        None => Ok(None),
    }
}

fn validate_install_options(options: &MutationOptions) -> Result<(), WingetError> {
    if let Some(version) = &options.version {
        if version.trim().is_empty() {
            return Err(WingetError::InvalidArgument(
                "version must not be empty when provided",
            ));
        }
    }
    if let Some(location) = &options.install_location {
        if location.trim().is_empty() {
            return Err(WingetError::InvalidArgument(
                "install_location must not be empty when provided",
            ));
        }
    }
    Ok(())
}

fn sanitize_component(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "package".to_owned()
    } else {
        sanitized
    }
}

fn default_log_path(id: &str) -> PathBuf {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let sequence = LOG_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(DEFAULT_LOG_DIR).join(format!(
        "{}-{millis}-{sequence}.log",
        sanitize_component(id)
    ))
}

/// Resolves and prepares the operation log file path (`InstallOptions.LogOutputPath`).
fn resolve_log_path(id: &str, requested: Option<&Path>) -> Result<String, WingetError> {
    let path = match requested {
        Some(path) if path.as_os_str().is_empty() => {
            return Err(WingetError::InvalidArgument(
                "log_path must not be empty when provided",
            ))
        }
        Some(path) if path.is_absolute() => path.to_path_buf(),
        Some(path) => {
            let current_dir = std::env::current_dir().map_err(|err| WingetError::LogPath {
                path: path.display().to_string(),
                reason: err.to_string(),
            })?;
            current_dir.join(path)
        }
        None => default_log_path(id),
    };
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| WingetError::LogPath {
                path: path.display().to_string(),
                reason: err.to_string(),
            })?;
        }
    }
    Ok(path.to_string_lossy().into_owned())
}

/// Validates caller-provided correlation JSON or generates `{"job_id":"poc-<uuid v7>"}`.
fn resolve_correlation_data(requested: Option<&str>) -> Result<String, WingetError> {
    match requested {
        Some(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Err(WingetError::InvalidArgument(
                    "correlation_data must not be empty when provided",
                ));
            }
            let parsed: serde_json::Value = serde_json::from_str(trimmed)
                .map_err(|_| WingetError::InvalidArgument("correlation_data must be valid JSON"))?;
            if !parsed.is_object() {
                return Err(WingetError::InvalidArgument(
                    "correlation_data must be a JSON object",
                ));
            }
            Ok(trimmed.to_owned())
        }
        None => {
            let job_id = format!("poc-{}", uuid::Uuid::now_v7());
            Ok(serde_json::json!({ "job_id": job_id }).to_string())
        }
    }
}

fn map_install_scope(scope: MutationScope) -> PackageInstallScope {
    match scope {
        MutationScope::Any => PackageInstallScope::Any,
        MutationScope::User => PackageInstallScope::User,
        MutationScope::Machine => PackageInstallScope::System,
    }
}

fn map_uninstall_scope(scope: MutationScope) -> PackageUninstallScope {
    match scope {
        MutationScope::Any => PackageUninstallScope::Any,
        MutationScope::User => PackageUninstallScope::User,
        MutationScope::Machine => PackageUninstallScope::System,
    }
}

fn map_install_mode(mode: MutationMode) -> PackageInstallMode {
    match mode {
        MutationMode::Default => PackageInstallMode::Default,
        MutationMode::Silent => PackageInstallMode::Silent,
        MutationMode::Interactive => PackageInstallMode::Interactive,
    }
}

fn map_uninstall_mode(mode: MutationMode) -> PackageUninstallMode {
    match mode {
        MutationMode::Default => PackageUninstallMode::Default,
        MutationMode::Silent => PackageUninstallMode::Silent,
        MutationMode::Interactive => PackageUninstallMode::Interactive,
    }
}

fn build_install_options(
    options: &MutationOptions,
    log_path: &str,
    correlation: &str,
    version_id: Option<&PackageVersionId>,
) -> Result<InstallOptions, WingetError> {
    let install_options =
        activate::<InstallOptions>(&CLSID_INSTALL_OPTIONS, "CoCreateInstance(InstallOptions)")?;
    if let Some(version_id) = version_id {
        check(
            "InstallOptions.SetPackageVersionId",
            install_options.SetPackageVersionId(version_id),
        )?;
    }
    if let Some(location) = &options.install_location {
        check(
            "InstallOptions.SetPreferredInstallLocation",
            install_options.SetPreferredInstallLocation(location),
        )?;
    }
    check(
        "InstallOptions.SetPackageInstallScope",
        install_options.SetPackageInstallScope(map_install_scope(options.scope)),
    )?;
    check(
        "InstallOptions.SetPackageInstallMode",
        install_options.SetPackageInstallMode(map_install_mode(options.mode)),
    )?;
    check(
        "InstallOptions.SetLogOutputPath",
        install_options.SetLogOutputPath(log_path),
    )?;
    check(
        "InstallOptions.SetCorrelationData",
        install_options.SetCorrelationData(correlation),
    )?;
    if options.accept_package_agreements {
        let options5 = check(
            "QueryInterface(IInstallOptions5)",
            install_options.cast::<IInstallOptions5>(),
        )?;
        check(
            "IInstallOptions5.SetAcceptPackageAgreements",
            options5.SetAcceptPackageAgreements(true),
        )?;
    }
    if options.skip_dependencies {
        let options6 = check(
            "QueryInterface(IInstallOptions6)",
            install_options.cast::<IInstallOptions6>(),
        )?;
        check(
            "IInstallOptions6.SetSkipDependencies",
            options6.SetSkipDependencies(true),
        )?;
    }
    Ok(install_options)
}

fn build_uninstall_options(
    options: &PublicUninstallOptions,
    log_path: &str,
    correlation: &str,
) -> Result<UninstallOptions, WingetError> {
    let uninstall_options = activate::<UninstallOptions>(
        &CLSID_UNINSTALL_OPTIONS,
        "CoCreateInstance(UninstallOptions)",
    )?;
    check(
        "UninstallOptions.SetPackageUninstallMode",
        uninstall_options.SetPackageUninstallMode(map_uninstall_mode(options.mode)),
    )?;
    if options.scope != MutationScope::Any {
        let options2 = check(
            "QueryInterface(IUninstallOptions2)",
            uninstall_options.cast::<IUninstallOptions2>(),
        )?;
        check(
            "IUninstallOptions2.SetPackageUninstallScope",
            options2.SetPackageUninstallScope(map_uninstall_scope(options.scope)),
        )?;
    }
    check(
        "UninstallOptions.SetLogOutputPath",
        uninstall_options.SetLogOutputPath(log_path),
    )?;
    check(
        "UninstallOptions.SetCorrelationData",
        uninstall_options.SetCorrelationData(correlation),
    )?;
    Ok(uninstall_options)
}

fn map_install_progress(raw: InstallProgress) -> MutationProgress {
    MutationProgress {
        phase: MutationPhase::from_install_state(raw.state.0),
        raw_state: raw.state.0,
        bytes_downloaded: raw.bytes_downloaded,
        bytes_required: raw.bytes_required,
        download_fraction: raw.download_progress,
        install_fraction: raw.installation_progress,
    }
}

fn map_uninstall_progress(raw: UninstallProgress) -> MutationProgress {
    MutationProgress {
        phase: MutationPhase::from_uninstall_state(raw.state.0),
        raw_state: raw.state.0,
        bytes_downloaded: 0,
        bytes_required: 0,
        download_fraction: 0.0,
        install_fraction: raw.uninstallation_progress,
    }
}

fn is_cancel_hresult(code: i32) -> bool {
    code == E_ABORT || code == HRESULT_ERROR_CANCELLED
}

/// Conversion from the WinRT progress struct (received by value for copy structs) to the
/// public progress DTO.
trait ProgressSample: RuntimeType + Copy + Send + Sync + 'static {
    fn from_ref(value: windows_core::Ref<'_, Self>) -> Self;
    fn to_progress(self) -> MutationProgress;
}

impl ProgressSample for InstallProgress {
    fn from_ref(value: windows_core::Ref<'_, Self>) -> Self {
        value
    }

    fn to_progress(self) -> MutationProgress {
        map_install_progress(self)
    }
}

impl ProgressSample for UninstallProgress {
    fn from_ref(value: windows_core::Ref<'_, Self>) -> Self {
        value
    }

    fn to_progress(self) -> MutationProgress {
        map_uninstall_progress(self)
    }
}

/// Waits for a WinRT `IAsyncOperationWithProgress`, forwarding progress events and
/// cancelling the operation when `ctx`'s token is set.
fn wait_with_progress<TResult, TProgress>(
    operation: &IAsyncOperationWithProgress<TResult, TProgress>,
    ctx: &MutationContext,
) -> Result<WaitOutcome<TResult>, WingetError>
where
    TResult: RuntimeType + Clone + 'static,
    TProgress: ProgressSample,
{
    let progress_ctx = ctx.clone();
    let progress_handler =
        AsyncOperationProgressHandler::<TResult, TProgress>::new(move |_sender, progress| {
            progress_ctx.emit(TProgress::from_ref(progress).to_progress());
            Ok(())
        });
    // Keep `progress_handler` alive until the operation completes.
    if let Err(err) = operation.SetProgress(&progress_handler) {
        let _ = operation.Cancel();
        return Err(com_error("IAsyncOperationWithProgress.SetProgress", err));
    }

    let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);
    let completed_handler = AsyncOperationWithProgressCompletedHandler::<TResult, TProgress>::new(
        move |_sender, _status| {
            let _ = done_tx.try_send(());
            Ok(())
        },
    );
    if let Err(err) = operation.SetCompleted(&completed_handler) {
        let _ = operation.Cancel();
        return Err(com_error("IAsyncOperationWithProgress.SetCompleted", err));
    }

    let mut cancel_sent = false;
    let mut cancel_error: Option<WingetError> = None;
    loop {
        if !cancel_sent && ctx.is_cancelled() {
            cancel_sent = true;
            if let Err(err) = operation.Cancel() {
                cancel_error = Some(com_error("IAsyncOperationWithProgress.Cancel", err));
            }
        }
        match done_rx.recv_timeout(Duration::from_millis(20)) {
            Ok(()) => break,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(WingetError::WorkerUnavailable(
                    "WinRT completion channel was disconnected".to_owned(),
                ));
            }
        }
    }

    let status = match operation.Status() {
        Ok(status) => status,
        Err(err) => return Err(com_error("IAsyncOperationWithProgress.Status", err)),
    };
    if status.0 == AsyncStatus::Canceled.0 {
        return Ok(WaitOutcome::Cancelled);
    }
    if status.0 == AsyncStatus::Completed.0 {
        let result = check(
            "IAsyncOperationWithProgress.GetResults",
            operation.GetResults(),
        )?;
        return Ok(WaitOutcome::Completed(result));
    }
    if status.0 == AsyncStatus::Error.0 {
        let err = match operation.GetResults() {
            Err(err) => err,
            Ok(_) => windows_core::Error::from_hresult(HRESULT(E_UNEXPECTED)),
        };
        if cancel_sent && is_cancel_hresult(err.code().0) {
            return Ok(WaitOutcome::Cancelled);
        }
        if let Some(cancel_error) = cancel_error {
            return Err(cancel_error);
        }
        return Err(com_error("IAsyncOperationWithProgress.GetResults", err));
    }
    Err(WingetError::WorkerUnavailable(
        "WinRT completion handler fired while the operation is still running".to_owned(),
    ))
}

fn cancelled_outcome(log_path: Option<String>, correlation: Option<String>) -> MutationOutcome {
    MutationOutcome {
        status: MutationStatus::Cancelled,
        installed_version: None,
        reboot_required: false,
        extended_error_code: None,
        installer_error_code: None,
        message: Some("operation was cancelled".to_owned()),
        log_path,
        correlation_data: correlation,
    }
}

fn outcome_message(
    status: MutationStatus,
    extended_error_code: Option<i32>,
    installer_error_code: Option<u32>,
) -> Option<String> {
    if status.is_success() {
        return None;
    }
    let mut parts = vec![status.to_string()];
    if let Some(code) = extended_error_code {
        let text = windows_core::Error::from_hresult(HRESULT(code)).message();
        if text.is_empty() {
            parts.push(format!("extended error 0x{:08X}", code as u32));
        } else {
            parts.push(format!("extended error 0x{:08X}: {text}", code as u32));
        }
    }
    if let Some(code) = installer_error_code {
        if code != 0 {
            parts.push(format!("installer error code {code} (0x{code:08X})"));
        }
    }
    Some(parts.join("; "))
}

fn map_install_result(
    result: &InstallResult,
    log_path: &str,
    correlation: &str,
) -> Result<MutationOutcome, WingetError> {
    let raw_status = check("InstallResult.Status", result.Status())?;
    let status = MutationStatus::from_install_status(raw_status.0);
    let reboot_required = check("InstallResult.RebootRequired", result.RebootRequired())?;
    let extended = check(
        "InstallResult.ExtendedErrorCode",
        result.ExtendedErrorCode(),
    )?;
    let extended_error_code = (extended.0 != 0).then_some(extended.0);
    let installer_error_code = result
        .cast::<IInstallResult2>()
        .ok()
        .and_then(|result2| result2.InstallerErrorCode().ok());
    let correlation_data = check("InstallResult.CorrelationData", result.CorrelationData())
        .ok()
        .and_then(non_empty)
        .or_else(|| Some(correlation.to_owned()));
    let message = outcome_message(status, extended_error_code, installer_error_code);
    Ok(MutationOutcome {
        status,
        installed_version: None,
        reboot_required,
        extended_error_code,
        installer_error_code,
        message,
        log_path: Some(log_path.to_owned()),
        correlation_data,
    })
}

fn map_uninstall_result(
    result: &UninstallResult,
    log_path: &str,
    correlation: &str,
) -> Result<MutationOutcome, WingetError> {
    let raw_status = check("UninstallResult.Status", result.Status())?;
    let status = MutationStatus::from_uninstall_status(raw_status.0);
    let reboot_required = check("UninstallResult.RebootRequired", result.RebootRequired())?;
    let extended = check(
        "UninstallResult.ExtendedErrorCode",
        result.ExtendedErrorCode(),
    )?;
    let extended_error_code = (extended.0 != 0).then_some(extended.0);
    let installer_error_code = result.UninstallerErrorCode().ok();
    let correlation_data = check("UninstallResult.CorrelationData", result.CorrelationData())
        .ok()
        .and_then(non_empty)
        .or_else(|| Some(correlation.to_owned()));
    let message = outcome_message(status, extended_error_code, installer_error_code);
    Ok(MutationOutcome {
        status,
        installed_version: None,
        reboot_required,
        extended_error_code,
        installer_error_code,
        message,
        log_path: Some(log_path.to_owned()),
        correlation_data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::com::bindings::{
        InstallResultStatus, PackageInstallProgressState, PackageUninstallProgressState,
        UninstallResultStatus,
    };

    #[test]
    fn status_mapping_matches_generated_install_enum() {
        let cases = [
            (InstallResultStatus::Ok, MutationStatus::Success),
            (
                InstallResultStatus::BlockedByPolicy,
                MutationStatus::BlockedByPolicy,
            ),
            (
                InstallResultStatus::CatalogError,
                MutationStatus::CatalogError,
            ),
            (
                InstallResultStatus::InternalError,
                MutationStatus::InternalError,
            ),
            (
                InstallResultStatus::InvalidOptions,
                MutationStatus::InvalidOptions,
            ),
            (
                InstallResultStatus::DownloadError,
                MutationStatus::DownloadError,
            ),
            (
                InstallResultStatus::InstallError,
                MutationStatus::InstallError,
            ),
            (
                InstallResultStatus::ManifestError,
                MutationStatus::ManifestError,
            ),
            (
                InstallResultStatus::NoApplicableInstallers,
                MutationStatus::NoApplicableInstallers,
            ),
            (
                InstallResultStatus::NoApplicableUpgrade,
                MutationStatus::NoApplicableUpgrade,
            ),
            (
                InstallResultStatus::PackageAgreementsNotAccepted,
                MutationStatus::PackageAgreementsNotAccepted,
            ),
        ];
        for (raw, expected) in cases {
            assert_eq!(MutationStatus::from_install_status(raw.0), expected);
        }
    }

    #[test]
    fn status_mapping_matches_generated_uninstall_enum() {
        let cases = [
            (UninstallResultStatus::Ok, MutationStatus::Success),
            (
                UninstallResultStatus::BlockedByPolicy,
                MutationStatus::BlockedByPolicy,
            ),
            (
                UninstallResultStatus::CatalogError,
                MutationStatus::CatalogError,
            ),
            (
                UninstallResultStatus::InternalError,
                MutationStatus::InternalError,
            ),
            (
                UninstallResultStatus::InvalidOptions,
                MutationStatus::InvalidOptions,
            ),
            (
                UninstallResultStatus::UninstallError,
                MutationStatus::UninstallError,
            ),
            (
                UninstallResultStatus::ManifestError,
                MutationStatus::ManifestError,
            ),
        ];
        for (raw, expected) in cases {
            assert_eq!(MutationStatus::from_uninstall_status(raw.0), expected);
        }
    }

    #[test]
    fn progress_mapping_matches_generated_states() {
        let install = InstallProgress {
            state: PackageInstallProgressState::Downloading,
            bytes_downloaded: 12,
            bytes_required: 100,
            download_progress: 0.12,
            installation_progress: 0.0,
        };
        let mapped = map_install_progress(install);
        assert_eq!(mapped.phase, MutationPhase::Downloading);
        assert_eq!(mapped.raw_state, PackageInstallProgressState::Downloading.0);
        assert_eq!(mapped.bytes_downloaded, 12);
        assert_eq!(mapped.bytes_required, 100);
        assert_eq!(mapped.download_fraction, 0.12);
        assert_eq!(mapped.install_fraction, 0.0);

        let uninstall = UninstallProgress {
            state: PackageUninstallProgressState::Uninstalling,
            uninstallation_progress: 0.5,
        };
        let mapped = map_uninstall_progress(uninstall);
        assert_eq!(mapped.phase, MutationPhase::Uninstalling);
        assert_eq!(mapped.install_fraction, 0.5);
        assert_eq!(mapped.bytes_required, 0);
    }

    #[test]
    fn correlation_data_is_validated_and_generated() {
        assert!(resolve_correlation_data(Some("not json")).is_err());
        assert!(resolve_correlation_data(Some("[1,2]")).is_err());
        assert!(resolve_correlation_data(Some("  ")).is_err());
        assert_eq!(
            resolve_correlation_data(Some(r#"{"job_id":"job-1"}"#)).unwrap(),
            r#"{"job_id":"job-1"}"#
        );
        let generated = resolve_correlation_data(None).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&generated).unwrap();
        let job_id = parsed["job_id"].as_str().unwrap();
        assert!(job_id.starts_with("poc-"), "{job_id}");
    }

    #[test]
    fn default_log_path_uses_temp_directory_and_sanitizes_id() {
        let path = default_log_path("Foo/Bar:Baz");
        let text = path.to_string_lossy();
        assert!(text.contains(DEFAULT_LOG_DIR), "{text}");
        assert!(text.ends_with(".log"), "{text}");
        assert!(text.contains("Foo_Bar_Baz-"), "{text}");
    }
}
