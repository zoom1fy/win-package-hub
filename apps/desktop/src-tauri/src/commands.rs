//! Tauri commands.
//!
//! Every command is a thin `#[tauri::command]` wrapper that extracts [`DesktopState`] (or the
//! [`AppHandle`] for `ui_ready`) and delegates to a `*_impl` function taking `&AppService`.
//! The `*_impl` functions hold all argument conversion, service calls and error mapping, so
//! they are covered by tests without a Tauri runtime or WebView.

use std::path::Path;

use tauri::{AppHandle, Manager, State};
use wingui_core::PackageRef;
use wingui_runtime::{AppError, AppService, HistoryQuery, SubmitRequest};

use crate::bootstrap::{app_logs_dir, RuntimeMode};
use crate::diagnostics::collect_diagnostics;
use crate::ipc::{
    parse_batch_id, parse_job_id, parse_provider_id, ApiError, AppSnapshotDto, BatchSnapshotDto,
    DiagnosticsDto, ExportDiagnosticsResultDto, FrontendErrorDto, HelperStateDto, HistoryPageDto,
    HistoryQueryDto, InstalledPackageDto, JobSnapshotDto, ListInstalledRequestDto,
    ListUpgradesRequestDto, PackageDetailsDto, PackageRefDto, ProviderStatusDto, SearchRequestDto,
    SearchResultDto, SettingsDto, SourceInfoDto, SubmitRequestDto, SubmitResultDto,
    UpgradeCandidateDto,
};
use crate::state::DesktopState;

/// Label of the main window configured in `tauri.conf.json`.
pub const MAIN_WINDOW_LABEL: &str = "main";

/// Shows and focuses the `main` window.
///
/// Called from the `ui_ready` command and from the startup fallback timer when the frontend
/// never reaches `ui_ready`.
pub fn show_main_window(app: &AppHandle) -> Result<(), ApiError> {
    let window = app.get_webview_window(MAIN_WINDOW_LABEL).ok_or_else(|| {
        ApiError::window_unavailable(format!("window `{MAIN_WINDOW_LABEL}` was not found"))
    })?;
    window
        .show()
        .map_err(|error| ApiError::window_error(error.to_string()))?;
    let _ = window.unminimize();
    window
        .set_focus()
        .map_err(|error| ApiError::window_error(error.to_string()))?;
    Ok(())
}

/// Marks the UI as ready and shows/focuses the main window.
///
/// The window is created hidden (`visible: false`); the frontend calls this after it has
/// subscribed to `app://event` and applied `app_snapshot()`.
#[tauri::command]
pub async fn ui_ready(app: AppHandle) -> Result<(), ApiError> {
    // If the user already hid the window to the tray before the frontend finished its initial
    // sync, the window stays hidden: only an explicit user action (tray click/menu, second
    // instance launch) brings it back. (Kept out of the doc comment so the generated
    // `bindings.ts` stays unchanged.)
    let dismissed = match app.try_state::<DesktopState>() {
        Some(state) => {
            state.mark_ui_ready();
            state.is_window_dismissed()
        }
        None => false,
    };
    if dismissed {
        tracing::info!("ui_ready received after the window was hidden to tray; keeping it hidden");
        return Ok(());
    }
    show_main_window(&app)
}

// ---------------------------------------------------------------------------------------------
// Snapshot and settings
// ---------------------------------------------------------------------------------------------

/// Returns the consistent application snapshot (initial sync and resync after lag).
pub fn app_snapshot_impl(svc: &AppService) -> AppSnapshotDto {
    svc.snapshot().into()
}

/// Returns the consistent application snapshot.
#[tauri::command]
pub async fn app_snapshot(state: State<'_, DesktopState>) -> Result<AppSnapshotDto, ApiError> {
    Ok(app_snapshot_impl(state.service()))
}

/// Returns the current settings.
pub fn get_settings_impl(svc: &AppService) -> SettingsDto {
    svc.get_settings().into()
}

/// Returns the current settings.
#[tauri::command]
pub async fn get_settings(state: State<'_, DesktopState>) -> Result<SettingsDto, ApiError> {
    Ok(get_settings_impl(state.service()))
}

/// Validates, persists and applies new settings; returns the stored value.
///
/// On failure nothing changes and the runtime error is mapped to [`ApiError`] (for example
/// `invalid_request` for out-of-range retention values).
pub fn update_settings_impl(
    svc: &AppService,
    settings: SettingsDto,
) -> Result<SettingsDto, ApiError> {
    let updated = svc.update_settings(settings.into())?;
    Ok(updated.into())
}

/// Validates, persists and applies new settings; returns the stored value.
#[tauri::command]
pub async fn update_settings(
    state: State<'_, DesktopState>,
    settings: SettingsDto,
) -> Result<SettingsDto, ApiError> {
    update_settings_impl(state.service(), settings)
}

// ---------------------------------------------------------------------------------------------
// Catalog
// ---------------------------------------------------------------------------------------------

/// Searches packages in one provider.
pub async fn search_packages_impl(
    svc: &AppService,
    req: SearchRequestDto,
) -> Result<SearchResultDto, ApiError> {
    let provider = parse_provider_id(&req.provider)?;
    let query = wingui_core::SearchQuery::try_from(req.query)?;
    let result = svc.search(&provider, query).await?;
    Ok(result.into())
}

/// Searches packages in one provider (`req.provider`).
#[tauri::command]
pub async fn search_packages(
    state: State<'_, DesktopState>,
    req: SearchRequestDto,
) -> Result<SearchResultDto, ApiError> {
    search_packages_impl(state.service(), req).await
}

/// Returns package details; the `provider` argument must match `package.provider`.
pub async fn get_package_details_impl(
    svc: &AppService,
    provider: &str,
    package: PackageRefDto,
) -> Result<PackageDetailsDto, ApiError> {
    if package.provider != provider {
        return Err(ApiError::invalid_request(format!(
            "package.provider `{}` does not match the `provider` argument `{provider}`",
            package.provider
        )));
    }
    let package = PackageRef::try_from(package)?;
    let details = svc.details(&package).await?;
    Ok(details.into())
}

/// Returns package details for `package` owned by `provider`.
#[tauri::command]
pub async fn get_package_details(
    state: State<'_, DesktopState>,
    provider: String,
    package: PackageRefDto,
) -> Result<PackageDetailsDto, ApiError> {
    get_package_details_impl(state.service(), &provider, package).await
}

/// Lists installed packages, optionally restricted to one provider.
///
/// `req.provider = Some(id)` uses the per-provider query cache path
/// (`QueryService::installed_for`), so an unknown provider yields `provider_not_found`;
/// `None` aggregates every registered provider.
pub async fn list_installed_impl(
    svc: &AppService,
    req: ListInstalledRequestDto,
) -> Result<Vec<InstalledPackageDto>, ApiError> {
    let provider = match req.provider.as_deref() {
        Some(provider) => Some(parse_provider_id(provider)?),
        None => None,
    };
    let installed = match req.limit {
        Some(0) => {
            return Err(ApiError::invalid_request(
                "installed preview limit must be at least 1",
            ))
        }
        Some(limit) => {
            svc.query()
                .installed_limited(provider.as_ref(), limit)
                .await?
        }
        None => match provider {
            Some(provider) => svc.query().installed_for(&provider, req.force).await?,
            None => svc.installed(req.force).await?,
        },
    };
    Ok(installed.into_iter().map(Into::into).collect())
}

/// Lists installed packages (`req.provider` filters by provider, `req.force` bypasses the cache).
#[tauri::command]
pub async fn list_installed(
    state: State<'_, DesktopState>,
    req: ListInstalledRequestDto,
) -> Result<Vec<InstalledPackageDto>, ApiError> {
    list_installed_impl(state.service(), req).await
}

/// Lists available upgrades, optionally restricted to one provider.
pub async fn list_upgrades_impl(
    svc: &AppService,
    req: ListUpgradesRequestDto,
) -> Result<Vec<UpgradeCandidateDto>, ApiError> {
    let upgrades = match req.provider.as_deref() {
        Some(provider) => {
            let provider = parse_provider_id(provider)?;
            svc.query().upgrades_for(&provider, req.force).await?
        }
        None => svc.upgrades(req.force).await?,
    };
    Ok(upgrades.into_iter().map(Into::into).collect())
}

/// Lists available upgrades (`req.provider` filters by provider, `req.force` bypasses the cache).
#[tauri::command]
pub async fn list_upgrades(
    state: State<'_, DesktopState>,
    req: ListUpgradesRequestDto,
) -> Result<Vec<UpgradeCandidateDto>, ApiError> {
    list_upgrades_impl(state.service(), req).await
}

/// Lists the configured package sources of one provider (read-only).
///
/// The returned `name` values are the ones accepted by `SearchQueryDto.sources`. Unknown
/// providers yield `provider_not_found`; malformed provider ids yield `invalid_request`.
pub async fn list_sources_impl(
    svc: &AppService,
    provider: &str,
) -> Result<Vec<SourceInfoDto>, ApiError> {
    let provider = parse_provider_id(provider)?;
    let sources = svc.list_sources(&provider).await?;
    Ok(sources.into_iter().map(Into::into).collect())
}

/// Lists the configured package sources of `provider` (read-only).
#[tauri::command]
pub async fn list_sources(
    state: State<'_, DesktopState>,
    provider: String,
) -> Result<Vec<SourceInfoDto>, ApiError> {
    list_sources_impl(state.service(), &provider).await
}

/// Runs the provider health check and caches/publishes the result (`ProviderStatusChanged`).
pub async fn refresh_provider_status_impl(
    svc: &AppService,
    provider: &str,
) -> Result<ProviderStatusDto, ApiError> {
    let provider = parse_provider_id(provider)?;
    let status = svc.refresh_provider_status(&provider).await?;
    Ok(status.into())
}

/// Runs the health check of `provider` and returns its fresh status.
#[tauri::command]
pub async fn refresh_provider_status(
    state: State<'_, DesktopState>,
    provider: String,
) -> Result<ProviderStatusDto, ApiError> {
    refresh_provider_status_impl(state.service(), &provider).await
}

// ---------------------------------------------------------------------------------------------
// Elevated helper
// ---------------------------------------------------------------------------------------------

/// Returns the current elevated helper state.
pub fn helper_state_impl(svc: &AppService) -> HelperStateDto {
    svc.helper_state().into()
}

/// Stops the elevated helper (`Shutdown`, then terminate if it does not exit in time).
///
/// Returns the resulting helper state (`inactive`). Fails with `conflict` while an elevated
/// job is active; an idle or inactive helper is a no-op.
pub async fn helper_stop_impl(svc: &AppService) -> Result<HelperStateDto, ApiError> {
    Ok(svc.helper_stop().await?.into())
}

/// Stops the elevated helper and returns the resulting state.
#[tauri::command]
pub async fn helper_stop(state: State<'_, DesktopState>) -> Result<HelperStateDto, ApiError> {
    helper_stop_impl(state.service()).await
}

/// Stops the elevated helper; the next machine-scope job launches a fresh helper (UAC again).
///
/// Returns the resulting helper state (`inactive`). Fails with `conflict` while an elevated
/// job is active.
pub async fn helper_restart_impl(svc: &AppService) -> Result<HelperStateDto, ApiError> {
    Ok(svc.helper_restart().await?.into())
}

/// Stops the elevated helper and returns the resulting state; the next elevated job
/// launches a fresh helper (UAC again).
#[tauri::command]
pub async fn helper_restart(state: State<'_, DesktopState>) -> Result<HelperStateDto, ApiError> {
    helper_restart_impl(state.service()).await
}

// ---------------------------------------------------------------------------------------------
// Jobs and batches
// ---------------------------------------------------------------------------------------------

/// Submits a single job or an `upgrade_all` batch.
pub async fn submit_job_impl(
    svc: &AppService,
    req: SubmitRequestDto,
) -> Result<SubmitResultDto, ApiError> {
    let request = SubmitRequest::try_from(req)?;
    let result = svc.submit(request).await?;
    Ok(result.into())
}

/// Submits a single job or an `upgrade_all` batch (`req.action` selects the variant).
#[tauri::command]
pub async fn submit_job(
    state: State<'_, DesktopState>,
    req: SubmitRequestDto,
) -> Result<SubmitResultDto, ApiError> {
    submit_job_impl(state.service(), req).await
}

/// Cancels a job (`job_id` is a UUID string).
pub async fn cancel_job_impl(svc: &AppService, job_id: &str) -> Result<JobSnapshotDto, ApiError> {
    let id = parse_job_id(job_id)?;
    let snapshot = svc.cancel_job(id).await?;
    Ok(snapshot.into())
}

/// Cancels a job by id.
#[tauri::command]
pub async fn cancel_job(
    state: State<'_, DesktopState>,
    job_id: String,
) -> Result<JobSnapshotDto, ApiError> {
    cancel_job_impl(state.service(), &job_id).await
}

/// Cancels all unfinished jobs of a batch (`batch_id` is a UUID string).
pub async fn cancel_batch_impl(
    svc: &AppService,
    batch_id: &str,
) -> Result<BatchSnapshotDto, ApiError> {
    let id = parse_batch_id(batch_id)?;
    let snapshot = svc.cancel_batch(id).await?;
    Ok(snapshot.into())
}

/// Cancels all unfinished jobs of a batch by id.
#[tauri::command]
pub async fn cancel_batch(
    state: State<'_, DesktopState>,
    batch_id: String,
) -> Result<BatchSnapshotDto, ApiError> {
    cancel_batch_impl(state.service(), &batch_id).await
}

/// Retries a failed job with a retryable error as a new job (same request, new id).
pub async fn retry_job_impl(svc: &AppService, job_id: &str) -> Result<SubmitResultDto, ApiError> {
    let id = parse_job_id(job_id)?;
    let result = svc.retry_job(id).await?;
    Ok(result.into())
}

/// Retries a failed job by id.
#[tauri::command]
pub async fn retry_job(
    state: State<'_, DesktopState>,
    job_id: String,
) -> Result<SubmitResultDto, ApiError> {
    retry_job_impl(state.service(), &job_id).await
}

/// Active jobs in submission order.
pub fn list_jobs_impl(svc: &AppService) -> Vec<JobSnapshotDto> {
    svc.list_jobs().into_iter().map(Into::into).collect()
}

/// Active jobs in submission order.
#[tauri::command]
pub async fn list_jobs(state: State<'_, DesktopState>) -> Result<Vec<JobSnapshotDto>, ApiError> {
    Ok(list_jobs_impl(state.service()))
}

/// Snapshot of one job (active, recently finished, or from history).
pub async fn get_job_impl(svc: &AppService, job_id: &str) -> Result<JobSnapshotDto, ApiError> {
    let id = parse_job_id(job_id)?;
    let snapshot = svc.get_job(id).await?;
    Ok(snapshot.into())
}

/// Snapshot of one job by id.
#[tauri::command]
pub async fn get_job(
    state: State<'_, DesktopState>,
    job_id: String,
) -> Result<JobSnapshotDto, ApiError> {
    get_job_impl(state.service(), &job_id).await
}

/// Batches created in this session, in creation order.
pub fn list_batches_impl(svc: &AppService) -> Vec<BatchSnapshotDto> {
    svc.list_batches().into_iter().map(Into::into).collect()
}

/// Batches created in this session, in creation order.
#[tauri::command]
pub async fn list_batches(
    state: State<'_, DesktopState>,
) -> Result<Vec<BatchSnapshotDto>, ApiError> {
    Ok(list_batches_impl(state.service()))
}

/// Snapshot of one batch created in this session.
pub fn get_batch_impl(svc: &AppService, batch_id: &str) -> Result<BatchSnapshotDto, ApiError> {
    let id = parse_batch_id(batch_id)?;
    let snapshot = svc.get_batch(id)?;
    Ok(snapshot.into())
}

/// Snapshot of one batch by id.
#[tauri::command]
pub async fn get_batch(
    state: State<'_, DesktopState>,
    batch_id: String,
) -> Result<BatchSnapshotDto, ApiError> {
    get_batch_impl(state.service(), &batch_id)
}

// ---------------------------------------------------------------------------------------------
// History and logs
// ---------------------------------------------------------------------------------------------

/// Pages persisted job history (newest first).
pub async fn list_history_impl(
    svc: &AppService,
    query: HistoryQueryDto,
) -> Result<HistoryPageDto, ApiError> {
    let query = HistoryQuery::try_from(query)?;
    let page = svc.list_history(query).await?;
    Ok(page.into())
}

/// Pages persisted job history. Omitted query fields use the defaults (limit 50, offset 0).
#[tauri::command]
pub async fn list_history(
    state: State<'_, DesktopState>,
    query: HistoryQueryDto,
) -> Result<HistoryPageDto, ApiError> {
    list_history_impl(state.service(), query).await
}

/// Returns the job log (whole file, or at most `tail_bytes` from the end).
///
/// A job without log output and an unknown job id both yield an empty string, so polling never
/// fails on a stale id.
pub async fn get_job_log_impl(
    svc: &AppService,
    job_id: &str,
    tail_bytes: Option<usize>,
) -> Result<String, ApiError> {
    let id = parse_job_id(job_id)?;
    let log = svc.get_job_log(id, tail_bytes).await?;
    Ok(log)
}

/// Returns the job log by id, optionally limited to the last `tail_bytes` bytes.
#[tauri::command]
pub async fn get_job_log(
    state: State<'_, DesktopState>,
    job_id: String,
    tail_bytes: Option<usize>,
) -> Result<String, ApiError> {
    get_job_log_impl(state.service(), &job_id, tail_bytes).await
}

// ---------------------------------------------------------------------------------------------
// Diagnostics and frontend error reporting
// ---------------------------------------------------------------------------------------------

/// Maximum length (bytes) of each frontend error text field accepted by the backend.
pub const FRONTEND_ERROR_MAX_BYTES: usize = 16 * 1024;

/// Truncates `value` to at most `max_bytes` bytes on a UTF-8 character boundary.
fn truncate_utf8(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

/// Validates/normalizes a frontend error payload: every field is truncated to
/// [`FRONTEND_ERROR_MAX_BYTES`]. Exposed for tests.
pub fn sanitize_frontend_error(payload: FrontendErrorDto) -> FrontendErrorDto {
    FrontendErrorDto {
        message: truncate_utf8(&payload.message, FRONTEND_ERROR_MAX_BYTES),
        stack: payload
            .stack
            .map(|value| truncate_utf8(&value, FRONTEND_ERROR_MAX_BYTES)),
        component_stack: payload
            .component_stack
            .map(|value| truncate_utf8(&value, FRONTEND_ERROR_MAX_BYTES)),
        route: payload
            .route
            .map(|value| truncate_utf8(&value, FRONTEND_ERROR_MAX_BYTES)),
    }
}

/// Logs a frontend-reported error (`tracing::error!` with `kind = "frontend"`); never fails.
pub fn report_frontend_error_impl(payload: FrontendErrorDto) -> Result<(), ApiError> {
    let payload = sanitize_frontend_error(payload);
    tracing::error!(
        kind = "frontend",
        route = payload.route.as_deref().unwrap_or(""),
        message = %payload.message,
        stack = payload.stack.as_deref().unwrap_or(""),
        component_stack = payload.component_stack.as_deref().unwrap_or(""),
        "frontend error reported"
    );
    Ok(())
}

/// Reports a frontend error (React error boundary). Fields are truncated to 16 KiB.
#[tauri::command]
pub async fn report_frontend_error(payload: FrontendErrorDto) -> Result<(), ApiError> {
    report_frontend_error_impl(payload)
}

/// Collects the complete diagnostics snapshot (never fails; partial problems go to warnings).
pub async fn get_diagnostics_impl(
    svc: &AppService,
    data_dir: &Path,
    runtime_mode: RuntimeMode,
) -> DiagnosticsDto {
    collect_diagnostics(svc, data_dir, runtime_mode).await
}

/// Returns the diagnostics snapshot (structured fields + human-readable `text`).
#[tauri::command]
pub async fn get_diagnostics(state: State<'_, DesktopState>) -> Result<DiagnosticsDto, ApiError> {
    Ok(get_diagnostics_impl(state.service(), state.data_dir(), state.runtime_mode()).await)
}

/// Writes the diagnostics text to `path` (helper for `export_diagnostics`, testable without
/// a dialog).
pub fn write_diagnostics_file(
    path: &Path,
    text: &str,
) -> Result<ExportDiagnosticsResultDto, ApiError> {
    std::fs::write(path, text.as_bytes()).map_err(|error| ApiError::from(AppError::Io(error)))?;
    Ok(ExportDiagnosticsResultDto {
        saved: true,
        path: Some(path.to_string_lossy().into_owned()),
        bytes: text.len(),
    })
}

/// Collects diagnostics, opens the native save dialog in Rust (the WebView never supplies a
/// path), and writes the UTF-8 report. Cancelling the dialog returns `saved: false`.
pub async fn export_diagnostics_with_dialog(
    svc: &AppService,
    data_dir: &Path,
    runtime_mode: RuntimeMode,
) -> Result<ExportDiagnosticsResultDto, ApiError> {
    let diagnostics = collect_diagnostics(svc, data_dir, runtime_mode).await;
    let chosen = tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .add_filter("Текст", &["txt"])
            .set_file_name("win-package-hub-diagnostics.txt")
            .save_file()
    })
    .await
    .map_err(|error| {
        ApiError::new(
            "io_error",
            format!("save dialog task failed: {error}"),
            false,
            None,
        )
    })?;
    let Some(path) = chosen else {
        return Ok(ExportDiagnosticsResultDto {
            saved: false,
            path: None,
            bytes: 0,
        });
    };
    let text = diagnostics.text;
    let path_for_write = path.clone();
    tauri::async_runtime::spawn_blocking(move || write_diagnostics_file(&path_for_write, &text))
        .await
        .map_err(|error| {
            ApiError::new(
                "io_error",
                format!("diagnostics write task failed: {error}"),
                false,
                None,
            )
        })?
}

/// Exports diagnostics to a user-chosen file via a native save dialog opened in Rust.
#[tauri::command]
pub async fn export_diagnostics(
    state: State<'_, DesktopState>,
) -> Result<ExportDiagnosticsResultDto, ApiError> {
    export_diagnostics_with_dialog(state.service(), state.data_dir(), state.runtime_mode()).await
}

/// Opens the application log directory in Windows Explorer (path comes from Rust state, never
/// from the WebView).
pub fn open_logs_folder_impl(log_dir: &Path) -> Result<(), ApiError> {
    std::fs::create_dir_all(log_dir).map_err(|error| ApiError::from(AppError::Io(error)))?;
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(log_dir)
            .spawn()
            .map_err(|error| ApiError::from(AppError::Io(error)))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err(ApiError::new(
            "unsupported",
            "opening the logs folder is only supported on Windows",
            false,
            None,
        ))
    }
}

/// Opens the application logs folder (`<data_dir>/logs`) in Explorer.
#[tauri::command]
pub async fn open_logs_folder(state: State<'_, DesktopState>) -> Result<(), ApiError> {
    open_logs_folder_impl(&app_logs_dir(state.data_dir()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impl_snapshot_and_settings_do_not_need_tauri() {
        let dir = wingui_testkit::tempdir();
        let svc = crate::bootstrap::create_service(dir.path(), crate::bootstrap::RuntimeMode::Fake)
            .unwrap();
        let snapshot = app_snapshot_impl(&svc);
        assert_eq!(snapshot.seq, 0);
        assert_eq!(snapshot.providers.len(), 1);
        assert_eq!(snapshot.providers[0].id, "fake");
        assert!(snapshot.active_jobs.is_empty());
        assert!(snapshot.batches.is_empty());
        assert_eq!(snapshot.helper_state, HelperStateDto::Inactive);
        assert_eq!(helper_state_impl(&svc), HelperStateDto::Inactive);
        assert_eq!(snapshot.settings, get_settings_impl(&svc));
        assert!(list_jobs_impl(&svc).is_empty());
        assert!(list_batches_impl(&svc).is_empty());
    }

    #[tokio::test]
    async fn list_sources_impl_reads_fake_source() {
        let dir = wingui_testkit::tempdir();
        let svc = crate::bootstrap::create_service(dir.path(), crate::bootstrap::RuntimeMode::Fake)
            .unwrap();
        let sources = list_sources_impl(&svc, "fake").await.unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].id, "fake");
        assert_eq!(sources[0].name, "fake");
        assert_eq!(sources[0].kind, "fake");
        assert!(!sources[0].explicit);

        let unknown = list_sources_impl(&svc, "missing").await.unwrap_err();
        assert_eq!(unknown.code, "provider_not_found");
        let invalid = list_sources_impl(&svc, "bad provider!").await.unwrap_err();
        assert_eq!(invalid.code, "invalid_request");
    }

    #[test]
    fn frontend_error_payload_is_truncated_to_16_kib_and_accepted() {
        let long = "x".repeat(FRONTEND_ERROR_MAX_BYTES + 500);
        let sanitized = sanitize_frontend_error(FrontendErrorDto {
            message: long.clone(),
            stack: Some(long.clone()),
            component_stack: Some("Привет, мир".into()),
            route: Some("/settings".into()),
        });
        assert_eq!(sanitized.message.len(), FRONTEND_ERROR_MAX_BYTES);
        assert_eq!(
            sanitized.stack.as_deref().map(str::len),
            Some(FRONTEND_ERROR_MAX_BYTES)
        );
        assert_eq!(sanitized.component_stack.as_deref(), Some("Привет, мир"));
        assert_eq!(sanitized.route.as_deref(), Some("/settings"));
        report_frontend_error_impl(sanitized).unwrap();

        // Truncation never splits a multi-byte UTF-8 character.
        let cyrillic = "я".repeat(FRONTEND_ERROR_MAX_BYTES);
        let sanitized = sanitize_frontend_error(FrontendErrorDto {
            message: cyrillic,
            stack: None,
            component_stack: None,
            route: None,
        });
        assert!(sanitized.message.len() <= FRONTEND_ERROR_MAX_BYTES);
        assert!(sanitized.message.is_char_boundary(sanitized.message.len()));
        assert!(!sanitized.message.is_empty());
    }

    #[tokio::test]
    async fn diagnostics_collects_snapshot_masks_log_tail_and_writes_report_file() {
        use chrono::Utc;
        use wingui_core::{InstallRequest, JobId, ProviderId};
        use wingui_runtime::{
            ExecutionLane, HistoryStore, JobAction, JobError, JobProgress, JobRecord, JobRequest,
            JobSnapshot, JobState, HISTORY_SCHEMA_VERSION,
        };

        let dir = wingui_testkit::tempdir();
        {
            let provider = ProviderId::new("fake").unwrap();
            let package = wingui_core::PackageRef::new(provider.clone(), "Broken.App");
            let id = JobId::new_v7();
            let now = Utc::now();
            let snapshot = JobSnapshot {
                id,
                batch_id: None,
                provider,
                action: JobAction::Install,
                target: Some(package.clone()),
                title: "Install Broken.App".into(),
                state: JobState::Failed,
                progress: JobProgress::default(),
                execution: ExecutionLane::Local,
                revision: 2,
                created_at: now,
                started_at: None,
                finished_at: Some(now),
                error: Some(JobError {
                    code: "installer_failed".into(),
                    message: "msi failed".into(),
                    retryable: false,
                    details: None,
                }),
                outcome: None,
            };
            let record = JobRecord::new(
                snapshot,
                JobRequest::Install(InstallRequest::new(package)),
                None,
            );
            let history = HistoryStore::open(dir.path().join("jobs.sqlite3")).unwrap();
            history.insert_job(&record).unwrap();
        }

        let svc = crate::bootstrap::create_service(dir.path(), crate::bootstrap::RuntimeMode::Fake)
            .unwrap();
        svc.start().await.unwrap();
        std::fs::create_dir_all(dir.path().join("logs")).unwrap();
        std::fs::write(
            dir.path()
                .join("logs")
                .join("win-package-hub.log.2026-12-31"),
            "info provider status changed\npassword=hunter2 token=abc\n",
        )
        .unwrap();

        let diagnostics =
            get_diagnostics_impl(&svc, dir.path(), crate::bootstrap::RuntimeMode::Fake).await;
        assert_eq!(diagnostics.app_version, env!("CARGO_PKG_VERSION"));
        assert!(!diagnostics.os.is_empty());
        assert_eq!(diagnostics.runtime_mode, "fake");
        assert_eq!(
            diagnostics.data_dir,
            dir.path().to_string_lossy().into_owned()
        );
        assert_eq!(
            diagnostics.log_dir,
            dir.path().join("logs").to_string_lossy().into_owned()
        );
        assert_eq!(diagnostics.db_schema_version, Some(HISTORY_SCHEMA_VERSION));
        assert_eq!(diagnostics.providers.len(), 1);
        assert_eq!(diagnostics.providers[0].id, "fake");
        assert_eq!(diagnostics.helper_state, HelperStateDto::Inactive);
        assert_eq!(diagnostics.settings.ui.theme, crate::ipc::ThemeDto::System);
        assert_eq!(diagnostics.active_jobs, 0);
        assert_eq!(diagnostics.recent_failures.len(), 1);
        assert_eq!(
            diagnostics.recent_failures[0].error_code.as_deref(),
            Some("installer_failed")
        );
        assert_eq!(diagnostics.log_files.len(), 1);
        assert!(diagnostics.app_log_tail.contains("password=***"));
        assert!(!diagnostics.app_log_tail.contains("hunter2"));
        assert!(!diagnostics.app_log_tail.contains("token=abc"));
        assert!(
            diagnostics.warnings.is_empty(),
            "{:?}",
            diagnostics.warnings
        );
        assert!(diagnostics.text.contains("win-package-hub diagnostics"));
        assert!(diagnostics.text.contains("recent_failures"));
        assert!(diagnostics.text.contains("app_log_tail"));
        assert!(diagnostics.text.contains("installer_failed"));

        let out_dir = dir.path().join("export");
        std::fs::create_dir_all(&out_dir).unwrap();
        let target = out_dir.join("win-package-hub-diagnostics.txt");
        let exported = write_diagnostics_file(&target, &diagnostics.text).unwrap();
        assert!(exported.saved);
        assert_eq!(
            exported.path.as_deref(),
            Some(target.to_string_lossy().as_ref())
        );
        assert_eq!(exported.bytes, diagnostics.text.len());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), diagnostics.text);
        svc.shutdown().await;
    }

    #[tokio::test]
    async fn helper_commands_are_noops_while_the_helper_is_inactive() {
        let dir = wingui_testkit::tempdir();
        let svc = crate::bootstrap::create_service(dir.path(), crate::bootstrap::RuntimeMode::Fake)
            .unwrap();
        assert_eq!(
            helper_stop_impl(&svc).await.unwrap(),
            HelperStateDto::Inactive
        );
        assert_eq!(
            helper_restart_impl(&svc).await.unwrap(),
            HelperStateDto::Inactive
        );
        assert_eq!(helper_state_impl(&svc), HelperStateDto::Inactive);
        assert_eq!(
            app_snapshot_impl(&svc).helper_state,
            HelperStateDto::Inactive
        );
    }
}
