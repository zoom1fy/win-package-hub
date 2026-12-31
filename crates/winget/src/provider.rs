//! [`WingetProvider`]: the read-side implementation of [`wingui_core::PackageProvider`]
//! backed by [`WingetClient`] (winget COM API).
//!
//! # Current scope (T2.1)
//!
//! Only reads are wired: `status`, `search`, `details`, `installed`, `upgrades` and the
//! inherent `list_sources` helper. Mutations (`install`, `uninstall`, `upgrade`) return
//! [`ProviderError::Unsupported`] and the matching capability flags are `false` until
//! T3.1 wires `WingetClient`'s COM mutations; `pinning`, `export_import`,
//! `source_management` and `rich_progress` are also `false` for now (T3.1/T5.1).
//!
//! # Laziness and blocking work
//!
//! [`WingetProvider::new`] never touches COM: the [`WingetClient`] is created lazily on
//! the first operation inside `tokio::task::spawn_blocking` (so the async runtime is
//! never blocked by COM activation). A failed initialization is not cached, so the next
//! call retries (for example after Desktop App Installer is installed). Every blocking
//! `WingetClient` call is dispatched through `spawn_blocking` and wrapped in a timeout:
//!
//! | Operation | Timeout |
//! |---|---|
//! | `status`, `list_sources` | 15 s (including lazy client initialization) |
//! | `search` | 30 s (cold `msstore` searches take up to ~8 s) |
//! | `details` | 60 s (warm ~0.4 s; a cold, contended first lookup was measured at ~26 s) |
//! | `installed`, `upgrades` | 120 s |
//!
//! When a timeout fires the caller gets [`ProviderError::Timeout`] (or a `timeout`
//! status for `status()`); the background blocking task may finish later and its result
//! is discarded.
//!
//! # Sources
//!
//! `PackageRef::source` is the winget **source display name** (`source_name` in the
//! winget DTOs, for example `winget`, `msstore`, `winget-font`), which is what search,
//! details, installed and upgrade results report. `WingetClient` accepts source ids or
//! display names case-insensitively, so the same value is valid for `SearchQuery::sources`
//! and `PackageRef::source`.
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
//! `details` is human-readable diagnostics (with HRESULTs) and should not be parsed.
//!
//! # Mapping notes
//!
//! * `InstalledPackage::installed_version` is never missing in `wingui-core`; winget
//!   entries without an installed version are mapped to `Version("Unknown")`.
//!   `UpgradeCandidate` behaves the same; upgrades without an available version are
//!   skipped with a warning.
//! * `scope` is [`wingui_core::InstallScopeInfo::Unknown`]: the COM read DTOs do not
//!   report it. Availability of updates is exposed through `upgrades()`.
//! * `installed()` passes winget's installed catalog through as-is. Uncorrelated entries
//!   have ARP-style ids (for example `ARP\Machine\X64\App_is1`) that do not satisfy
//!   `PackageRef::validate()` (ASCII letters, digits and `. _ - +` only); they are kept
//!   so the Installed list is complete, and core request validation rejects operations
//!   on such ids. See the T2.1 report for the open question.

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use wingui_core::{
    Capabilities, InstallRequest, InstalledPackage, OpCtx, OpOutcome, PackageDetails,
    PackageProvider, PackageRef, ProviderError, ProviderId, ProviderStatus, SearchQuery,
    SearchResult, SourceInfo, UninstallRequest, UpgradeCandidate, UpgradeRequest,
};

use crate::client::WingetClient;
use crate::dto::SearchOptions;
use crate::error::WingetError;
use crate::mapper;

const STATUS_TIMEOUT: Duration = Duration::from_secs(15);
const SOURCES_TIMEOUT: Duration = Duration::from_secs(15);
const SEARCH_TIMEOUT: Duration = Duration::from_secs(30);
const DETAILS_TIMEOUT: Duration = Duration::from_secs(60);
const INSTALLED_TIMEOUT: Duration = Duration::from_secs(120);
const UPGRADES_TIMEOUT: Duration = Duration::from_secs(120);

struct Inner {
    id: ProviderId,
    /// Lazily initialized `WingetClient`; shared by clones of the provider.
    client: tokio::sync::Mutex<Option<Arc<WingetClient>>>,
}

/// Read-side winget provider implementing [`wingui_core::PackageProvider`].
///
/// Cheap to clone: clones share the same lazily initialized [`WingetClient`]. See the
/// module documentation for capabilities, timeouts and status reason codes.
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
    /// Creates a provider without touching COM.
    ///
    /// The COM client is initialized lazily on the first operation; if winget is not
    /// available, `status()` reports `Unavailable` instead of this constructor failing.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                id: winget_provider_id(),
                client: tokio::sync::Mutex::new(None),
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
            }),
        }
    }

    /// Lists the configured winget sources mapped to [`wingui_core::SourceInfo`].
    ///
    /// Inherent helper for the runtime and future source management (T2.2/T5.1); it is
    /// not part of the [`PackageProvider`] trait yet.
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

    fn is_client_initialized(&self) -> bool {
        self.inner
            .client
            .try_lock()
            .map(|guard| guard.is_some())
            .unwrap_or(true)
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
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            if dir.join("winget.exe").is_file() {
                return true;
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let alias = PathBuf::from(local)
            .join("Microsoft")
            .join("WindowsApps")
            .join("winget.exe");
        return alias.is_file();
    }
    false
}

#[async_trait]
impl PackageProvider for WingetProvider {
    fn id(&self) -> &ProviderId {
        &self.inner.id
    }

    fn capabilities(&self) -> Capabilities {
        // T2.1: reads only. T3.1 flips `install`/`uninstall`/`upgrade` (and later
        // `rich_progress`/`pinning`/`export_import`) once the COM mutations are wired
        // through `OpCtx`; T5.1 owns `source_management`.
        Capabilities {
            search: true,
            details: true,
            install: false,
            uninstall: false,
            upgrade: false,
            pinning: false,
            export_import: false,
            source_management: false,
            rich_progress: false,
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
            let raw =
                run_blocking(move || client.search_with_options(&text, limit, &options)).await?;
            let result = raw.map_err(|err| mapper::map_winget_error(err, provider, None))?;
            Ok(mapper::map_search_result(provider, result))
        };
        with_timeout("search", SEARCH_TIMEOUT, run).await
    }

    async fn details(&self, package: &PackageRef) -> Result<PackageDetails, ProviderError> {
        package.validate()?;
        let provider = &self.inner.id;
        if &package.provider != provider {
            return Err(ProviderError::InvalidRequest(format!(
                "package `{package}` does not belong to provider `{provider}`"
            )));
        }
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
        let provider = &self.inner.id;
        let run = async {
            let client = self
                .client()
                .await
                .map_err(|err| mapper::map_winget_error(err, provider, None))?;
            // `limit == 0` requests the complete list.
            let raw = run_blocking(move || client.installed(0)).await?;
            let hits = raw.map_err(|err| mapper::map_winget_error(err, provider, None))?;
            Ok(mapper::map_installed_hits(provider, hits.items))
        };
        with_timeout("installed", INSTALLED_TIMEOUT, run).await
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

    async fn install(
        &self,
        _ctx: OpCtx,
        _request: InstallRequest,
    ) -> Result<OpOutcome, ProviderError> {
        // TODO(T3.1): wire `WingetClient::install` with OpCtx (progress via ctx.emit,
        // cancellation via ctx.cancel, log sink), map `MutationOutcome` to `OpOutcome`
        // and enable `Capabilities::install` at the same time.
        Err(ProviderError::Unsupported("install"))
    }

    async fn uninstall(
        &self,
        _ctx: OpCtx,
        _request: UninstallRequest,
    ) -> Result<OpOutcome, ProviderError> {
        // TODO(T3.1): wire `WingetClient::uninstall` and enable `Capabilities::uninstall`.
        Err(ProviderError::Unsupported("uninstall"))
    }

    async fn upgrade(
        &self,
        _ctx: OpCtx,
        _request: UpgradeRequest,
    ) -> Result<OpOutcome, ProviderError> {
        // TODO(T3.1): wire `WingetClient::upgrade` and enable `Capabilities::upgrade`.
        Err(ProviderError::Unsupported("upgrade"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;
    use wingui_core::{JobId, LogSink};

    fn provider() -> ProviderId {
        ProviderId::new("winget").unwrap()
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

    #[test]
    fn id_and_capabilities_are_stable_and_read_only() {
        let provider = WingetProvider::new();
        assert_eq!(provider.id(), &self::provider());
        assert_eq!(
            provider.capabilities(),
            Capabilities {
                search: true,
                details: true,
                install: false,
                uninstall: false,
                upgrade: false,
                pinning: false,
                export_import: false,
                source_management: false,
                rich_progress: false,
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

        let bad_id = PackageRef::new(self::provider(), "bad id");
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
    async fn mutations_report_unsupported() {
        let provider = WingetProvider::new();

        let install = provider
            .install(
                op_ctx(),
                InstallRequest::new(PackageRef::new(self::provider(), "Git.Git")),
            )
            .await
            .unwrap_err();
        assert_eq!(install, ProviderError::Unsupported("install"));
        assert_eq!(install.code(), "unsupported");

        let uninstall = provider
            .uninstall(
                op_ctx(),
                UninstallRequest::new(PackageRef::new(self::provider(), "Git.Git")),
            )
            .await
            .unwrap_err();
        assert_eq!(uninstall, ProviderError::Unsupported("uninstall"));

        let upgrade = provider
            .upgrade(
                op_ctx(),
                UpgradeRequest::new(PackageRef::new(self::provider(), "Git.Git")),
            )
            .await
            .unwrap_err();
        assert_eq!(upgrade, ProviderError::Unsupported("upgrade"));

        // Optional trait methods keep their default `Unsupported` behavior.
        let export = provider.export(op_ctx()).await.unwrap_err();
        assert_eq!(export, ProviderError::Unsupported("export"));

        let mut request = InstallRequest::new(PackageRef::new(self::provider(), "Git.Git"));
        request.accept_package_agreements = true;
        let install = provider.install(op_ctx(), request).await.unwrap_err();
        assert_eq!(install, ProviderError::Unsupported("install"));
        assert!(!provider.is_client_initialized());
    }
}
