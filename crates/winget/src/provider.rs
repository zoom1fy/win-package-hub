//! [`WingetProvider`]: the [`wingui_core::PackageProvider`] implementation backed by
//! [`WingetClient`] (winget COM API) and `winget.exe` (pinning and export).
//!
//! # Scope (T3.1)
//!
//! * Reads: `status`, `search`, `details`, `installed`, `upgrades` and `sources`
//!   (read-only listing delegated to the inherent `list_sources` helper).
//! * Mutations through the COM mutation worker: `install`, `uninstall`, `upgrade` with
//!   progress, cancellation, correlation data (`{"job_id": ...}`), a per-job temporary
//!   installer log (`%TEMP%\win-package-hub-logs\<job_id>.log`) and typed error mapping.
//! * CLI operations through [`crate::cli`]: `set_pin` (`winget pin add/remove`) and
//!   `export` (`winget export -o <temp> --include-versions`).
//! * `import` deliberately keeps the trait default (`Unsupported("import")`) until the
//!   runtime import flow (which parses `ExportDoc` into regular install/upgrade jobs) is
//!   implemented in T5.2.
//!
//! # Capabilities
//!
//! `search`, `details`, `install`, `uninstall`, `upgrade`, `pinning` and `rich_progress`
//! are `true`. `export_import` stays `false` until T5.2 wires the import flow (provider
//! `export` is implemented and covered by a live test; provider `import` is not).
//! `source_management` is `false` and owned by T5.1.
//!
//! # Mutation execution
//!
//! * `request.validate()` and the provider check run before any COM or CLI work; invalid
//!   requests never initialize the client.
//! * An already-cancelled [`OpCtx`] returns [`ProviderError::Cancelled`] before starting.
//! * The blocking mutation runs in `tokio::task::spawn_blocking`. A watcher task forwards
//!   `ctx.cancel.cancelled()` to the winget [`CancelToken`] and finishes as soon as the
//!   blocking call returns (a `done` oneshot ends it; a drop guard cancels the token if
//!   the provider future itself is dropped).
//! * Progress callbacks arrive on a COM/RPC thread. They are mapped to core
//!   [`ProgressEvent`]s by [`mapper::map_mutation_progress`], sent with non-blocking
//!   `try_send` (a full channel drops events and the count is logged once at the end; the
//!   receiver being closed is ignored), and never block. Phase changes are logged; raw
//!   progress is not throttled here (the runtime coalesces it).
//! * `MutationOutcome::status == Cancelled` becomes [`ProviderError::Cancelled`]; other
//!   non-success statuses are mapped by [`mapper::map_mutation_outcome`].
//! * After the call, the temporary installer log (if winget created it) is read as a
//!   bounded tail, written to `ctx.log` as `LogStream::Stdout`, and deleted. Portable
//!   packages do not create the file; that is not an error.
//!
//! # Laziness and blocking work
//!
//! [`WingetProvider::new`] never touches COM or the CLI: the [`WingetClient`] is created
//! lazily on the first COM operation inside `tokio::task::spawn_blocking`, and CLI
//! operations resolve `winget.exe` only when invoked. A failed client initialization is
//! not cached, so the next call retries. Every blocking call is dispatched through
//! `spawn_blocking`:
//!
//! | Operation | Timeout |
//! |---|---|
//! | `status`, `list_sources` | 15 s (including lazy client initialization) |
//! | `search` | 30 s (cold `msstore` searches take up to ~8 s) |
//! | `details` | 60 s (warm ~0.4 s; a cold, contended first lookup was measured at ~26 s) |
//! | `installed`, `upgrades` | 120 s |
//! | `install`, `uninstall`, `upgrade` | no wall-clock timeout; ends via completion or `ctx.cancel` |
//! | `set_pin`, `export` | CLI process timeout 120 s; ends early via `ctx.cancel` |
//!
//! # Sources
//!
//! `PackageRef::source` is the winget **source display name** (`source_name` in the
//! winget DTOs, for example `winget`, `msstore`, `winget-font`), which is what search,
//! details, installed and upgrade results report. `WingetClient` accepts source ids or
//! display names case-insensitively, so the same value is valid for `SearchQuery::sources`,
//! `PackageRef::source` and `winget pin --source`.
//!
//! # Status reason codes
//!
//! `status()` never fails. `Ready(ProviderInfo)` carries the provider name
//! `"Windows Package Manager"`, the winget version and `cli_available` (whether
//! `winget.exe` exists on `PATH` or in `%LOCALAPPDATA%\Microsoft\WindowsApps`; purely
//! informational, no process is launched).
//!
//! `Degraded` reasons:
//! * `no_usable_sources` — no configured source is usable by default (all sources are
//!   `explicit` or have unaccepted agreements); `details` lists the sources.
//! * `version_unavailable` — `PackageManager.Version` failed or returned an empty string.
//!
//! `Unavailable` reasons:
//! * `winmd_missing` — COM activation failed with `0x80073D54`:
//!   `Microsoft.Management.Deployment.winmd` is not next to the executable.
//! * `app_installer_missing` — `REGDB_E_CLASSNOTREG` (`0x80040154`): Desktop App
//!   Installer (winget) is not installed / its COM server is not registered.
//! * `worker_unavailable` — the COM worker thread could not be started or stopped.
//! * `com_activation_failed` — other COM activation error; `details` has the HRESULT.
//! * `sources_unavailable` — client initialized, but listing sources failed.
//! * `worker_failed` — the status blocking task failed to join.
//! * `timeout` — the status check exceeded 15 s.
//!
//! CLI failures (`set_pin`/`export`): `winget_cli_not_found` (`winget.exe` is not on
//! `PATH` or in WindowsApps), `winget_cli_spawn_failed` (the process could not be
//! started). `details` is human-readable diagnostics and should not be parsed.
//!
//! # Mapping notes
//!
//! * `InstalledPackage::installed_version` is never missing in `wingui-core`; winget
//!   entries without an installed version are mapped to `Version("Unknown")`.
//!   `UpgradeCandidate` behaves the same; upgrades without an available version are
//!   skipped with a warning.
//! * `scope` is [`wingui_core::InstallScopeInfo::Unknown`]: the COM read DTOs do not
//!   report it. Availability of updates is exposed through `upgrades()`.
//! * `installed()` returns only entries winget associates with a configured source. The
//!   underlying installed catalog also lists arbitrary Add/Remove Programs records
//!   (`ARP\Machine\X64\Steam App <id>`, `ARP\Machine\X64\Waves Ultimate_is1`, plug-ins) and
//!   uncorrelated MSIX entries without a source; `mapper::map_installed_hits` filters those
//!   out so the Installed view contains winget-managed packages, not every registry entry.

use std::fs;
use std::future::Future;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::mpsc::error::TrySendError;
use wingui_core::{
    Capabilities, ExportDoc, InstallRequest, InstalledPackage, JobId, LogSink, LogStream, OpCtx,
    OpOutcome, PackageDetails, PackageProvider, PackageRef, PinPolicy, ProgressEvent,
    ProviderError, ProviderId, ProviderStatus, SearchQuery, SearchResult, SetPinRequest,
    SourceInfo, UninstallRequest, UpgradeCandidate, UpgradeRequest,
};

use crate::cli::{self, CliExecutor, WingetCli};
use crate::client::WingetClient;
use crate::dto::SearchOptions;
use crate::error::WingetError;
use crate::mapper;
use crate::mutation::{CancelToken, MutationContext, MutationOutcome, MutationProgress};

const STATUS_TIMEOUT: Duration = Duration::from_secs(15);
const SOURCES_TIMEOUT: Duration = Duration::from_secs(15);
const SEARCH_TIMEOUT: Duration = Duration::from_secs(30);
const DETAILS_TIMEOUT: Duration = Duration::from_secs(60);
const INSTALLED_TIMEOUT: Duration = Duration::from_secs(120);
const UPGRADES_TIMEOUT: Duration = Duration::from_secs(120);

/// Directory under `%TEMP%` for per-job winget installer logs.
const MUTATION_LOG_DIR: &str = "win-package-hub-logs";
/// Maximum number of bytes read from the tail of a winget installer log.
const LOG_TAIL_MAX_BYTES: u64 = 256 * 1024;
/// Maximum number of lines copied from a winget installer log into the job log.
const LOG_TAIL_MAX_LINES: usize = 4_000;

struct Inner {
    id: ProviderId,
    /// Lazily initialized `WingetClient`; shared by clones of the provider.
    client: tokio::sync::Mutex<Option<Arc<WingetClient>>>,
    /// CLI executor used by `set_pin`/`export` (injectable in unit tests).
    cli: Arc<dyn CliExecutor>,
    /// Monotonic id of the newest search request; older queued jobs are skipped.
    search_generation: AtomicU64,
}

/// Winget provider implementing [`wingui_core::PackageProvider`].
///
/// Cheap to clone: clones share the same lazily initialized [`WingetClient`] and CLI
/// executor. See the module documentation for capabilities, timeouts and status reason
/// codes.
#[derive(Clone)]
pub struct WingetProvider {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for WingetProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WingetProvider")
            .field("id", &self.inner.id)
            .field("client_initialized", &self.is_client_initialized())
            .finish()
    }
}

impl Default for WingetProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl WingetProvider {
    /// Creates a provider without touching COM, the file system or launching processes.
    ///
    /// The COM client is initialized lazily on the first COM operation; if winget is not
    /// available, `status()` reports `Unavailable` instead of this constructor failing.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                id: winget_provider_id(),
                client: tokio::sync::Mutex::new(None),
                cli: Arc::new(WingetCli::detect()),
                search_generation: AtomicU64::new(0),
            }),
        }
    }

    /// Creates a provider backed by an existing [`WingetClient`] (for tests and callers
    /// that manage the client lifetime themselves).
    pub fn from_client(client: Arc<WingetClient>) -> Self {
        Self {
            inner: Arc::new(Inner {
                id: winget_provider_id(),
                client: tokio::sync::Mutex::new(Some(client)),
                cli: Arc::new(WingetCli::detect()),
                search_generation: AtomicU64::new(0),
            }),
        }
    }

    /// Test-only constructor with an injected CLI executor (no COM client).
    #[cfg(test)]
    fn with_cli(cli: Arc<dyn CliExecutor>) -> Self {
        Self {
            inner: Arc::new(Inner {
                id: winget_provider_id(),
                client: tokio::sync::Mutex::new(None),
                cli,
                search_generation: AtomicU64::new(0),
            }),
        }
    }

    /// Lists the configured winget sources mapped to [`wingui_core::SourceInfo`].
    ///
    /// Read-only: only enumerates the configured sources (winget COM
    /// `PackageCatalogReference` list); adding, removing or refreshing sources is owned by
    /// T5.1. [`PackageProvider::sources`] delegates here.
    pub async fn list_sources(&self) -> Result<Vec<SourceInfo>, ProviderError> {
        let provider = &self.inner.id;
        let run = async {
            let client = self
                .client()
                .await
                .map_err(|err| mapper::map_winget_error(err, provider, None))?;
            let raw = run_blocking(move || client.list_sources()).await?;
            let sources = raw.map_err(|err| mapper::map_winget_error(err, provider, None))?;
            Ok(sources.into_iter().map(mapper::map_source).collect())
        };
        with_timeout("list_sources", SOURCES_TIMEOUT, run).await
    }

    /// Fetches installed packages with an optional winget `ResultLimit` (`0` = all).
    async fn fetch_installed(&self, limit: u32) -> Result<Vec<InstalledPackage>, ProviderError> {
        let provider = &self.inner.id;
        let run = async {
            let client = self
                .client()
                .await
                .map_err(|err| mapper::map_winget_error(err, provider, None))?;
            let raw = run_blocking(move || client.installed(limit)).await?;
            let hits = raw.map_err(|err| mapper::map_winget_error(err, provider, None))?;
            Ok(mapper::map_installed_hits(provider, hits.items))
        };
        with_timeout("installed", INSTALLED_TIMEOUT, run).await
    }

    fn is_client_initialized(&self) -> bool {
        self.inner
            .client
            .try_lock()
            .map(|guard| guard.is_some())
            .unwrap_or(true)
    }

    fn ensure_provider(&self, package: &PackageRef) -> Result<(), ProviderError> {
        if package.provider != self.inner.id {
            return Err(ProviderError::InvalidRequest(format!(
                "package `{package}` does not belong to provider `{}`",
                self.inner.id
            )));
        }
        Ok(())
    }

    /// Returns the shared client, creating it on first use inside `spawn_blocking`.
    ///
    /// The mutex is held across initialization so concurrent callers wait for a single
    /// attempt; failures are returned but not cached (the next call retries).
    async fn client(&self) -> Result<Arc<WingetClient>, WingetError> {
        let mut guard = self.inner.client.lock().await;
        if let Some(client) = guard.as_ref() {
            return Ok(Arc::clone(client));
        }
        match tokio::task::spawn_blocking(WingetClient::new).await {
            Ok(Ok(client)) => {
                let client = Arc::new(client);
                *guard = Some(Arc::clone(&client));
                Ok(client)
            }
            Ok(Err(err)) => Err(err),
            Err(join_err) => Err(WingetError::WorkerUnavailable(format!(
                "winget client initialization task failed: {join_err}"
            ))),
        }
    }

    /// Runs one COM mutation with progress, cancellation and logging.
    async fn execute_mutation<F>(
        &self,
        ctx: OpCtx,
        operation: &'static str,
        package: &PackageRef,
        log_path: PathBuf,
        details: &str,
        run: F,
    ) -> Result<OpOutcome, ProviderError>
    where
        F: FnOnce(&WingetClient, &MutationContext) -> Result<MutationOutcome, WingetError>
            + Send
            + 'static,
    {
        if ctx.is_cancelled() {
            ctx.log.line(
                LogStream::System,
                &format!("winget {operation} cancelled before start: {package}"),
            );
            return Err(ProviderError::Cancelled);
        }
        ctx.log.line(
            LogStream::System,
            &format!(
                "winget {operation} started: package={package}{details} job_id={} log_path={}",
                ctx.job_id,
                log_path.display()
            ),
        );
        let client = match self.client().await {
            Ok(client) => client,
            Err(err) => {
                let mapped = mapper::map_winget_error(err, &self.inner.id, Some(package));
                ctx.log.line(
                    LogStream::System,
                    &format!("winget {operation} failed before start: {mapped}"),
                );
                return Err(mapped);
            }
        };
        if ctx.is_cancelled() {
            ctx.log.line(
                LogStream::System,
                &format!("winget {operation} cancelled before launch: {package}"),
            );
            return Err(ProviderError::Cancelled);
        }

        let cancel_token = CancelToken::new();
        // Cancels the winget token if this future is dropped (for example when the job
        // future is aborted) instead of leaving the mutation running unattended.
        let _cancel_guard = CancelGuard(cancel_token.clone());
        let progress_tx = ctx.progress.clone();
        let progress_log = ctx.log.clone();
        let dropped = Arc::new(AtomicU64::new(0));
        let dropped_for_callback = Arc::clone(&dropped);
        let progress_state = Mutex::new(mapper::ProgressMapState::default());
        let callback = move |progress: MutationProgress| {
            let events = {
                let mut state = progress_state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                mapper::map_mutation_progress(&progress, &mut state)
            };
            for event in events {
                if let ProgressEvent::Phase(phase) = &event {
                    progress_log.line(
                        LogStream::System,
                        &format!("winget {operation}: phase {}", mapper::phase_label(*phase)),
                    );
                }
                match progress_tx.try_send(event) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => {
                        dropped_for_callback.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(TrySendError::Closed(_)) => {}
                }
            }
        };
        let mutation_context = MutationContext::with_cancel(cancel_token.clone(), callback);

        // Forward `ctx.cancel` to the winget token while the blocking call runs. The
        // watcher ends when `done_tx` is dropped after the call (or when this future is
        // dropped early).
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let mut done_rx = done_rx;
        let cancel = ctx.cancel.clone();
        let token_for_watcher = cancel_token.clone();
        let watcher = tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => token_for_watcher.cancel(),
                _ = &mut done_rx => {}
            }
        });

        let client_for_task = Arc::clone(&client);
        let joined = run_blocking(move || run(client_for_task.as_ref(), &mutation_context)).await;
        drop(done_tx);
        let _ = watcher.await;

        let dropped_count = dropped.load(Ordering::Relaxed);
        if dropped_count > 0 {
            ctx.log.line(
                LogStream::System,
                &format!(
                    "winget {operation}: dropped {dropped_count} progress events (progress channel full)"
                ),
            );
        }
        flush_winget_log(&log_path, &ctx.log);

        match joined {
            Err(err) => {
                ctx.log.line(
                    LogStream::System,
                    &format!("winget {operation} failed: {err}"),
                );
                Err(err)
            }
            Ok(Err(err)) => {
                let mapped = mapper::map_winget_error(err, &self.inner.id, Some(package));
                ctx.log.line(
                    LogStream::System,
                    &format!("winget {operation} failed: {mapped}"),
                );
                Err(mapped)
            }
            Ok(Ok(outcome)) => {
                let status = outcome.status;
                let installed_version = outcome.installed_version.clone();
                let reboot_required = outcome.reboot_required;
                if let Some(message) = outcome
                    .message
                    .as_deref()
                    .map(str::trim)
                    .filter(|message| !message.is_empty())
                {
                    ctx.log.line(
                        LogStream::System,
                        &format!("winget {operation} status {status}: {message}"),
                    );
                }
                match mapper::map_mutation_outcome(outcome, package) {
                    Ok(result) => {
                        ctx.log.line(
                            LogStream::System,
                            &format!(
                                "winget {operation} finished: status={status} installed_version={} reboot_required={reboot_required}",
                                installed_version.as_deref().unwrap_or("-")
                            ),
                        );
                        Ok(result)
                    }
                    Err(mapped) => {
                        ctx.log.line(
                            LogStream::System,
                            &format!("winget {operation} finished: status={status}: {mapped}"),
                        );
                        Err(mapped)
                    }
                }
            }
        }
    }

    /// Runs a blocking `winget.exe` CLI task on the blocking pool while forwarding
    /// `ctx.cancel` to its [`CancelToken`]. The returned outer error is a join/timeout-free
    /// infrastructure failure; the inner result is the CLI outcome.
    async fn run_cli_task<T, F>(
        &self,
        ctx: &OpCtx,
        work: F,
    ) -> Result<Result<T, WingetError>, ProviderError>
    where
        T: Send + 'static,
        F: FnOnce(&CancelToken) -> Result<T, WingetError> + Send + 'static,
    {
        if ctx.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        let cancel_token = CancelToken::new();
        let _cancel_guard = CancelGuard(cancel_token.clone());
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let mut done_rx = done_rx;
        let cancel = ctx.cancel.clone();
        let token_for_watcher = cancel_token.clone();
        let watcher = tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => token_for_watcher.cancel(),
                _ = &mut done_rx => {}
            }
        });
        let token_for_work = cancel_token.clone();
        let joined = tokio::task::spawn_blocking(move || work(&token_for_work)).await;
        drop(done_tx);
        let _ = watcher.await;
        match joined {
            Ok(result) => Ok(result),
            Err(join_err) => Err(ProviderError::Protocol {
                message: "winget CLI blocking task failed".to_owned(),
                details: Some(join_err.to_string()),
            }),
        }
    }
}

/// Cancels the winget token on drop so an abandoned provider future stops the operation.
struct CancelGuard(CancelToken);

impl Drop for CancelGuard {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

fn winget_provider_id() -> ProviderId {
    // `"winget"` is a compile-time constant containing only ASCII letters, so `new`
    // cannot fail; the `expect` documents that invariant.
    ProviderId::new("winget").expect("static provider id `winget` is always valid")
}

/// Runs blocking work on Tokio's blocking pool. The outer error is a join failure.
async fn run_blocking<T, F>(work: F) -> Result<Result<T, WingetError>, ProviderError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, WingetError> + Send + 'static,
{
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => Ok(result),
        Err(join_err) => Err(ProviderError::Protocol {
            message: "winget blocking task failed".to_owned(),
            details: Some(join_err.to_string()),
        }),
    }
}

async fn with_timeout<T, Fut>(
    operation: &'static str,
    duration: Duration,
    future: Fut,
) -> Result<T, ProviderError>
where
    Fut: Future<Output = Result<T, ProviderError>>,
{
    match tokio::time::timeout(duration, future).await {
        Ok(result) => result,
        Err(_) => Err(ProviderError::Timeout { operation }),
    }
}

/// Checks whether `winget.exe` is present on `PATH` or as the App Execution Alias in
/// `%LOCALAPPDATA%\Microsoft\WindowsApps`. Only file-system metadata is inspected; no
/// process is started.
fn detect_cli_available() -> bool {
    cli::find_winget_exe().is_some()
}

/// Temporary log path for a job mutation: `%TEMP%\win-package-hub-logs\<job_id>.log`.
fn mutation_log_path(job_id: &JobId) -> PathBuf {
    std::env::temp_dir()
        .join(MUTATION_LOG_DIR)
        .join(format!("{job_id}.log"))
}

/// Temporary output path for `winget export`.
fn export_temp_path() -> PathBuf {
    std::env::temp_dir().join(format!(
        "win-package-hub-export-{}.json",
        uuid::Uuid::now_v7()
    ))
}

/// Maps a pin request to the CLI arguments, a log action label and the outcome message.
fn build_pin_command(
    request: &SetPinRequest,
) -> Result<(Vec<String>, &'static str, String), ProviderError> {
    let id = request.package.id.as_str();
    let source = request.package.source.as_deref();
    match request.policy {
        PinPolicy::Pinning => Ok((
            cli::build_pin_add_args(id, source, None),
            "pin add",
            format!("pinned {id} to the installed version"),
        )),
        PinPolicy::PinningToVersion => {
            let Some(version) = request.version.as_ref() else {
                return Err(ProviderError::invalid_request(
                    "version is required for pin policy `pinning_to_version`",
                ));
            };
            Ok((
                cli::build_pin_add_args(id, source, Some(version.as_str())),
                "pin add",
                format!("pinned {id} to version {version}"),
            ))
        }
        PinPolicy::Unpinning => Ok((
            cli::build_pin_remove_args(id, source),
            "pin remove",
            format!("removed pin for {id}"),
        )),
        PinPolicy::Blocked => Err(ProviderError::invalid_request(
            "pin policy `blocked` is a reported state and cannot be requested",
        )),
    }
}

fn log_cli_output(log: &LogSink, stdout: &str, stderr: &str) {
    for line in stdout.lines() {
        log.line(LogStream::Stdout, line);
    }
    for line in stderr.lines() {
        log.line(LogStream::Stderr, line);
    }
}

fn remove_temp_file(path: &Path, log: &LogSink) {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => log.line(
            LogStream::System,
            &format!(
                "failed to remove temporary file `{}`: {err}",
                path.display()
            ),
        ),
    }
}

/// Parses and minimally validates the `winget export` JSON document.
fn parse_export_json(bytes: &[u8]) -> Result<serde_json::Value, ProviderError> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|err| ProviderError::Protocol {
            message: "winget export produced invalid JSON".to_owned(),
            details: Some(err.to_string()),
        })?;
    let Some(object) = value.as_object() else {
        return Err(ProviderError::Protocol {
            message: "winget export JSON root is not an object".to_owned(),
            details: None,
        });
    };
    let has_sources = object
        .get("Sources")
        .map(|value| value.is_array())
        .unwrap_or(false);
    let has_packages = object
        .get("Packages")
        .map(|value| value.is_array())
        .unwrap_or(false);
    if !has_sources && !has_packages {
        return Err(ProviderError::Protocol {
            message: "winget export JSON has no `Sources`/`Packages` arrays".to_owned(),
            details: Some(format!(
                "top-level keys: {}",
                object.keys().cloned().collect::<Vec<_>>().join(", ")
            )),
        });
    }
    Ok(value)
}

fn read_export_doc(
    provider: &ProviderId,
    path: &Path,
    log: &LogSink,
) -> Result<ExportDoc, ProviderError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err(ProviderError::Protocol {
                message: "winget export succeeded but did not create the output file".to_owned(),
                details: Some(format!("expected `{}`: {err}", path.display())),
            });
        }
        Err(err) => {
            return Err(ProviderError::Protocol {
                message: format!("failed to read winget export output `{}`", path.display()),
                details: Some(err.to_string()),
            });
        }
    };
    let raw_json = parse_export_json(&bytes)?;
    log.line(
        LogStream::System,
        &format!("winget export: parsed {} bytes of JSON", bytes.len()),
    );
    Ok(ExportDoc {
        provider: provider.clone(),
        format: crate::WINGET_EXPORT_FORMAT.to_owned(),
        raw_json,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextEncoding {
    Utf8,
    Utf16Le,
    Utf16Be,
}

#[derive(Debug, PartialEq, Eq)]
struct LogTail {
    lines: Vec<String>,
    total_bytes: u64,
    truncated: bool,
}

/// Reads the last `max_bytes` of a UTF-8/UTF-16 log file and returns at most the last
/// `max_lines` lines. Returns `Ok(None)` when the file does not exist.
fn read_text_tail(path: &Path, max_bytes: u64, max_lines: usize) -> io::Result<Option<LogTail>> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let total_bytes = file.metadata()?.len();
    let mut bom = [0u8; 3];
    let bom_read = file.read(&mut bom)?;
    let (encoding, bom_len) = if bom_read >= 3 && bom[..3] == [0xEF, 0xBB, 0xBF] {
        (TextEncoding::Utf8, 3u64)
    } else if bom_read >= 2 && bom[..2] == [0xFF, 0xFE] {
        (TextEncoding::Utf16Le, 2u64)
    } else if bom_read >= 2 && bom[..2] == [0xFE, 0xFF] {
        (TextEncoding::Utf16Be, 2u64)
    } else {
        (TextEncoding::Utf8, 0u64)
    };

    let data_len = total_bytes.saturating_sub(bom_len);
    let truncated = data_len > max_bytes;
    let mut start = if truncated {
        total_bytes - max_bytes
    } else {
        bom_len
    };
    if matches!(encoding, TextEncoding::Utf16Le | TextEncoding::Utf16Be)
        && (start - bom_len) % 2 != 0
    {
        start = start.saturating_sub(1).max(bom_len);
    }
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = match encoding {
        TextEncoding::Utf8 => String::from_utf8_lossy(&bytes).into_owned(),
        TextEncoding::Utf16Le => cli::decode_utf16_lossy(&bytes, false),
        TextEncoding::Utf16Be => cli::decode_utf16_lossy(&bytes, true),
    };
    let mut lines: Vec<String> = text
        .lines()
        .map(|line| line.trim_end_matches('\r').to_owned())
        .collect();
    if truncated && !lines.is_empty() {
        // The byte window usually starts in the middle of a line; drop that partial line.
        lines.remove(0);
    }
    let lines_truncated = lines.len() > max_lines;
    if lines_truncated {
        let skip = lines.len() - max_lines;
        lines.drain(..skip);
    }
    Ok(Some(LogTail {
        lines,
        total_bytes,
        truncated: truncated || lines_truncated,
    }))
}

/// Copies the tail of the temporary winget installer log into `log` and removes the file.
/// A missing file (portable packages do not create one) is not an error.
fn flush_winget_log(path: &Path, log: &LogSink) {
    match read_text_tail(path, LOG_TAIL_MAX_BYTES, LOG_TAIL_MAX_LINES) {
        Ok(None) => {
            tracing::debug!(
                path = %path.display(),
                "winget did not create a mutation log file"
            );
        }
        Ok(Some(tail)) => {
            if tail.truncated {
                log.line(
                    LogStream::System,
                    &format!(
                        "winget log `{}` ({} bytes) is truncated; showing the last {} lines",
                        path.display(),
                        tail.total_bytes,
                        tail.lines.len()
                    ),
                );
            }
            for line in &tail.lines {
                log.line(LogStream::Stdout, line);
            }
            remove_temp_file(path, log);
        }
        Err(err) => {
            log.line(
                LogStream::System,
                &format!(
                    "failed to read temporary winget log `{}`: {err}",
                    path.display()
                ),
            );
            remove_temp_file(path, log);
        }
    }
}

#[async_trait]
impl PackageProvider for WingetProvider {
    fn id(&self) -> &ProviderId {
        &self.inner.id
    }

    fn capabilities(&self) -> Capabilities {
        // T3.1: COM mutations + CLI pin/export. `export_import` intentionally stays
        // `false` until T5.2 wires the runtime import flow (`import` still returns
        // `Unsupported("import")`); T5.1 owns `source_management`.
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
    }

    async fn status(&self) -> ProviderStatus {
        let check = async {
            let client = match self.client().await {
                Ok(client) => client,
                Err(err) => return mapper::status_from_init_error(&err),
            };
            let health = tokio::task::spawn_blocking(move || {
                let version = client.version();
                let sources = client.list_sources();
                let cli_available = detect_cli_available();
                (version, sources, cli_available)
            })
            .await;
            match health {
                Ok((version, sources, cli_available)) => {
                    mapper::evaluate_status(&self.inner.id, version, sources, cli_available)
                }
                Err(join_err) => ProviderStatus::Unavailable {
                    reason: "worker_failed".to_owned(),
                    details: Some(format!("winget status task failed: {join_err}")),
                },
            }
        };
        match tokio::time::timeout(STATUS_TIMEOUT, check).await {
            Ok(status) => status,
            Err(_) => ProviderStatus::Unavailable {
                reason: "timeout".to_owned(),
                details: Some(format!(
                    "winget status check timed out after {} s",
                    STATUS_TIMEOUT.as_secs()
                )),
            },
        }
    }

    async fn search(&self, query: SearchQuery) -> Result<SearchResult, ProviderError> {
        query.validate()?;
        let provider = &self.inner.id;
        let run = async {
            let generation = self.inner.search_generation.fetch_add(1, Ordering::SeqCst) + 1;
            let generation_state = Arc::clone(&self.inner);
            let client = self
                .client()
                .await
                .map_err(|err| mapper::map_winget_error(err, provider, None))?;
            let text = query.text.clone();
            let limit = query.limit;
            let options = SearchOptions {
                sources: query.sources.clone(),
                exact_id: query.exact_id,
            };
            let raw = run_blocking(move || {
                client.search_with_options_if(&text, limit, &options, move || {
                    generation_state.search_generation.load(Ordering::SeqCst) == generation
                })
            })
            .await?;
            let result = raw.map_err(|err| mapper::map_winget_error(err, provider, None))?;
            Ok(mapper::map_search_result(provider, result))
        };
        with_timeout("search", SEARCH_TIMEOUT, run).await
    }

    async fn details(&self, package: &PackageRef) -> Result<PackageDetails, ProviderError> {
        package.validate()?;
        self.ensure_provider(package)?;
        let provider = &self.inner.id;
        let run = async {
            let client = self
                .client()
                .await
                .map_err(|err| mapper::map_winget_error(err, provider, Some(package)))?;
            let id = package.id.clone();
            let source = package.source.clone();
            let raw = run_blocking(move || client.details(&id, source.as_deref())).await?;
            let hit = raw.map_err(|err| mapper::map_winget_error(err, provider, Some(package)))?;
            Ok(mapper::map_details(
                provider,
                package.source.as_deref(),
                hit,
            ))
        };
        with_timeout("details", DETAILS_TIMEOUT, run).await
    }

    async fn installed(&self) -> Result<Vec<InstalledPackage>, ProviderError> {
        self.fetch_installed(0).await
    }

    async fn installed_limited(&self, limit: u32) -> Result<Vec<InstalledPackage>, ProviderError> {
        self.fetch_installed(limit).await
    }

    async fn upgrades(&self) -> Result<Vec<UpgradeCandidate>, ProviderError> {
        let provider = &self.inner.id;
        let run = async {
            let client = self
                .client()
                .await
                .map_err(|err| mapper::map_winget_error(err, provider, None))?;
            let raw = run_blocking(move || client.upgrades()).await?;
            let hits = raw.map_err(|err| mapper::map_winget_error(err, provider, None))?;
            Ok(mapper::map_upgrade_hits(provider, hits.items))
        };
        with_timeout("upgrades", UPGRADES_TIMEOUT, run).await
    }

    async fn sources(&self) -> Result<Vec<SourceInfo>, ProviderError> {
        // Read-only listing; reuses the inherent `list_sources` (COM catalog list).
        self.list_sources().await
    }

    async fn install(
        &self,
        ctx: OpCtx,
        request: InstallRequest,
    ) -> Result<OpOutcome, ProviderError> {
        request.validate()?;
        self.ensure_provider(&request.package)?;
        let log_path = mutation_log_path(&ctx.job_id);
        let correlation = mapper::correlation_data_for_job(&ctx.job_id);
        let options = mapper::install_options_from_request(
            &request,
            Some(log_path.clone()),
            Some(correlation),
        );
        let details = format!(
            " version={} scope={:?} mode={:?} location={:?} accept_package_agreements={} skip_dependencies={}",
            options.version.as_deref().unwrap_or("<latest>"),
            request.scope,
            request.mode,
            request.install_location,
            request.accept_package_agreements,
            request.skip_dependencies
        );
        let id = request.package.id.clone();
        let source = request.package.source.clone();
        self.execute_mutation(
            ctx,
            "install",
            &request.package,
            log_path,
            &details,
            move |client, mutation| client.install(&id, source.as_deref(), &options, mutation),
        )
        .await
    }

    async fn uninstall(
        &self,
        ctx: OpCtx,
        request: UninstallRequest,
    ) -> Result<OpOutcome, ProviderError> {
        request.validate()?;
        self.ensure_provider(&request.package)?;
        let log_path = mutation_log_path(&ctx.job_id);
        let correlation = mapper::correlation_data_for_job(&ctx.job_id);
        let options = mapper::uninstall_options_from_request(
            &request,
            Some(log_path.clone()),
            Some(correlation),
        );
        let details = format!(" scope={:?} mode={:?}", request.scope, request.mode);
        let id = request.package.id.clone();
        let source = request.package.source.clone();
        self.execute_mutation(
            ctx,
            "uninstall",
            &request.package,
            log_path,
            &details,
            move |client, mutation| client.uninstall(&id, source.as_deref(), &options, mutation),
        )
        .await
    }

    async fn upgrade(
        &self,
        ctx: OpCtx,
        request: UpgradeRequest,
    ) -> Result<OpOutcome, ProviderError> {
        request.validate()?;
        self.ensure_provider(&request.package)?;
        let log_path = mutation_log_path(&ctx.job_id);
        let correlation = mapper::correlation_data_for_job(&ctx.job_id);
        let options = mapper::upgrade_options_from_request(
            &request,
            Some(log_path.clone()),
            Some(correlation),
        );
        let details = format!(
            " version={} scope={:?} mode={:?} accept_package_agreements={} skip_dependencies={}",
            options.version.as_deref().unwrap_or("<latest>"),
            request.scope,
            request.mode,
            request.accept_package_agreements,
            request.skip_dependencies
        );
        let id = request.package.id.clone();
        let source = request.package.source.clone();
        self.execute_mutation(
            ctx,
            "upgrade",
            &request.package,
            log_path,
            &details,
            move |client, mutation| client.upgrade(&id, source.as_deref(), &options, mutation),
        )
        .await
    }

    async fn set_pin(
        &self,
        ctx: OpCtx,
        request: SetPinRequest,
    ) -> Result<OpOutcome, ProviderError> {
        request.validate()?;
        self.ensure_provider(&request.package)?;
        if ctx.is_cancelled() {
            ctx.log
                .line(LogStream::System, "winget set_pin cancelled before start");
            return Err(ProviderError::Cancelled);
        }
        let (args, action, summary) = build_pin_command(&request)?;
        let version_detail = request
            .version
            .as_ref()
            .map(|version| format!(" version={version}"))
            .unwrap_or_default();
        ctx.log.line(
            LogStream::System,
            &format!(
                "winget {action} started: package={}{version_detail} job_id={}",
                request.package, ctx.job_id
            ),
        );
        let cli = Arc::clone(&self.inner.cli);
        let args_for_task = args.clone();
        let joined = self
            .run_cli_task(&ctx, move |cancel| cli.execute(&args_for_task, cancel))
            .await;
        let result = match joined {
            Ok(result) => result,
            Err(err) => {
                ctx.log
                    .line(LogStream::System, &format!("winget {action} failed: {err}"));
                return Err(err);
            }
        };
        match result {
            Ok(output) => {
                log_cli_output(&ctx.log, &output.stdout, &output.stderr);
                if ctx.is_cancelled() {
                    ctx.log.line(
                        LogStream::System,
                        &format!("winget {action} cancelled after completion"),
                    );
                    return Err(ProviderError::Cancelled);
                }
                ctx.log.line(
                    LogStream::System,
                    &format!("winget {action} succeeded: {summary}"),
                );
                Ok(OpOutcome::success().with_message(summary))
            }
            Err(WingetError::CliFailed {
                exit_code,
                stdout,
                stderr,
            }) => {
                log_cli_output(&ctx.log, &stdout, &stderr);
                let mapped = mapper::map_pin_cli_failure(
                    exit_code,
                    &stdout,
                    &stderr,
                    &request.package,
                    action,
                );
                ctx.log.line(
                    LogStream::System,
                    &format!(
                        "winget {action} failed with exit code {}: {mapped}",
                        mapper::format_exit_code(exit_code)
                    ),
                );
                Err(mapped)
            }
            Err(err) => {
                let mapped =
                    mapper::map_cli_error(err, &self.inner.id, "set_pin", Some(&request.package));
                ctx.log.line(
                    LogStream::System,
                    &format!("winget {action} failed: {mapped}"),
                );
                Err(mapped)
            }
        }
    }

    async fn export(&self, ctx: OpCtx) -> Result<ExportDoc, ProviderError> {
        if ctx.is_cancelled() {
            ctx.log
                .line(LogStream::System, "winget export cancelled before start");
            return Err(ProviderError::Cancelled);
        }
        let temp_path = export_temp_path();
        let args = cli::build_export_args(&temp_path);
        ctx.log.line(
            LogStream::System,
            &format!(
                "winget export started: output={} job_id={}",
                temp_path.display(),
                ctx.job_id
            ),
        );
        let cli = Arc::clone(&self.inner.cli);
        let args_for_task = args.clone();
        let joined = self
            .run_cli_task(&ctx, move |cancel| cli.execute(&args_for_task, cancel))
            .await;

        let export_result: Result<ExportDoc, ProviderError> = match joined {
            Err(err) => Err(err),
            Ok(result) => match result {
                Ok(output) => {
                    log_cli_output(&ctx.log, &output.stdout, &output.stderr);
                    if ctx.is_cancelled() {
                        Err(ProviderError::Cancelled)
                    } else {
                        read_export_doc(&self.inner.id, &temp_path, &ctx.log)
                    }
                }
                Err(WingetError::CliFailed {
                    exit_code,
                    stdout,
                    stderr,
                }) => {
                    log_cli_output(&ctx.log, &stdout, &stderr);
                    Err(mapper::map_export_cli_failure(exit_code, &stdout, &stderr))
                }
                Err(err) => Err(mapper::map_cli_error(err, &self.inner.id, "export", None)),
            },
        };
        remove_temp_file(&temp_path, &ctx.log);
        let export_result = if export_result.is_ok() && ctx.is_cancelled() {
            Err(ProviderError::Cancelled)
        } else {
            export_result
        };
        match &export_result {
            Ok(doc) => ctx.log.line(
                LogStream::System,
                &format!(
                    "winget export finished: format={} raw_json_bytes={}",
                    doc.format,
                    doc.raw_json.to_string().len()
                ),
            ),
            Err(err) => ctx
                .log
                .line(LogStream::System, &format!("winget export failed: {err}")),
        }
        export_result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;
    use wingui_core::{LogLine, MemoryLog, PinPolicy, ProgressEvent, Version};

    use crate::cli::CliOutput;

    fn provider() -> ProviderId {
        ProviderId::new("winget").unwrap()
    }

    fn package() -> PackageRef {
        PackageRef::new(provider(), "Git.Git").with_source("winget")
    }

    fn foreign_package() -> PackageRef {
        PackageRef::new(ProviderId::new("fake").unwrap(), "Git.Git")
    }

    fn op_ctx() -> OpCtx {
        let (tx, _rx) = mpsc::channel(1);
        OpCtx::new(
            JobId::new_v7(),
            CancellationToken::new(),
            tx,
            LogSink::noop(),
        )
    }

    fn cancelled_ctx() -> OpCtx {
        let ctx = op_ctx();
        ctx.cancel.cancel();
        ctx
    }

    fn ctx_with_log() -> (OpCtx, mpsc::Receiver<ProgressEvent>, Arc<MemoryLog>) {
        let (tx, rx) = mpsc::channel(64);
        let log = Arc::new(MemoryLog::new(4_000));
        let ctx = OpCtx::new(
            JobId::new_v7(),
            CancellationToken::new(),
            tx,
            LogSink::from_writer(log.clone()),
        );
        (ctx, rx, log)
    }

    fn has_log_line(log: &MemoryLog, stream: LogStream, needle: &str) -> bool {
        log.lines()
            .iter()
            .any(|line: &LogLine| line.stream == stream && line.text.contains(needle))
    }

    type Respond = Box<dyn Fn(&[String]) -> Result<CliOutput, WingetError> + Send + Sync>;

    struct FakeCli {
        calls: Mutex<Vec<Vec<String>>>,
        respond: Respond,
    }

    impl FakeCli {
        fn new(
            respond: impl Fn(&[String]) -> Result<CliOutput, WingetError> + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                respond: Box::new(respond),
            })
        }

        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl CliExecutor for FakeCli {
        fn execute(
            &self,
            args: &[String],
            _cancel: &CancelToken,
        ) -> Result<CliOutput, WingetError> {
            self.calls.lock().unwrap().push(args.to_vec());
            (self.respond)(args)
        }
    }

    fn fake_provider(
        respond: impl Fn(&[String]) -> Result<CliOutput, WingetError> + Send + Sync + 'static,
    ) -> (WingetProvider, Arc<FakeCli>) {
        let cli = FakeCli::new(respond);
        (WingetProvider::with_cli(cli.clone()), cli)
    }

    fn export_path_from_args(args: &[String]) -> PathBuf {
        let index = args
            .iter()
            .position(|arg| arg == "-o")
            .expect("export args contain -o");
        PathBuf::from(&args[index + 1])
    }

    #[test]
    fn id_and_capabilities_are_stable() {
        let provider = WingetProvider::new();
        assert_eq!(provider.id(), &self::provider());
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
        assert_eq!(WingetProvider::default().id(), &self::provider());
        assert!(!format!("{provider:?}").is_empty());
    }

    #[test]
    fn new_is_lazy_cloneable_and_object_safe() {
        // Constructing a provider must not touch COM: this works without a WinMD next
        // to the test executable and without calling any async method.
        let first = WingetProvider::new();
        let second = first.clone();
        assert_eq!(first.id(), second.id());
        assert_eq!(first.capabilities(), second.capabilities());
        assert!(!first.is_client_initialized());

        let _object: Arc<dyn PackageProvider> = Arc::new(first);
    }

    #[tokio::test]
    async fn search_rejects_invalid_queries_before_com() {
        let provider = WingetProvider::new();
        let invalid = [
            SearchQuery::new(""),
            SearchQuery::new("   "),
            SearchQuery::new("x".repeat(201)),
            SearchQuery::new("git").with_limit(0),
            SearchQuery::new("git").with_limit(501),
            SearchQuery::new("git").with_sources(Vec::<String>::new()),
            SearchQuery::new("git").with_sources(["bad source!"]),
            SearchQuery::new("bad\nquery"),
        ];
        for query in invalid {
            let error = provider
                .search(query.clone())
                .await
                .expect_err("invalid query must be rejected");
            assert!(
                matches!(error, ProviderError::InvalidRequest(_)),
                "query {query:?} produced {error:?}"
            );
            assert_eq!(error.code(), "invalid_request");
        }
        // Validation failures never triggered client initialization.
        assert!(!provider.is_client_initialized());
    }

    #[tokio::test]
    async fn details_rejects_invalid_and_foreign_packages_before_com() {
        let provider = WingetProvider::new();

        let bad_id = PackageRef::new(self::provider(), "bad\nid");
        assert!(matches!(
            provider.details(&bad_id).await,
            Err(ProviderError::InvalidRequest(_))
        ));

        let bad_source = PackageRef::new(self::provider(), "Git.Git").with_source("bad source!");
        assert!(matches!(
            provider.details(&bad_source).await,
            Err(ProviderError::InvalidRequest(_))
        ));

        let foreign_provider = ProviderId::new("fake").unwrap();
        let foreign = PackageRef::new(foreign_provider, "Git.Git");
        let error = provider.details(&foreign).await.unwrap_err();
        match error {
            ProviderError::InvalidRequest(message) => {
                assert!(message.contains("fake"), "{message}");
                assert!(message.contains("winget"), "{message}");
            }
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
        assert!(!provider.is_client_initialized());
    }

    #[tokio::test]
    async fn import_stays_unsupported() {
        let provider = WingetProvider::new();
        let doc = ExportDoc {
            provider: self::provider(),
            format: crate::WINGET_EXPORT_FORMAT.to_owned(),
            raw_json: serde_json::json!({ "Sources": [] }),
        };
        let error = provider.import(op_ctx(), doc).await.unwrap_err();
        assert_eq!(error, ProviderError::Unsupported("import"));
        assert!(!provider.is_client_initialized());
    }

    #[tokio::test]
    async fn mutations_validate_requests_before_com() {
        let provider = WingetProvider::new();

        let bad_package = PackageRef::new(self::provider(), "bad\nid");
        let cases: Vec<(&str, ProviderError)> = vec![
            (
                "install bad id",
                provider
                    .install(op_ctx(), InstallRequest::new(bad_package.clone()))
                    .await
                    .unwrap_err(),
            ),
            (
                "install foreign provider",
                provider
                    .install(op_ctx(), InstallRequest::new(foreign_package()))
                    .await
                    .unwrap_err(),
            ),
            (
                "uninstall bad id",
                provider
                    .uninstall(op_ctx(), UninstallRequest::new(bad_package.clone()))
                    .await
                    .unwrap_err(),
            ),
            (
                "uninstall foreign provider",
                provider
                    .uninstall(op_ctx(), UninstallRequest::new(foreign_package()))
                    .await
                    .unwrap_err(),
            ),
            (
                "upgrade foreign provider",
                provider
                    .upgrade(op_ctx(), UpgradeRequest::new(foreign_package()))
                    .await
                    .unwrap_err(),
            ),
        ];
        for (label, error) in cases {
            assert!(
                matches!(error, ProviderError::InvalidRequest(_)),
                "{label}: expected InvalidRequest, got {error:?}"
            );
            assert_eq!(error.code(), "invalid_request", "{label}");
        }

        let mut bad_version = InstallRequest::new(package());
        bad_version.version = Some(Version::new(" 1.2.3 "));
        let error = provider.install(op_ctx(), bad_version).await.unwrap_err();
        assert!(matches!(error, ProviderError::InvalidRequest(_)));

        let mut bad_location = InstallRequest::new(package());
        bad_location.install_location = Some("relative\\path".to_owned());
        let error = provider.install(op_ctx(), bad_location).await.unwrap_err();
        assert!(matches!(error, ProviderError::InvalidRequest(_)));

        let mut bad_upgrade_version = UpgradeRequest::new(package());
        bad_upgrade_version.version = Some(Version::new(""));
        let error = provider
            .upgrade(op_ctx(), bad_upgrade_version)
            .await
            .unwrap_err();
        assert!(matches!(error, ProviderError::InvalidRequest(_)));

        // Validation failures never initialized COM or created any job artifacts.
        assert!(!provider.is_client_initialized());
    }

    #[tokio::test]
    async fn set_pin_validates_requests_before_cli() {
        let (provider, cli) = fake_provider(|_| {
            panic!("CLI must not be invoked for invalid requests");
        });

        let invalid = [
            SetPinRequest::new(package(), PinPolicy::Blocked),
            SetPinRequest::new(package(), PinPolicy::PinningToVersion),
            SetPinRequest::new(package(), PinPolicy::Pinning).with_version(Version::new("1.0")),
            SetPinRequest::new(package(), PinPolicy::Unpinning).with_version(Version::new("1.0")),
            SetPinRequest::new(foreign_package(), PinPolicy::Pinning),
            SetPinRequest::new(
                PackageRef::new(self::provider(), "bad\nid"),
                PinPolicy::Pinning,
            ),
        ];
        for request in invalid {
            let error = provider.set_pin(op_ctx(), request).await.unwrap_err();
            assert!(
                matches!(error, ProviderError::InvalidRequest(_)),
                "expected InvalidRequest, got {error:?}"
            );
        }
        assert!(cli.calls().is_empty());
    }

    #[tokio::test]
    async fn cancelled_context_returns_cancelled_before_starting_work() {
        let provider = WingetProvider::new();

        let error = provider
            .install(cancelled_ctx(), InstallRequest::new(package()))
            .await
            .unwrap_err();
        assert_eq!(error, ProviderError::Cancelled);

        let error = provider
            .uninstall(cancelled_ctx(), UninstallRequest::new(package()))
            .await
            .unwrap_err();
        assert_eq!(error, ProviderError::Cancelled);

        let error = provider
            .upgrade(cancelled_ctx(), UpgradeRequest::new(package()))
            .await
            .unwrap_err();
        assert_eq!(error, ProviderError::Cancelled);
        assert!(!provider.is_client_initialized());

        let (cli_provider, cli) = fake_provider(|_| panic!("CLI must not run when cancelled"));
        let error = cli_provider
            .set_pin(
                cancelled_ctx(),
                SetPinRequest::new(package(), PinPolicy::Pinning),
            )
            .await
            .unwrap_err();
        assert_eq!(error, ProviderError::Cancelled);
        let error = cli_provider.export(cancelled_ctx()).await.unwrap_err();
        assert_eq!(error, ProviderError::Cancelled);
        assert!(cli.calls().is_empty());
    }

    #[test]
    fn mutation_log_path_is_per_job_under_temp() {
        let job_id = JobId::new_v7();
        let path = mutation_log_path(&job_id);
        assert!(path.starts_with(std::env::temp_dir().join(MUTATION_LOG_DIR)));
        assert_eq!(
            path.file_name().unwrap().to_string_lossy(),
            format!("{job_id}.log")
        );
        let other = mutation_log_path(&JobId::new_v7());
        assert_ne!(path, other);
    }

    fn temp_test_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "win-package-hub-test-{label}-{}.tmp",
            uuid::Uuid::now_v7()
        ))
    }

    #[test]
    fn read_text_tail_handles_encodings_truncation_and_missing_files() {
        assert_eq!(
            read_text_tail(
                Path::new(r"C:\definitely\missing\win-package-hub.log"),
                1024,
                100
            )
            .unwrap(),
            None
        );

        // UTF-8 without BOM.
        let utf8_path = temp_test_path("utf8");
        fs::write(&utf8_path, "first\r\nsecond\nthird\n").unwrap();
        let tail = read_text_tail(&utf8_path, 1024, 100).unwrap().unwrap();
        assert_eq!(tail.lines, vec!["first", "second", "third"]);
        assert!(!tail.truncated);
        assert_eq!(tail.total_bytes, 20);
        let _ = fs::remove_file(&utf8_path);

        // UTF-8 with BOM.
        let bom_path = temp_test_path("utf8bom");
        fs::write(&bom_path, b"\xEF\xBB\xBFone\ntwo\n").unwrap();
        let tail = read_text_tail(&bom_path, 1024, 100).unwrap().unwrap();
        assert_eq!(tail.lines, vec!["one", "two"]);
        let _ = fs::remove_file(&bom_path);

        // UTF-16 LE with BOM.
        let utf16_path = temp_test_path("utf16le");
        let mut utf16 = vec![0xFF, 0xFE];
        for unit in "alpha\r\nbeta\n".encode_utf16() {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        fs::write(&utf16_path, &utf16).unwrap();
        let tail = read_text_tail(&utf16_path, 1024, 100).unwrap().unwrap();
        assert_eq!(tail.lines, vec!["alpha", "beta"]);
        let _ = fs::remove_file(&utf16_path);

        // Byte truncation keeps the tail and drops the partial first line.
        let long_path = temp_test_path("truncated");
        fs::write(&long_path, "line-one\nline-two\nline-three\n").unwrap();
        // 12 bytes covers "ine-two\nline-three\n" (the tail of the file).
        let tail = read_text_tail(&long_path, 12, 100).unwrap().unwrap();
        assert!(tail.truncated);
        assert_eq!(tail.lines, vec!["line-three"]);
        let _ = fs::remove_file(&long_path);

        // Line cap keeps the last `max_lines` lines and marks the result truncated.
        let lines_path = temp_test_path("lines");
        fs::write(&lines_path, "a\nb\nc\nd\n").unwrap();
        let tail = read_text_tail(&lines_path, 1024, 2).unwrap().unwrap();
        assert!(tail.truncated);
        assert_eq!(tail.lines, vec!["c", "d"]);
        let _ = fs::remove_file(&lines_path);

        // UTF-16 tail truncation stays aligned on code units.
        let utf16_big_path = temp_test_path("utf16big");
        let mut utf16 = vec![0xFF, 0xFE];
        for unit in "first-line\nsecond-line\nthird-line\n".encode_utf16() {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        fs::write(&utf16_big_path, &utf16).unwrap();
        let tail = read_text_tail(&utf16_big_path, 24, 100).unwrap().unwrap();
        assert!(tail.truncated);
        assert_eq!(tail.lines.last().map(String::as_str), Some("third-line"));
        let _ = fs::remove_file(&utf16_big_path);
    }

    #[test]
    fn flush_winget_log_emits_lines_and_removes_file() {
        let log = Arc::new(MemoryLog::new(100));
        let sink = LogSink::from_writer(log.clone());

        let path = temp_test_path("flush");
        fs::write(&path, "installer line 1\ninstaller line 2\n").unwrap();
        flush_winget_log(&path, &sink);
        assert!(!path.exists(), "temporary winget log must be removed");
        assert!(has_log_line(&log, LogStream::Stdout, "installer line 1"));
        assert!(has_log_line(&log, LogStream::Stdout, "installer line 2"));

        // Missing file (portable package) is silent and harmless.
        let missing = temp_test_path("missing");
        let before = log.len();
        flush_winget_log(&missing, &sink);
        assert_eq!(log.len(), before);
    }

    #[tokio::test]
    async fn set_pin_add_without_version_and_with_source() {
        let (provider, cli) = fake_provider(|_| {
            Ok(CliOutput {
                stdout: "Successfully pinned\n".to_owned(),
                stderr: "warning line\n".to_owned(),
            })
        });
        let (ctx, _rx, log) = ctx_with_log();
        let outcome = provider
            .set_pin(ctx, SetPinRequest::new(package(), PinPolicy::Pinning))
            .await
            .unwrap();
        assert_eq!(
            outcome,
            OpOutcome::success().with_message("pinned Git.Git to the installed version")
        );
        assert_eq!(
            cli.calls(),
            vec![vec![
                "pin",
                "add",
                "--id",
                "Git.Git",
                "--exact",
                "--source",
                "winget",
                "--disable-interactivity"
            ]]
        );
        assert!(has_log_line(&log, LogStream::Stdout, "Successfully pinned"));
        assert!(has_log_line(&log, LogStream::Stderr, "warning line"));
        assert!(has_log_line(
            &log,
            LogStream::System,
            "winget pin add started"
        ));
        assert!(has_log_line(
            &log,
            LogStream::System,
            "winget pin add succeeded"
        ));
    }

    #[tokio::test]
    async fn set_pin_to_version_passes_version_and_omits_source_when_absent() {
        let (provider, cli) = fake_provider(|_| {
            Ok(CliOutput {
                stdout: "Pinned\n".to_owned(),
                stderr: String::new(),
            })
        });
        let request = SetPinRequest::new(
            PackageRef::new(self::provider(), "Git.Git"),
            PinPolicy::PinningToVersion,
        )
        .with_version(Version::new("2.47.1"));
        let (ctx, _rx, log) = ctx_with_log();
        let outcome = provider.set_pin(ctx, request).await.unwrap();
        assert_eq!(
            outcome,
            OpOutcome::success().with_message("pinned Git.Git to version 2.47.1")
        );
        assert_eq!(
            cli.calls(),
            vec![vec![
                "pin",
                "add",
                "--id",
                "Git.Git",
                "--exact",
                "--version",
                "2.47.1",
                "--disable-interactivity"
            ]]
        );
        assert!(has_log_line(&log, LogStream::System, "version=2.47.1"));
    }

    #[tokio::test]
    async fn set_pin_unpinning_uses_pin_remove() {
        let (provider, cli) = fake_provider(|_| {
            Ok(CliOutput {
                stdout: "Removed pin\n".to_owned(),
                stderr: String::new(),
            })
        });
        let (ctx, _rx, log) = ctx_with_log();
        let outcome = provider
            .set_pin(ctx, SetPinRequest::new(package(), PinPolicy::Unpinning))
            .await
            .unwrap();
        assert_eq!(
            outcome,
            OpOutcome::success().with_message("removed pin for Git.Git")
        );
        assert_eq!(
            cli.calls(),
            vec![vec![
                "pin",
                "remove",
                "--id",
                "Git.Git",
                "--exact",
                "--source",
                "winget",
                "--disable-interactivity"
            ]]
        );
        assert!(has_log_line(
            &log,
            LogStream::System,
            "winget pin remove succeeded"
        ));
    }

    #[tokio::test]
    async fn set_pin_cli_failures_map_to_typed_errors() {
        // 0x8A150014: no matching installed package -> NotFound.
        let (provider, _cli) = fake_provider(|_| {
            Err(WingetError::CliFailed {
                exit_code: Some(0x8A15_0014u32 as i32),
                stdout: String::new(),
                stderr: "No installed package found".to_owned(),
            })
        });
        let (ctx, _rx, log) = ctx_with_log();
        let error = provider
            .set_pin(ctx, SetPinRequest::new(package(), PinPolicy::Pinning))
            .await
            .unwrap_err();
        assert_eq!(error, ProviderError::NotFound { package: package() });
        assert!(has_log_line(
            &log,
            LogStream::Stderr,
            "No installed package found"
        ));
        assert!(has_log_line(&log, LogStream::System, "0x8A150014"));

        // E_ACCESSDENIED -> RequiresElevation.
        let (provider, _cli) = fake_provider(|_| {
            Err(WingetError::CliFailed {
                exit_code: Some(0x8007_0005u32 as i32),
                stdout: String::new(),
                stderr: "Access denied".to_owned(),
            })
        });
        let error = provider
            .set_pin(
                ctx_with_log().0,
                SetPinRequest::new(package(), PinPolicy::Unpinning),
            )
            .await
            .unwrap_err();
        assert_eq!(
            error,
            ProviderError::RequiresElevation {
                package: Some(package())
            }
        );

        // 0x8A150002 -> InvalidRequest with the output text.
        let (provider, _cli) = fake_provider(|_| {
            Err(WingetError::CliFailed {
                exit_code: Some(0x8A15_0002u32 as i32),
                stdout: "bad args".to_owned(),
                stderr: String::new(),
            })
        });
        let error = provider
            .set_pin(
                ctx_with_log().0,
                SetPinRequest::new(package(), PinPolicy::Pinning),
            )
            .await
            .unwrap_err();
        match error {
            ProviderError::InvalidRequest(message) => {
                assert!(message.contains("pin add"), "{message}");
                assert!(message.contains("bad args"), "{message}");
            }
            other => panic!("expected InvalidRequest, got {other:?}"),
        }

        // Unknown non-zero exit code -> Protocol with code and output text.
        let (provider, _cli) = fake_provider(|_| {
            Err(WingetError::CliFailed {
                exit_code: Some(0x8A15_0001u32 as i32),
                stdout: "out".to_owned(),
                stderr: "boom".to_owned(),
            })
        });
        let error = provider
            .set_pin(
                ctx_with_log().0,
                SetPinRequest::new(package(), PinPolicy::Pinning),
            )
            .await
            .unwrap_err();
        match error {
            ProviderError::Protocol { message, details } => {
                assert!(message.contains("0x8A150001"), "{message}");
                let details = details.unwrap();
                assert!(details.contains("out"), "{details}");
                assert!(details.contains("boom"), "{details}");
            }
            other => panic!("expected Protocol, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn set_pin_cli_infrastructure_errors_map() {
        let (provider, _cli) =
            fake_provider(|_| Err(WingetError::CliTimeout { timeout_secs: 120 }));
        let error = provider
            .set_pin(
                ctx_with_log().0,
                SetPinRequest::new(package(), PinPolicy::Pinning),
            )
            .await
            .unwrap_err();
        assert_eq!(
            error,
            ProviderError::Timeout {
                operation: "set_pin"
            }
        );

        let (provider, _cli) = fake_provider(|_| Err(WingetError::CliCancelled));
        let error = provider
            .set_pin(
                ctx_with_log().0,
                SetPinRequest::new(package(), PinPolicy::Pinning),
            )
            .await
            .unwrap_err();
        assert_eq!(error, ProviderError::Cancelled);

        let (provider, _cli) = fake_provider(|_| Err(WingetError::CliNotFound));
        let error = provider
            .set_pin(
                ctx_with_log().0,
                SetPinRequest::new(package(), PinPolicy::Pinning),
            )
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            ProviderError::Unavailable { ref reason, .. } if reason == "winget_cli_not_found"
        ));

        let (provider, _cli) = fake_provider(|_| {
            Err(WingetError::CliSpawn {
                program: "winget.exe".to_owned(),
                message: "spawn failed".to_owned(),
            })
        });
        let error = provider
            .set_pin(
                ctx_with_log().0,
                SetPinRequest::new(package(), PinPolicy::Pinning),
            )
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            ProviderError::Unavailable { ref reason, .. } if reason == "winget_cli_spawn_failed"
        ));
    }

    #[tokio::test]
    async fn export_reads_json_removes_temp_file_and_logs() {
        let (provider, cli) = fake_provider(|args| {
            let path = export_path_from_args(args);
            fs::write(
                &path,
                br#"{"Sources":[{"Packages":[{"PackageIdentifier":"Git.Git","Version":"2.47.1"}]}],"WinGetVersion":"1.30.320"}"#,
            )
            .unwrap();
            Ok(CliOutput {
                stdout: "Export succeeded\n".to_owned(),
                stderr: "warning: package unavailable\n".to_owned(),
            })
        });
        let (ctx, _rx, log) = ctx_with_log();
        let doc = provider.export(ctx).await.unwrap();
        assert_eq!(doc.provider, self::provider());
        assert_eq!(doc.format, "winget-export");
        assert_eq!(
            doc.raw_json["Sources"][0]["Packages"][0]["PackageIdentifier"],
            "Git.Git"
        );

        let calls = cli.calls();
        assert_eq!(calls.len(), 1);
        let args = &calls[0];
        assert_eq!(&args[..2], ["export", "-o"]);
        assert!(args.contains(&"--include-versions".to_owned()));
        assert!(args.contains(&"--disable-interactivity".to_owned()));
        let output_path = export_path_from_args(args);
        assert!(!output_path.exists(), "temp export file must be deleted");
        assert!(has_log_line(&log, LogStream::Stdout, "Export succeeded"));
        assert!(has_log_line(
            &log,
            LogStream::Stderr,
            "warning: package unavailable"
        ));
        assert!(has_log_line(
            &log,
            LogStream::System,
            "winget export started"
        ));
        assert!(has_log_line(
            &log,
            LogStream::System,
            "winget export finished"
        ));
    }

    #[tokio::test]
    async fn export_errors_map_and_clean_up_temp_file() {
        // Invalid JSON -> Protocol, temp file removed.
        let (provider, cli) = fake_provider(|args| {
            let path = export_path_from_args(args);
            fs::write(&path, b"not json").unwrap();
            Ok(CliOutput {
                stdout: String::new(),
                stderr: String::new(),
            })
        });
        let (ctx, _rx, log) = ctx_with_log();
        let error = provider.export(ctx).await.unwrap_err();
        match error {
            ProviderError::Protocol { message, .. } => {
                assert!(message.contains("invalid JSON"), "{message}")
            }
            other => panic!("expected Protocol, got {other:?}"),
        }
        let output_path = export_path_from_args(&cli.calls()[0]);
        assert!(!output_path.exists());
        assert!(has_log_line(
            &log,
            LogStream::System,
            "winget export failed"
        ));

        // Missing file -> Protocol.
        let (provider, _cli) = fake_provider(|_| {
            Ok(CliOutput {
                stdout: String::new(),
                stderr: String::new(),
            })
        });
        let error = provider.export(ctx_with_log().0).await.unwrap_err();
        match error {
            ProviderError::Protocol { message, .. } => {
                assert!(message.contains("did not create"), "{message}");
            }
            other => panic!("expected Protocol, got {other:?}"),
        }

        // JSON with neither Sources nor Packages -> Protocol.
        let (provider, _cli) = fake_provider(|args| {
            let path = export_path_from_args(args);
            fs::write(&path, br#"{"hello":"world"}"#).unwrap();
            Ok(CliOutput {
                stdout: String::new(),
                stderr: String::new(),
            })
        });
        let error = provider.export(ctx_with_log().0).await.unwrap_err();
        match error {
            ProviderError::Protocol { message, details } => {
                assert!(message.contains("Sources"), "{message}");
                assert!(details.unwrap().contains("hello"));
            }
            other => panic!("expected Protocol, got {other:?}"),
        }

        // Non-zero CLI exit with a partial file -> Protocol with output, file removed.
        let (provider, cli) = fake_provider(|args| {
            let path = export_path_from_args(args);
            fs::write(&path, br#"{"Sources":[]}"#).unwrap();
            Err(WingetError::CliFailed {
                exit_code: Some(0x8A15_0002u32 as i32),
                stdout: "Exporting packages".to_owned(),
                stderr: "partial export error".to_owned(),
            })
        });
        let (ctx, _rx, log) = ctx_with_log();
        let error = provider.export(ctx).await.unwrap_err();
        match error {
            ProviderError::Protocol { message, details } => {
                assert!(message.contains("export"), "{message}");
                assert!(message.contains("0x8A150002"), "{message}");
                let details = details.unwrap();
                assert!(details.contains("partial export error"), "{details}");
            }
            other => panic!("expected Protocol, got {other:?}"),
        }
        assert!(!export_path_from_args(&cli.calls()[0]).exists());
        assert!(has_log_line(
            &log,
            LogStream::Stderr,
            "partial export error"
        ));

        // E_ACCESSDENIED -> RequiresElevation.
        let (provider, _cli) = fake_provider(|_| {
            Err(WingetError::CliFailed {
                exit_code: Some(0x8007_0005u32 as i32),
                stdout: String::new(),
                stderr: "Access denied".to_owned(),
            })
        });
        let error = provider.export(ctx_with_log().0).await.unwrap_err();
        assert_eq!(error, ProviderError::RequiresElevation { package: None });

        // Cancelled / timeout / not found.
        let (provider, _cli) = fake_provider(|_| Err(WingetError::CliCancelled));
        assert_eq!(
            provider.export(ctx_with_log().0).await.unwrap_err(),
            ProviderError::Cancelled
        );
        let (provider, _cli) =
            fake_provider(|_| Err(WingetError::CliTimeout { timeout_secs: 120 }));
        assert_eq!(
            provider.export(ctx_with_log().0).await.unwrap_err(),
            ProviderError::Timeout {
                operation: "export"
            }
        );
        let (provider, _cli) = fake_provider(|_| Err(WingetError::CliNotFound));
        assert!(matches!(
            provider.export(ctx_with_log().0).await.unwrap_err(),
            ProviderError::Unavailable { ref reason, .. } if reason == "winget_cli_not_found"
        ));
    }

    #[test]
    fn parse_export_json_accepts_bom_and_packages_only_schema() {
        let bom = b"\xEF\xBB\xBF{\"Sources\":[]}";
        assert!(parse_export_json(bom).is_ok());
        let packages_only = br#"{"Packages":[]}"#;
        assert!(parse_export_json(packages_only).is_ok());
        assert!(parse_export_json(b"[]").is_err());
        assert!(parse_export_json(b"{}").is_err());
        assert!(parse_export_json(b"{ not json").is_err());
    }

    #[tokio::test]
    async fn missing_winget_executable_maps_to_unavailable_for_pin_and_export() {
        let missing = PathBuf::from(r"C:\definitely\missing\winget.exe");
        let provider = WingetProvider::with_cli(Arc::new(WingetCli::with_exe(missing)));
        let (ctx, _rx, _log) = ctx_with_log();
        let error = provider
            .set_pin(ctx, SetPinRequest::new(package(), PinPolicy::Pinning))
            .await
            .unwrap_err();
        assert!(
            matches!(error, ProviderError::Unavailable { ref reason, .. } if reason == "winget_cli_not_found"),
            "unexpected error: {error:?}"
        );

        let (ctx, _rx, _log) = ctx_with_log();
        let error = provider.export(ctx).await.unwrap_err();
        assert!(
            matches!(error, ProviderError::Unavailable { ref reason, .. } if reason == "winget_cli_not_found"),
            "unexpected error: {error:?}"
        );
        assert!(!provider.is_client_initialized());
    }

    #[test]
    fn pin_command_maps_blocked_without_panicking() {
        let request = SetPinRequest::new(package(), PinPolicy::Blocked);
        assert!(matches!(
            build_pin_command(&request),
            Err(ProviderError::InvalidRequest(_))
        ));
        let request = SetPinRequest::new(package(), PinPolicy::PinningToVersion);
        assert!(matches!(
            build_pin_command(&request),
            Err(ProviderError::InvalidRequest(_))
        ));
    }

    #[test]
    fn not_cancelled_before_completion() {
        // Guard against accidental cancellation of a fresh token.
        let token = CancelToken::new();
        let _guard = CancelGuard(token.clone());
        assert!(!token.is_cancelled());
    }
}
