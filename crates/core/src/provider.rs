//! The provider contract implemented by `winget`, `testkit` and any future backend.

use async_trait::async_trait;

use crate::error::ProviderError;
use crate::ids::{PackageRef, ProviderId};
use crate::model::{
    Capabilities, ExportDoc, InstalledPackage, PackageDetails, ProviderStatus, SearchResult,
    SourceInfo, UpgradeCandidate,
};
use crate::op::{OpCtx, OpOutcome};
use crate::request::{
    InstallRequest, SearchQuery, SetPinRequest, UninstallRequest, UpgradeRequest,
};

/// Backend contract for package discovery and management.
///
/// The trait is object-safe: the runtime stores providers as `Arc<dyn PackageProvider>`.
/// Methods take `&self`; providers are responsible for their own internal synchronization
/// (the winget provider serializes mutations through its COM actor).
///
/// ## Contract
///
/// * `status` never fails: provider health is expressed by [`ProviderStatus`].
/// * Read methods (`search`, `details`, `installed`, `upgrades`) are side-effect free and
///   must validate their input (for example `query.validate()?`, `package.validate()?`).
/// * Mutating methods (`install`, `uninstall`, `upgrade`, `set_pin`, `import`, `export`)
///   receive an [`OpCtx`] by value: they validate the request (returning
///   [`ProviderError::InvalidRequest`] before starting work), emit progress through
///   `ctx.progress`, write backend output to `ctx.log`, and honor `ctx.cancel`
///   cooperatively (returning [`ProviderError::Cancelled`] once cancelled).
/// * `capabilities` must be consistent with the implemented methods: the default
///   optional methods below return [`ProviderError::Unsupported`], and a provider that
///   advertises `pinning`/`export_import` must override the corresponding methods.
/// * Source listing (`sources`) is optional and read-only: it returns the configured
///   sources of the provider. Source management (add/remove/refresh) is intentionally
///   not part of this contract revision; the `source_management` capability flag is
///   reserved for T5.1.
#[async_trait]
pub trait PackageProvider: Send + Sync {
    /// Stable provider identifier (for example `winget` or `fake`).
    fn id(&self) -> &ProviderId;

    /// Feature flags describing what this provider supports.
    fn capabilities(&self) -> Capabilities;

    /// Current health of the provider (may perform a bounded health check).
    async fn status(&self) -> ProviderStatus;

    /// Searches packages according to `query`.
    async fn search(&self, query: SearchQuery) -> Result<SearchResult, ProviderError>;

    /// Returns detailed information about one package.
    async fn details(&self, package: &PackageRef) -> Result<PackageDetails, ProviderError>;

    /// Lists packages currently installed on the machine.
    async fn installed(&self) -> Result<Vec<InstalledPackage>, ProviderError>;

    /// Progressive installed preview: returns at most `limit` raw catalog entries without
    /// using or updating the full-list cache. Providers may return fewer entries when local
    /// rows are filtered out; callers ramp `limit` up and finish with [`Self::installed`].
    async fn installed_limited(&self, limit: u32) -> Result<Vec<InstalledPackage>, ProviderError> {
        let mut installed = self.installed().await?;
        installed.truncate(limit as usize);
        Ok(installed)
    }

    /// Lists installed packages that have an applicable upgrade.
    async fn upgrades(&self) -> Result<Vec<UpgradeCandidate>, ProviderError>;

    /// Lists the configured package sources of the provider. Read-only: adding, removing
    /// or refreshing sources is reserved for T5.1. Optional; default returns
    /// [`ProviderError::Unsupported`] with operation name `"sources"`.
    async fn sources(&self) -> Result<Vec<SourceInfo>, ProviderError> {
        Err(ProviderError::Unsupported("sources"))
    }

    /// Installs a package.
    async fn install(
        &self,
        ctx: OpCtx,
        request: InstallRequest,
    ) -> Result<OpOutcome, ProviderError>;

    /// Uninstalls an installed package.
    async fn uninstall(
        &self,
        ctx: OpCtx,
        request: UninstallRequest,
    ) -> Result<OpOutcome, ProviderError>;

    /// Upgrades an installed package.
    async fn upgrade(
        &self,
        ctx: OpCtx,
        request: UpgradeRequest,
    ) -> Result<OpOutcome, ProviderError>;

    /// Changes the pin of an installed package. Optional; default returns
    /// [`ProviderError::Unsupported`] with operation name `"set_pin"`.
    async fn set_pin(
        &self,
        _ctx: OpCtx,
        _request: SetPinRequest,
    ) -> Result<OpOutcome, ProviderError> {
        Err(ProviderError::Unsupported("set_pin"))
    }

    /// Exports the installed package list in a provider-specific format. Optional; default
    /// returns [`ProviderError::Unsupported`] with operation name `"export"`.
    async fn export(&self, _ctx: OpCtx) -> Result<ExportDoc, ProviderError> {
        Err(ProviderError::Unsupported("export"))
    }

    /// Native import of an [`ExportDoc`]. Optional; default returns
    /// [`ProviderError::Unsupported`] with operation name `"import"`.
    ///
    /// Note: the runtime import flow (architecture §5.3) parses `ExportDoc` into a plan
    /// and submits regular install/upgrade jobs instead of calling this method. It is
    /// kept in the contract for providers with a native batch import; implementations
    /// may leave the default.
    async fn import(&self, _ctx: OpCtx, _doc: ExportDoc) -> Result<OpOutcome, ProviderError> {
        Err(ProviderError::Unsupported("import"))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::ids::JobId;
    use crate::op::LogSink;

    /// Minimal provider implementing only the required methods.
    struct MinimalProvider {
        id: ProviderId,
    }

    impl MinimalProvider {
        fn new() -> Self {
            Self {
                id: ProviderId::new("minimal").unwrap(),
            }
        }
    }

    #[async_trait]
    impl PackageProvider for MinimalProvider {
        fn id(&self) -> &ProviderId {
            &self.id
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::none()
        }

        async fn status(&self) -> ProviderStatus {
            ProviderStatus::Ready(crate::model::ProviderInfo {
                id: self.id.clone(),
                name: "Minimal".into(),
                version: None,
                cli_available: None,
            })
        }

        async fn search(&self, query: SearchQuery) -> Result<SearchResult, ProviderError> {
            query.validate()?;
            Ok(SearchResult {
                hits: Vec::new(),
                truncated: false,
            })
        }

        async fn details(&self, package: &PackageRef) -> Result<PackageDetails, ProviderError> {
            Err(ProviderError::NotFound {
                package: package.clone(),
            })
        }

        async fn installed(&self) -> Result<Vec<InstalledPackage>, ProviderError> {
            Ok(Vec::new())
        }

        async fn upgrades(&self) -> Result<Vec<UpgradeCandidate>, ProviderError> {
            Ok(Vec::new())
        }

        async fn install(
            &self,
            _ctx: OpCtx,
            _request: InstallRequest,
        ) -> Result<OpOutcome, ProviderError> {
            Err(ProviderError::Unsupported("install"))
        }

        async fn uninstall(
            &self,
            _ctx: OpCtx,
            _request: UninstallRequest,
        ) -> Result<OpOutcome, ProviderError> {
            Err(ProviderError::Unsupported("uninstall"))
        }

        async fn upgrade(
            &self,
            _ctx: OpCtx,
            _request: UpgradeRequest,
        ) -> Result<OpOutcome, ProviderError> {
            Err(ProviderError::Unsupported("upgrade"))
        }
    }

    fn ctx() -> (OpCtx, mpsc::Receiver<crate::op::ProgressEvent>) {
        let (tx, rx) = mpsc::channel(8);
        (
            OpCtx::new(
                JobId::new_v7(),
                CancellationToken::new(),
                tx,
                LogSink::noop(),
            ),
            rx,
        )
    }

    fn package(provider: &ProviderId) -> PackageRef {
        PackageRef::new(provider.clone(), "Demo.App")
    }

    #[tokio::test]
    async fn default_optional_methods_report_unsupported() {
        let provider = MinimalProvider::new();
        let pkg = package(provider.id());

        let (c, _rx) = ctx();
        let err = provider
            .set_pin(
                c,
                SetPinRequest::new(pkg.clone(), crate::model::PinPolicy::Pinning),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, ProviderError::Unsupported("set_pin")));
        assert_eq!(err.code(), "unsupported");

        let (c, _rx) = ctx();
        let err = provider.export(c).await.unwrap_err();
        assert!(matches!(err, ProviderError::Unsupported("export")));

        let (c, _rx) = ctx();
        let doc = ExportDoc {
            provider: provider.id().clone(),
            format: "test.v1".into(),
            raw_json: serde_json::json!({}),
        };
        let err = provider.import(c, doc).await.unwrap_err();
        assert!(matches!(err, ProviderError::Unsupported("import")));

        let err = provider.sources().await.unwrap_err();
        assert!(matches!(err, ProviderError::Unsupported("sources")));
        assert_eq!(err.code(), "unsupported");
    }

    #[tokio::test]
    async fn provider_is_object_safe_and_usable_as_trait_object() {
        let provider: Arc<dyn PackageProvider> = Arc::new(MinimalProvider::new());
        assert_eq!(provider.id().as_str(), "minimal");
        assert_eq!(provider.capabilities(), Capabilities::none());
        assert!(provider.status().await.is_ready());

        // Valid query succeeds; invalid query is rejected by the provider's validation.
        let result = provider.search(SearchQuery::new("demo")).await.unwrap();
        assert!(result.hits.is_empty());
        assert!(!result.truncated);
        let err = provider.search(SearchQuery::new("   ")).await.unwrap_err();
        assert!(matches!(err, ProviderError::InvalidRequest(_)));

        let pkg = package(provider.id());
        assert!(matches!(
            provider.details(&pkg).await,
            Err(ProviderError::NotFound { .. })
        ));
        assert!(provider.installed().await.unwrap().is_empty());
        assert!(provider.upgrades().await.unwrap().is_empty());
        assert!(matches!(
            provider.sources().await,
            Err(ProviderError::Unsupported("sources"))
        ));

        // A trait object can call default methods too.
        let (c, _rx) = ctx();
        let err = provider
            .set_pin(
                c,
                SetPinRequest::new(pkg, crate::model::PinPolicy::Unpinning),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, ProviderError::Unsupported("set_pin")));
    }
}
