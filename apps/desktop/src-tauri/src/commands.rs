//! Tauri commands.
//!
//! Every command is a thin `#[tauri::command]` wrapper that extracts [`DesktopState`] (or the
//! [`AppHandle`] for `ui_ready`) and delegates to a `*_impl` function taking `&AppService`.
//! The `*_impl` functions hold all argument conversion, service calls and error mapping, so
//! they are covered by tests without a Tauri runtime or WebView.

use tauri::{AppHandle, Manager, State};
use wingui_core::PackageRef;
use wingui_runtime::{AppService, HistoryQuery, SubmitRequest};

use crate::ipc::{
    parse_batch_id, parse_job_id, parse_provider_id, ApiError, AppSnapshotDto, BatchSnapshotDto,
    HelperStateDto, HistoryPageDto, HistoryQueryDto, InstalledPackageDto, JobSnapshotDto,
    ListInstalledRequestDto, ListUpgradesRequestDto, PackageDetailsDto, PackageRefDto,
    ProviderStatusDto, SearchRequestDto, SearchResultDto, SettingsDto, SubmitRequestDto,
    SubmitResultDto, UpgradeCandidateDto,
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
    if let Some(state) = app.try_state::<DesktopState>() {
        state.mark_ui_ready();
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
    let installed = match req.provider.as_deref() {
        Some(provider) => {
            let provider = parse_provider_id(provider)?;
            svc.query().installed_for(&provider, req.force).await?
        }
        None => svc.installed(req.force).await?,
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
