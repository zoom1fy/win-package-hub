//! IPC contract of the desktop shell: DTOs, [`ApiError`] and conversions from/to runtime/core
//! types.
//!
//! Every type that crosses the Tauri IPC boundary lives in this module and derives
//! [`specta::Type`], so `apps/desktop/src/bindings.ts` is generated from these definitions
//! (`cargo test -p wingui-desktop export_bindings`).
//!
//! # Wire shape
//!
//! The JSON shape of the DTOs mirrors the serialized runtime/core types: `snake_case` field
//! names, `snake_case` enum variants, the same tags (`action`, `state`, `type`/`data`) and the
//! same string forms for ids, versions and RFC 3339 UTC timestamps. Conversions are therefore
//! lossless and are covered by round-trip tests (`ipc::tests`).
//!
//! # Errors
//!
//! Commands return [`ApiError`] — a flat, typed error `{ code, message, retryable, details }`.
//! `code` comes from `AppError::code()` (or a shell-level code, see [`ApiError::window_unavailable`]
//! and [`ApiError::window_error`]); the UI maps `code` to localized text and actions and never
//! parses `message`.

use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use specta::Type;
use wingui_core::{
    BatchId, Capabilities, InstallMode, InstallRequest, InstallScope, InstallScopeInfo,
    InstalledPackage, JobId, OpOutcome, PackageDetails, PackageRef, PackageSummary, Phase,
    ProviderId, ProviderInfo, ProviderStatus, SearchQuery, SearchResult, SourceInfo,
    UninstallRequest, UpgradeCandidate, UpgradeRequest, Version,
};
use wingui_runtime::{
    AdvancedSettings, AppError, AppEvent, AppSnapshot, BatchKind, BatchSnapshot, BatchState,
    DataScope, EventEnvelope, ExecutionLane, HelperState, HistoryPage, HistoryQuery,
    HistorySettings, InstallSettings, InterruptReason, JobAction, JobError, JobProgress,
    JobSnapshot, JobState, JobStateFilter, Language, LogLevel, ProviderSnapshot, Settings,
    SubmitRequest, SubmitResult, Theme, UiSettings, DEFAULT_HISTORY_LIMIT,
};

/// Name of the Tauri event that carries every runtime [`EventEnvelopeDto`] to the WebView.
pub const APP_EVENT: &str = "app://event";

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// Typed error returned by every Tauri command (`Result<T, ApiError>`).
///
/// * `code` — stable machine-readable code: `AppError::code()` for runtime/provider failures
///   (for example `provider_not_found`, `installer_failed`, `requires_elevation`, `conflict`,
///   `invalid_request`, `shutdown`, ...) or a shell-level code (`window_unavailable`,
///   `window_error`). The UI translates `code` into text/actions and never parses `message`.
/// * `message` — English diagnostic for logs and tooltips.
/// * `retryable` — `AppError::is_retryable()`: retrying the same call may succeed without user
///   action.
/// * `details` — structured diagnostics: for provider errors the serialized `ProviderError`
///   (e.g. `{"installer_failed":{"hresult":...,"exit_code":...,"message":...}}`), otherwise
///   `null`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ApiError {
    /// Stable machine-readable error code (never localized).
    pub code: String,
    /// Human-readable diagnostic; must not be parsed by the UI.
    pub message: String,
    /// Whether retrying the same call may succeed without user action.
    pub retryable: bool,
    /// Optional structured diagnostics (serialized `ProviderError` for provider failures).
    pub details: Option<serde_json::Value>,
}

impl ApiError {
    /// Builds an error from its parts.
    pub fn new(
        code: impl Into<String>,
        message: impl Into<String>,
        retryable: bool,
        details: Option<serde_json::Value>,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable,
            details,
        }
    }

    /// Shell-level validation error (`code = "invalid_request"`): malformed ids or
    /// inconsistent request arguments rejected before reaching the runtime.
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new("invalid_request", message, false, None)
    }

    /// Shell-level error (`code = "window_unavailable"`): the `main` window is missing.
    pub fn window_unavailable(message: impl Into<String>) -> Self {
        Self::new("window_unavailable", message, false, None)
    }

    /// Shell-level error (`code = "window_error"`): a Tauri window operation failed.
    pub fn window_error(message: impl Into<String>) -> Self {
        Self::new("window_error", message, false, None)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

/// Single place where runtime errors become IPC errors.
///
/// `code`, `retryable` and `details` are copied verbatim from [`AppError`], so the IPC contract
/// stays in lockstep with the runtime error taxonomy.
impl From<AppError> for ApiError {
    fn from(error: AppError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
            retryable: error.is_retryable(),
            details: error.details(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Identifier / provider helpers
// ---------------------------------------------------------------------------------------------

/// Parses a provider id from IPC input; invalid ids become `invalid_request`.
pub fn parse_provider_id(value: &str) -> Result<ProviderId, ApiError> {
    ProviderId::new(value).map_err(|error| ApiError::from(AppError::from(error)))
}

/// Parses a job id (UUID string) from IPC input; malformed ids become `invalid_request`.
pub fn parse_job_id(value: &str) -> Result<JobId, ApiError> {
    JobId::from_str(value).map_err(|_| {
        ApiError::invalid_request(format!("invalid job id (expected a UUID): `{value}`"))
    })
}

/// Parses a batch id (UUID string) from IPC input; malformed ids become `invalid_request`.
pub fn parse_batch_id(value: &str) -> Result<BatchId, ApiError> {
    BatchId::from_str(value).map_err(|_| {
        ApiError::invalid_request(format!("invalid batch id (expected a UUID): `{value}`"))
    })
}

// ---------------------------------------------------------------------------------------------
// Core model DTOs
// ---------------------------------------------------------------------------------------------

/// Install scope (`any` / `user` / `machine`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum InstallScopeDto {
    /// Let the provider choose.
    Any,
    /// Per-user install.
    User,
    /// Machine-wide install.
    Machine,
}

impl From<InstallScope> for InstallScopeDto {
    fn from(value: InstallScope) -> Self {
        match value {
            InstallScope::Any => Self::Any,
            InstallScope::User => Self::User,
            InstallScope::Machine => Self::Machine,
        }
    }
}

impl From<InstallScopeDto> for InstallScope {
    fn from(value: InstallScopeDto) -> Self {
        match value {
            InstallScopeDto::Any => Self::Any,
            InstallScopeDto::User => Self::User,
            InstallScopeDto::Machine => Self::Machine,
        }
    }
}

/// Install mode (`default` / `silent` / `interactive`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum InstallModeDto {
    /// Provider default.
    Default,
    /// Silent install.
    Silent,
    /// Interactive installer UI.
    Interactive,
}

impl From<InstallMode> for InstallModeDto {
    fn from(value: InstallMode) -> Self {
        match value {
            InstallMode::Default => Self::Default,
            InstallMode::Silent => Self::Silent,
            InstallMode::Interactive => Self::Interactive,
        }
    }
}

impl From<InstallModeDto> for InstallMode {
    fn from(value: InstallModeDto) -> Self {
        match value {
            InstallModeDto::Default => Self::Default,
            InstallModeDto::Silent => Self::Silent,
            InstallModeDto::Interactive => Self::Interactive,
        }
    }
}

/// Scope reported for an installed package (`user` / `machine` / `unknown`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum InstallScopeInfoDto {
    /// Per-user install.
    User,
    /// Machine-wide install.
    Machine,
    /// Scope is unknown.
    #[default]
    Unknown,
}

impl From<InstallScopeInfo> for InstallScopeInfoDto {
    fn from(value: InstallScopeInfo) -> Self {
        match value {
            InstallScopeInfo::User => Self::User,
            InstallScopeInfo::Machine => Self::Machine,
            InstallScopeInfo::Unknown => Self::Unknown,
        }
    }
}

/// Feature flags advertised by a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
pub struct CapabilitiesDto {
    /// Package search is supported.
    pub search: bool,
    /// Package details are supported.
    pub details: bool,
    /// Install is supported.
    pub install: bool,
    /// Uninstall is supported.
    pub uninstall: bool,
    /// Upgrade is supported.
    pub upgrade: bool,
    /// Pinning is supported.
    pub pinning: bool,
    /// Export/import is supported.
    pub export_import: bool,
    /// Source management is supported.
    pub source_management: bool,
    /// Rich progress events are supported.
    pub rich_progress: bool,
}

impl From<Capabilities> for CapabilitiesDto {
    fn from(value: Capabilities) -> Self {
        Self {
            search: value.search,
            details: value.details,
            install: value.install,
            uninstall: value.uninstall,
            upgrade: value.upgrade,
            pinning: value.pinning,
            export_import: value.export_import,
            source_management: value.source_management,
            rich_progress: value.rich_progress,
        }
    }
}

/// A configured package source of a provider (read-only listing).
///
/// JSON mirrors [`wingui_core::SourceInfo`]: `{ "id", "name", "type", "argument", "explicit" }`
/// (`kind` is serialized as `type`). `name` is the value accepted by `SearchQueryDto.sources`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SourceInfoDto {
    /// Source identifier (for example `winget` or `msstore`).
    pub id: String,
    /// Human-readable source name (what search filters and package refs report).
    pub name: String,
    /// Provider-specific source type (for example a winget source type GUID/name).
    #[serde(rename = "type")]
    pub kind: String,
    /// Provider-specific source argument (URL, path, or similar), when present.
    pub argument: Option<String>,
    /// `true` when the source was explicitly configured by the user.
    pub explicit: bool,
}

impl From<SourceInfo> for SourceInfoDto {
    fn from(value: SourceInfo) -> Self {
        Self {
            id: value.id,
            name: value.name,
            kind: value.kind,
            argument: value.argument,
            explicit: value.explicit,
        }
    }
}

/// Static provider information reported when the provider is ready.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProviderInfoDto {
    /// Provider id (for example `fake` or `winget`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Provider/backend version.
    pub version: Option<String>,
    /// Whether the CLI backend is available.
    pub cli_available: Option<bool>,
}

impl From<ProviderInfo> for ProviderInfoDto {
    fn from(value: ProviderInfo) -> Self {
        Self {
            id: value.id.into(),
            name: value.name,
            version: value.version,
            cli_available: value.cli_available,
        }
    }
}

/// Cached health status of a provider.
///
/// JSON: tagged by `state` — `{"state":"checking"}`, `{"state":"ready","id":...,"name":...,...}`,
/// `{"state":"degraded","reason":...,"details":...}`, `{"state":"unavailable","reason":...,"details":...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ProviderStatusDto {
    /// Health check not completed yet.
    Checking,
    /// Provider is ready; carries its static info.
    Ready(ProviderInfoDto),
    /// Provider works with limitations.
    Degraded {
        /// Short reason.
        reason: String,
        /// Optional diagnostic details.
        details: Option<String>,
    },
    /// Provider cannot be used.
    Unavailable {
        /// Short reason.
        reason: String,
        /// Optional diagnostic details.
        details: Option<String>,
    },
}

impl From<ProviderStatus> for ProviderStatusDto {
    fn from(value: ProviderStatus) -> Self {
        match value {
            ProviderStatus::Checking => Self::Checking,
            ProviderStatus::Ready(info) => Self::Ready(info.into()),
            ProviderStatus::Degraded { reason, details } => Self::Degraded { reason, details },
            ProviderStatus::Unavailable { reason, details } => {
                Self::Unavailable { reason, details }
            }
        }
    }
}

/// Reference to a package within a provider.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct PackageRefDto {
    /// Provider that owns the package.
    pub provider: String,
    /// Provider-specific package identifier.
    pub id: String,
    /// Optional source identifier.
    pub source: Option<String>,
}

impl From<PackageRef> for PackageRefDto {
    fn from(value: PackageRef) -> Self {
        Self {
            provider: value.provider.into(),
            id: value.id,
            source: value.source,
        }
    }
}

impl TryFrom<PackageRefDto> for PackageRef {
    type Error = ApiError;

    fn try_from(dto: PackageRefDto) -> Result<Self, ApiError> {
        let provider = parse_provider_id(&dto.provider)?;
        let package = Self {
            provider,
            id: dto.id,
            source: dto.source,
        };
        package
            .validate()
            .map_err(|error| ApiError::from(AppError::from(error)))?;
        Ok(package)
    }
}

/// One search hit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PackageSummaryDto {
    /// Package reference.
    pub package: PackageRefDto,
    /// Display name.
    pub name: String,
    /// Publisher.
    pub publisher: Option<String>,
    /// Latest known version.
    pub latest_version: Option<String>,
    /// Short summary.
    pub summary: Option<String>,
    /// Icon URL (HTTPS, never rendered as SVG).
    pub icon_url: Option<String>,
}

impl From<PackageSummary> for PackageSummaryDto {
    fn from(value: PackageSummary) -> Self {
        Self {
            package: value.package.into(),
            name: value.name,
            publisher: value.publisher,
            latest_version: value.latest_version.map(|version| version.0),
            summary: value.summary,
            icon_url: value.icon_url,
        }
    }
}

/// Full package details.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PackageDetailsDto {
    /// Package reference.
    pub package: PackageRefDto,
    /// Display name.
    pub name: String,
    /// Publisher.
    pub publisher: Option<String>,
    /// Long description.
    pub description: Option<String>,
    /// Homepage URL.
    pub homepage: Option<String>,
    /// License name.
    pub license: Option<String>,
    /// License URL.
    pub license_url: Option<String>,
    /// Latest known version.
    pub latest_version: Option<String>,
    /// Known versions.
    pub versions: Vec<String>,
    /// Installer types (for example `exe`, `msi`).
    pub installer_types: Vec<String>,
    /// Tags.
    pub tags: Vec<String>,
    /// Icon URL.
    pub icon_url: Option<String>,
}

impl From<PackageDetails> for PackageDetailsDto {
    fn from(value: PackageDetails) -> Self {
        Self {
            package: value.package.into(),
            name: value.name,
            publisher: value.publisher,
            description: value.description,
            homepage: value.homepage,
            license: value.license,
            license_url: value.license_url,
            latest_version: value.latest_version.map(|version| version.0),
            versions: value
                .versions
                .into_iter()
                .map(|version| version.0)
                .collect(),
            installer_types: value.installer_types,
            tags: value.tags,
            icon_url: value.icon_url,
        }
    }
}

/// Result of a package search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SearchResultDto {
    /// Search hits.
    pub hits: Vec<PackageSummaryDto>,
    /// `true` when the provider cut the result list at the requested limit.
    pub truncated: bool,
}

impl From<SearchResult> for SearchResultDto {
    fn from(value: SearchResult) -> Self {
        Self {
            hits: value.hits.into_iter().map(Into::into).collect(),
            truncated: value.truncated,
        }
    }
}

/// Search request: target provider plus the search query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SearchRequestDto {
    /// Provider id to search in (from `app_snapshot().providers`).
    pub provider: String,
    /// Search query.
    pub query: SearchQueryDto,
}

/// Search query parameters (mirrors `wingui_core::SearchQuery`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SearchQueryDto {
    /// Search text (1..=200 characters).
    pub text: String,
    /// Optional source ids to restrict the search to.
    pub sources: Option<Vec<String>>,
    /// Maximum number of hits (1..=500).
    pub limit: u32,
    /// Match the exact package id only.
    pub exact_id: bool,
}

impl TryFrom<SearchQueryDto> for SearchQuery {
    type Error = ApiError;

    fn try_from(dto: SearchQueryDto) -> Result<Self, ApiError> {
        let query = Self {
            text: dto.text,
            sources: dto.sources,
            limit: dto.limit,
            exact_id: dto.exact_id,
        };
        query
            .validate()
            .map_err(|error| ApiError::from(AppError::from(error)))?;
        Ok(query)
    }
}

impl From<SearchQuery> for SearchQueryDto {
    fn from(value: SearchQuery) -> Self {
        Self {
            text: value.text,
            sources: value.sources,
            limit: value.limit,
            exact_id: value.exact_id,
        }
    }
}

/// An installed package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InstalledPackageDto {
    /// Package reference.
    pub package: PackageRefDto,
    /// Display name.
    pub name: String,
    /// Publisher.
    pub publisher: Option<String>,
    /// Installed version.
    pub installed_version: String,
    /// Install scope.
    pub scope: InstallScopeInfoDto,
}

impl From<InstalledPackage> for InstalledPackageDto {
    fn from(value: InstalledPackage) -> Self {
        Self {
            package: value.package.into(),
            name: value.name,
            publisher: value.publisher,
            installed_version: value.installed_version.0,
            scope: value.scope.into(),
        }
    }
}

/// A package with an available upgrade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpgradeCandidateDto {
    /// Package reference.
    pub package: PackageRefDto,
    /// Display name.
    pub name: String,
    /// Publisher.
    pub publisher: Option<String>,
    /// Installed version.
    pub installed_version: String,
    /// Version available for upgrade.
    pub available_version: String,
    /// Install scope.
    pub scope: InstallScopeInfoDto,
}

impl From<UpgradeCandidate> for UpgradeCandidateDto {
    fn from(value: UpgradeCandidate) -> Self {
        Self {
            package: value.package.into(),
            name: value.name,
            publisher: value.publisher,
            installed_version: value.installed_version.0,
            available_version: value.available_version.0,
            scope: value.scope.into(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Requests: install / uninstall / upgrade / submit
// ---------------------------------------------------------------------------------------------

/// Parameters of an install request (mirrors `wingui_core::InstallRequest`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InstallRequestDto {
    /// Package to install.
    pub package: PackageRefDto,
    /// Optional exact version.
    pub version: Option<String>,
    /// Requested install scope.
    pub scope: InstallScopeDto,
    /// Install mode.
    pub mode: InstallModeDto,
    /// Optional install location.
    pub install_location: Option<String>,
    /// Accept package agreements on behalf of the user.
    pub accept_package_agreements: bool,
    /// Skip installer dependencies.
    pub skip_dependencies: bool,
}

impl TryFrom<InstallRequestDto> for InstallRequest {
    type Error = ApiError;

    fn try_from(dto: InstallRequestDto) -> Result<Self, ApiError> {
        let request = Self {
            package: dto.package.try_into()?,
            version: dto.version.map(Version::new),
            scope: dto.scope.into(),
            mode: dto.mode.into(),
            install_location: dto.install_location,
            accept_package_agreements: dto.accept_package_agreements,
            skip_dependencies: dto.skip_dependencies,
        };
        request
            .validate()
            .map_err(|error| ApiError::from(AppError::from(error)))?;
        Ok(request)
    }
}

impl From<InstallRequest> for InstallRequestDto {
    fn from(value: InstallRequest) -> Self {
        Self {
            package: value.package.into(),
            version: value.version.map(|version| version.0),
            scope: value.scope.into(),
            mode: value.mode.into(),
            install_location: value.install_location,
            accept_package_agreements: value.accept_package_agreements,
            skip_dependencies: value.skip_dependencies,
        }
    }
}

/// Parameters of an uninstall request (mirrors `wingui_core::UninstallRequest`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UninstallRequestDto {
    /// Package to uninstall.
    pub package: PackageRefDto,
    /// Install scope.
    pub scope: InstallScopeDto,
    /// Uninstall mode.
    pub mode: InstallModeDto,
}

impl TryFrom<UninstallRequestDto> for UninstallRequest {
    type Error = ApiError;

    fn try_from(dto: UninstallRequestDto) -> Result<Self, ApiError> {
        let request = Self {
            package: dto.package.try_into()?,
            scope: dto.scope.into(),
            mode: dto.mode.into(),
        };
        request
            .validate()
            .map_err(|error| ApiError::from(AppError::from(error)))?;
        Ok(request)
    }
}

impl From<UninstallRequest> for UninstallRequestDto {
    fn from(value: UninstallRequest) -> Self {
        Self {
            package: value.package.into(),
            scope: value.scope.into(),
            mode: value.mode.into(),
        }
    }
}

/// Parameters of an upgrade request (mirrors `wingui_core::UpgradeRequest`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpgradeRequestDto {
    /// Package to upgrade.
    pub package: PackageRefDto,
    /// Optional target version.
    pub version: Option<String>,
    /// Install scope.
    pub scope: InstallScopeDto,
    /// Upgrade mode.
    pub mode: InstallModeDto,
    /// Accept package agreements on behalf of the user.
    pub accept_package_agreements: bool,
    /// Skip installer dependencies.
    pub skip_dependencies: bool,
}

impl TryFrom<UpgradeRequestDto> for UpgradeRequest {
    type Error = ApiError;

    fn try_from(dto: UpgradeRequestDto) -> Result<Self, ApiError> {
        let request = Self {
            package: dto.package.try_into()?,
            version: dto.version.map(Version::new),
            scope: dto.scope.into(),
            mode: dto.mode.into(),
            accept_package_agreements: dto.accept_package_agreements,
            skip_dependencies: dto.skip_dependencies,
        };
        request
            .validate()
            .map_err(|error| ApiError::from(AppError::from(error)))?;
        Ok(request)
    }
}

impl From<UpgradeRequest> for UpgradeRequestDto {
    fn from(value: UpgradeRequest) -> Self {
        Self {
            package: value.package.into(),
            version: value.version.map(|version| version.0),
            scope: value.scope.into(),
            mode: value.mode.into(),
            accept_package_agreements: value.accept_package_agreements,
            skip_dependencies: value.skip_dependencies,
        }
    }
}

/// Request accepted by `submit_job` (mirrors `wingui_runtime::SubmitRequest`).
///
/// JSON is internally tagged by `action`: `{"action":"install","package":{...},...}`,
/// `{"action":"uninstall",...}`, `{"action":"upgrade",...}`,
/// `{"action":"upgrade_all","provider":"fake","targets":null}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SubmitRequestDto {
    /// Install a package.
    Install(InstallRequestDto),
    /// Uninstall a package.
    Uninstall(UninstallRequestDto),
    /// Upgrade one package.
    Upgrade(UpgradeRequestDto),
    /// Upgrade every available package of a provider as one batch.
    UpgradeAll {
        /// Provider whose packages are upgraded.
        provider: String,
        /// Optional subset of packages; `null`/omitted means every available upgrade.
        #[serde(default)]
        targets: Option<Vec<PackageRefDto>>,
    },
}

impl TryFrom<SubmitRequestDto> for SubmitRequest {
    type Error = ApiError;

    fn try_from(dto: SubmitRequestDto) -> Result<Self, ApiError> {
        match dto {
            SubmitRequestDto::Install(request) => Ok(Self::Install(request.try_into()?)),
            SubmitRequestDto::Uninstall(request) => Ok(Self::Uninstall(request.try_into()?)),
            SubmitRequestDto::Upgrade(request) => Ok(Self::Upgrade(request.try_into()?)),
            SubmitRequestDto::UpgradeAll { provider, targets } => {
                let provider = parse_provider_id(&provider)?;
                let targets = match targets {
                    Some(targets) => Some(
                        targets
                            .into_iter()
                            .map(PackageRef::try_from)
                            .collect::<Result<Vec<_>, _>>()?,
                    ),
                    None => None,
                };
                Ok(Self::UpgradeAll { provider, targets })
            }
        }
    }
}

impl From<SubmitRequest> for SubmitRequestDto {
    fn from(value: SubmitRequest) -> Self {
        match value {
            SubmitRequest::Install(request) => Self::Install(request.into()),
            SubmitRequest::Uninstall(request) => Self::Uninstall(request.into()),
            SubmitRequest::Upgrade(request) => Self::Upgrade(request.into()),
            SubmitRequest::UpgradeAll { provider, targets } => Self::UpgradeAll {
                provider: provider.into(),
                targets: targets.map(|targets| targets.into_iter().map(Into::into).collect()),
            },
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Jobs, batches, progress
// ---------------------------------------------------------------------------------------------

/// Operation a job performs (mirrors `wingui_runtime::JobAction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum JobActionDto {
    /// Install.
    Install,
    /// Uninstall.
    Uninstall,
    /// Upgrade.
    Upgrade,
    /// Pin (reserved).
    Pin,
    /// Export (reserved).
    Export,
    /// Import (reserved).
    Import,
    /// Refresh sources (reserved).
    RefreshSources,
}

impl From<JobAction> for JobActionDto {
    fn from(value: JobAction) -> Self {
        match value {
            JobAction::Install => Self::Install,
            JobAction::Uninstall => Self::Uninstall,
            JobAction::Upgrade => Self::Upgrade,
            JobAction::Pin => Self::Pin,
            JobAction::Export => Self::Export,
            JobAction::Import => Self::Import,
            JobAction::RefreshSources => Self::RefreshSources,
        }
    }
}

impl From<JobActionDto> for JobAction {
    fn from(value: JobActionDto) -> Self {
        match value {
            JobActionDto::Install => Self::Install,
            JobActionDto::Uninstall => Self::Uninstall,
            JobActionDto::Upgrade => Self::Upgrade,
            JobActionDto::Pin => Self::Pin,
            JobActionDto::Export => Self::Export,
            JobActionDto::Import => Self::Import,
            JobActionDto::RefreshSources => Self::RefreshSources,
        }
    }
}

/// Why an active job was interrupted by the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum InterruptReasonDto {
    /// Application restarted while the job was unfinished.
    AppRestart,
    /// Application shut down while the job was active.
    AppExit,
    /// Elevated helper was lost (reserved for T4).
    HelperLost,
}

impl From<InterruptReason> for InterruptReasonDto {
    fn from(value: InterruptReason) -> Self {
        match value {
            InterruptReason::AppRestart => Self::AppRestart,
            InterruptReason::AppExit => Self::AppExit,
            InterruptReason::HelperLost => Self::HelperLost,
        }
    }
}

/// Lifecycle state of a job (mirrors `wingui_runtime::JobState`).
///
/// Unit variants are plain strings (`"queued"`, `"running"`, ...); `Interrupted` is
/// `{"interrupted":{"reason":"app_exit"}}` — the same shape as the runtime serializes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum JobStateDto {
    /// Waiting in the provider queue.
    Queued,
    /// Waiting for the elevated helper (reserved for T4).
    WaitingForElevation,
    /// Executing.
    Running,
    /// Cancellation requested.
    Cancelling,
    /// Finished successfully.
    Succeeded,
    /// Finished with an error.
    Failed,
    /// Cancelled before completion.
    Cancelled,
    /// Interrupted by the runtime.
    Interrupted {
        /// What interrupted the job.
        reason: InterruptReasonDto,
    },
}

impl From<JobState> for JobStateDto {
    fn from(value: JobState) -> Self {
        match value {
            JobState::Queued => Self::Queued,
            JobState::WaitingForElevation => Self::WaitingForElevation,
            JobState::Running => Self::Running,
            JobState::Cancelling => Self::Cancelling,
            JobState::Succeeded => Self::Succeeded,
            JobState::Failed => Self::Failed,
            JobState::Cancelled => Self::Cancelled,
            JobState::Interrupted { reason } => Self::Interrupted {
                reason: reason.into(),
            },
        }
    }
}

/// State filter for `list_history` (mirrors `wingui_runtime::JobStateFilter`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum JobStateFilterDto {
    /// `Queued`.
    Queued,
    /// `WaitingForElevation`.
    WaitingForElevation,
    /// `Running`.
    Running,
    /// `Cancelling`.
    Cancelling,
    /// `Succeeded`.
    Succeeded,
    /// `Failed`.
    Failed,
    /// `Cancelled`.
    Cancelled,
    /// `Interrupted` (any reason).
    Interrupted,
}

impl From<JobStateFilterDto> for JobStateFilter {
    fn from(value: JobStateFilterDto) -> Self {
        match value {
            JobStateFilterDto::Queued => Self::Queued,
            JobStateFilterDto::WaitingForElevation => Self::WaitingForElevation,
            JobStateFilterDto::Running => Self::Running,
            JobStateFilterDto::Cancelling => Self::Cancelling,
            JobStateFilterDto::Succeeded => Self::Succeeded,
            JobStateFilterDto::Failed => Self::Failed,
            JobStateFilterDto::Cancelled => Self::Cancelled,
            JobStateFilterDto::Interrupted => Self::Interrupted,
        }
    }
}

/// Where a job executes (`local` or `elevated`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionLaneDto {
    /// Executed in-process by the provider.
    Local,
    /// Routed through the elevated helper (reserved for T4).
    Elevated,
}

impl From<ExecutionLane> for ExecutionLaneDto {
    fn from(value: ExecutionLane) -> Self {
        match value {
            ExecutionLane::Local => Self::Local,
            ExecutionLane::Elevated => Self::Elevated,
        }
    }
}

/// Coarse progress phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PhaseDto {
    /// Resolving the package and preparing.
    Preparing,
    /// Downloading the installer payload.
    Downloading,
    /// Running the installer/uninstaller.
    Installing,
    /// Finalizing.
    Finalizing,
}

impl From<Phase> for PhaseDto {
    fn from(value: Phase) -> Self {
        match value {
            Phase::Preparing => Self::Preparing,
            Phase::Downloading => Self::Downloading,
            Phase::Installing => Self::Installing,
            Phase::Finalizing => Self::Finalizing,
        }
    }
}

/// Structured error of a failed or interrupted job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct JobErrorDto {
    /// Stable machine-readable code (for interrupted jobs: `interrupted.<reason>`).
    pub code: String,
    /// Human-readable message; never parsed by the UI.
    pub message: String,
    /// Whether retrying the same request may succeed without user action.
    pub retryable: bool,
    /// Serialized `ProviderError` for provider failures.
    pub details: Option<serde_json::Value>,
}

impl From<JobError> for JobErrorDto {
    fn from(value: JobError) -> Self {
        Self {
            code: value.code,
            message: value.message,
            retryable: value.retryable,
            details: value.details,
        }
    }
}

/// Progress of a job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct JobProgressDto {
    /// Current coarse phase.
    pub phase: Option<PhaseDto>,
    /// Normalized progress `0.0..=1.0`.
    pub fraction: Option<f32>,
    /// Bytes downloaded so far.
    pub bytes: Option<u64>,
    /// Total download size in bytes.
    pub total: Option<u64>,
    /// Latest human-readable status message.
    pub message: Option<String>,
    /// When the progress was last updated (UTC, RFC 3339).
    pub updated_at: DateTime<Utc>,
}

impl From<JobProgress> for JobProgressDto {
    fn from(value: JobProgress) -> Self {
        Self {
            phase: value.phase.map(Into::into),
            fraction: value.fraction,
            bytes: value.bytes,
            total: value.total,
            message: value.message,
            updated_at: value.updated_at,
        }
    }
}

/// Result of a succeeded job.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OpOutcomeDto {
    /// Version installed after the operation, when applicable.
    pub installed_version: Option<String>,
    /// Whether a system reboot is required to finish.
    pub reboot_required: bool,
    /// Whether the goal was already met without changes.
    pub already_satisfied: bool,
    /// Optional human-readable note.
    pub message: Option<String>,
}

impl From<OpOutcome> for OpOutcomeDto {
    fn from(value: OpOutcome) -> Self {
        Self {
            installed_version: value.installed_version.map(|version| version.0),
            reboot_required: value.reboot_required,
            already_satisfied: value.already_satisfied,
            message: value.message,
        }
    }
}

/// Full state of a job at a point in time (carried by `JobUpdated` events and job commands).
///
/// `revision` starts at `1` and grows on every change (including accepted progress updates);
/// consumers must apply only snapshots with a newer revision than they hold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct JobSnapshotDto {
    /// Job id (UUID string).
    pub id: String,
    /// Batch this job belongs to, if any.
    pub batch_id: Option<String>,
    /// Provider that executes the job.
    pub provider: String,
    /// Operation kind.
    pub action: JobActionDto,
    /// Package the job operates on.
    pub target: Option<PackageRefDto>,
    /// Human-readable title (for example `Install Git.Git`).
    pub title: String,
    /// Current lifecycle state.
    pub state: JobStateDto,
    /// Latest progress.
    pub progress: JobProgressDto,
    /// Execution lane.
    pub execution: ExecutionLaneDto,
    /// Revision of this snapshot, starting at `1`.
    pub revision: u64,
    /// When the job was submitted (UTC).
    pub created_at: DateTime<Utc>,
    /// When the provider operation started (UTC).
    pub started_at: Option<DateTime<Utc>>,
    /// When the job reached a terminal state (UTC).
    pub finished_at: Option<DateTime<Utc>>,
    /// Error of a failed/interrupted job.
    pub error: Option<JobErrorDto>,
    /// Result of a succeeded job.
    pub outcome: Option<OpOutcomeDto>,
}

impl From<JobSnapshot> for JobSnapshotDto {
    fn from(value: JobSnapshot) -> Self {
        Self {
            id: value.id.to_string(),
            batch_id: value.batch_id.map(|id| id.to_string()),
            provider: value.provider.into(),
            action: value.action.into(),
            target: value.target.map(Into::into),
            title: value.title,
            state: value.state.into(),
            progress: value.progress.into(),
            execution: value.execution.into(),
            revision: value.revision,
            created_at: value.created_at,
            started_at: value.started_at,
            finished_at: value.finished_at,
            error: value.error.map(Into::into),
            outcome: value.outcome.map(Into::into),
        }
    }
}

/// Kind of batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BatchKindDto {
    /// Upgrade every upgradable package of a provider.
    UpgradeAll,
}

impl From<BatchKind> for BatchKindDto {
    fn from(value: BatchKind) -> Self {
        match value {
            BatchKind::UpgradeAll => Self::UpgradeAll,
        }
    }
}

/// Aggregate state of a batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BatchStateDto {
    /// All jobs are still queued.
    Queued,
    /// At least one job started and the batch is not finished.
    Running,
    /// Every job succeeded.
    Completed,
    /// Finished and at least one job failed or was interrupted.
    CompletedWithErrors,
    /// Finished, none failed, at least one was cancelled.
    Cancelled,
}

impl From<BatchState> for BatchStateDto {
    fn from(value: BatchState) -> Self {
        match value {
            BatchState::Queued => Self::Queued,
            BatchState::Running => Self::Running,
            BatchState::Completed => Self::Completed,
            BatchState::CompletedWithErrors => Self::CompletedWithErrors,
            BatchState::Cancelled => Self::Cancelled,
        }
    }
}

/// Full state of a batch at a point in time (`UpgradeAll`).
///
/// `failed` includes jobs in state `Failed` and `Interrupted`; `done == succeeded + failed +
/// cancelled`; `total` is the number of jobs in the batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct BatchSnapshotDto {
    /// Batch id (UUID string).
    pub id: String,
    /// Kind of batch.
    pub kind: BatchKindDto,
    /// Provider that executes the batch jobs.
    pub provider: String,
    /// Jobs of the batch in submission order.
    pub job_ids: Vec<String>,
    /// Aggregate state.
    pub state: BatchStateDto,
    /// Number of jobs in the batch.
    pub total: u32,
    /// Number of terminal jobs (`succeeded + failed + cancelled`).
    pub done: u32,
    /// Jobs that succeeded.
    pub succeeded: u32,
    /// Jobs that failed or were interrupted.
    pub failed: u32,
    /// Jobs that were cancelled.
    pub cancelled: u32,
    /// When the batch was created (UTC).
    pub created_at: DateTime<Utc>,
    /// When the batch reached a terminal state (UTC).
    pub finished_at: Option<DateTime<Utc>>,
    /// Revision of this snapshot, starting at `1`.
    pub revision: u64,
}

impl From<BatchSnapshot> for BatchSnapshotDto {
    fn from(value: BatchSnapshot) -> Self {
        Self {
            id: value.id.to_string(),
            kind: value.kind.into(),
            provider: value.provider.into(),
            job_ids: value.job_ids.into_iter().map(|id| id.to_string()).collect(),
            state: value.state.into(),
            total: value.total,
            done: value.done,
            succeeded: value.succeeded,
            failed: value.failed,
            cancelled: value.cancelled,
            created_at: value.created_at,
            finished_at: value.finished_at,
            revision: value.revision,
        }
    }
}

/// Result of `submit_job` / `retry_job`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct SubmitResultDto {
    /// The created job, or the already-active job when `deduplicated` is `true`.
    pub job: JobSnapshotDto,
    /// The created (or already-active) batch for `upgrade_all`, otherwise `null`.
    pub batch: Option<BatchSnapshotDto>,
    /// `true` when no new job was created because an equivalent job is already active.
    pub deduplicated: bool,
}

impl From<SubmitResult> for SubmitResultDto {
    fn from(value: SubmitResult) -> Self {
        Self {
            job: value.job.into(),
            batch: value.batch.map(Into::into),
            deduplicated: value.deduplicated,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------

/// Colour theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ThemeDto {
    /// Follow the operating system theme.
    #[default]
    System,
    /// Light theme.
    Light,
    /// Dark theme.
    Dark,
}

impl From<Theme> for ThemeDto {
    fn from(value: Theme) -> Self {
        match value {
            Theme::System => Self::System,
            Theme::Light => Self::Light,
            Theme::Dark => Self::Dark,
        }
    }
}

impl From<ThemeDto> for Theme {
    fn from(value: ThemeDto) -> Self {
        match value {
            ThemeDto::System => Self::System,
            ThemeDto::Light => Self::Light,
            ThemeDto::Dark => Self::Dark,
        }
    }
}

/// UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LanguageDto {
    /// Russian.
    #[default]
    Ru,
    /// English.
    En,
}

impl From<Language> for LanguageDto {
    fn from(value: Language) -> Self {
        match value {
            Language::Ru => Self::Ru,
            Language::En => Self::En,
        }
    }
}

impl From<LanguageDto> for Language {
    fn from(value: LanguageDto) -> Self {
        match value {
            LanguageDto::Ru => Self::Ru,
            LanguageDto::En => Self::En,
        }
    }
}

/// Application log verbosity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LogLevelDto {
    /// Errors only.
    Error,
    /// Warnings and errors.
    Warn,
    /// Normal verbosity.
    #[default]
    Info,
    /// Verbose diagnostics.
    Debug,
    /// Everything.
    Trace,
}

impl From<LogLevel> for LogLevelDto {
    fn from(value: LogLevel) -> Self {
        match value {
            LogLevel::Error => Self::Error,
            LogLevel::Warn => Self::Warn,
            LogLevel::Info => Self::Info,
            LogLevel::Debug => Self::Debug,
            LogLevel::Trace => Self::Trace,
        }
    }
}

impl From<LogLevelDto> for LogLevel {
    fn from(value: LogLevelDto) -> Self {
        match value {
            LogLevelDto::Error => Self::Error,
            LogLevelDto::Warn => Self::Warn,
            LogLevelDto::Info => Self::Info,
            LogLevelDto::Debug => Self::Debug,
            LogLevelDto::Trace => Self::Trace,
        }
    }
}

/// Install-related defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InstallSettingsDto {
    /// Default install scope offered in the install dialog.
    pub default_scope: InstallScopeDto,
    /// Default install mode.
    pub default_mode: InstallModeDto,
    /// Pre-accept package agreements.
    pub accept_package_agreements: bool,
    /// Pre-accept source agreements.
    pub accept_source_agreements: bool,
    /// Refresh sources automatically when needed (reserved).
    pub auto_refresh_sources: bool,
    /// Skip installer dependencies by default.
    pub skip_dependencies: bool,
}

impl From<InstallSettings> for InstallSettingsDto {
    fn from(value: InstallSettings) -> Self {
        Self {
            default_scope: value.default_scope.into(),
            default_mode: value.default_mode.into(),
            accept_package_agreements: value.accept_package_agreements,
            accept_source_agreements: value.accept_source_agreements,
            auto_refresh_sources: value.auto_refresh_sources,
            skip_dependencies: value.skip_dependencies,
        }
    }
}

impl From<InstallSettingsDto> for InstallSettings {
    fn from(value: InstallSettingsDto) -> Self {
        Self {
            default_scope: value.default_scope.into(),
            default_mode: value.default_mode.into(),
            accept_package_agreements: value.accept_package_agreements,
            accept_source_agreements: value.accept_source_agreements,
            auto_refresh_sources: value.auto_refresh_sources,
            skip_dependencies: value.skip_dependencies,
        }
    }
}

/// UI preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UiSettingsDto {
    /// Colour theme.
    pub theme: ThemeDto,
    /// Interface language.
    pub language: LanguageDto,
    /// Hide to the tray on window close instead of exiting (reserved for T5.3).
    pub close_to_tray: bool,
    /// Show desktop notifications for finished jobs (reserved for T5.3).
    pub notifications: bool,
}

impl From<UiSettings> for UiSettingsDto {
    fn from(value: UiSettings) -> Self {
        Self {
            theme: value.theme.into(),
            language: value.language.into(),
            close_to_tray: value.close_to_tray,
            notifications: value.notifications,
        }
    }
}

impl From<UiSettingsDto> for UiSettings {
    fn from(value: UiSettingsDto) -> Self {
        Self {
            theme: value.theme.into(),
            language: value.language.into(),
            close_to_tray: value.close_to_tray,
            notifications: value.notifications,
        }
    }
}

/// Retention policy for job history and job logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HistorySettingsDto {
    /// Delete history entries older than this many days (`1..=3650`).
    pub retention_days: u32,
    /// Keep at most this many history entries (`100..=1_000_000`).
    pub max_entries: u32,
    /// Delete job log files older than this many days (`1..=3650`).
    pub log_retention_days: u32,
}

impl From<HistorySettings> for HistorySettingsDto {
    fn from(value: HistorySettings) -> Self {
        Self {
            retention_days: value.retention_days,
            max_entries: value.max_entries,
            log_retention_days: value.log_retention_days,
        }
    }
}

impl From<HistorySettingsDto> for HistorySettings {
    fn from(value: HistorySettingsDto) -> Self {
        Self {
            retention_days: value.retention_days,
            max_entries: value.max_entries,
            log_retention_days: value.log_retention_days,
        }
    }
}

/// Diagnostics preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AdvancedSettingsDto {
    /// Application log verbosity.
    pub log_level: LogLevelDto,
}

impl From<AdvancedSettings> for AdvancedSettingsDto {
    fn from(value: AdvancedSettings) -> Self {
        Self {
            log_level: value.log_level.into(),
        }
    }
}

impl From<AdvancedSettingsDto> for AdvancedSettings {
    fn from(value: AdvancedSettingsDto) -> Self {
        Self {
            log_level: value.log_level.into(),
        }
    }
}

/// Complete settings document (`settings.json`).
///
/// `update_settings` validates and persists this value; it returns the stored settings and
/// emits `SettingsChanged`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SettingsDto {
    /// Schema version (must be `1`; take it from `get_settings`/`app_snapshot`).
    pub schema_version: u32,
    /// Install defaults.
    pub install: InstallSettingsDto,
    /// UI preferences.
    pub ui: UiSettingsDto,
    /// History and log retention.
    pub history: HistorySettingsDto,
    /// Diagnostics preferences.
    pub advanced: AdvancedSettingsDto,
}

impl From<Settings> for SettingsDto {
    fn from(value: Settings) -> Self {
        Self {
            schema_version: value.schema_version,
            install: value.install.into(),
            ui: value.ui.into(),
            history: value.history.into(),
            advanced: value.advanced.into(),
        }
    }
}

impl From<SettingsDto> for Settings {
    fn from(value: SettingsDto) -> Self {
        Self {
            schema_version: value.schema_version,
            install: value.install.into(),
            ui: value.ui.into(),
            history: value.history.into(),
            advanced: value.advanced.into(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Requests for list_* commands
// ---------------------------------------------------------------------------------------------

/// Request of `list_installed`: optional provider filter, cache bypass and progressive
/// preview limit.
///
/// Missing fields default to `{ provider: null, force: false, limit: null }`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct ListInstalledRequestDto {
    /// Only packages of this provider; `null`/omitted means every registered provider.
    pub provider: Option<String>,
    /// Bypass the query cache.
    pub force: bool,
    /// When set (>= 1), return at most this many raw catalog entries as a progressive
    /// preview without using or updating the query cache; `null`/omitted returns the
    /// full cached list.
    pub limit: Option<u32>,
}

/// Request of `list_upgrades`: optional provider filter and cache bypass.
///
/// Missing fields default to `{ provider: null, force: false }`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct ListUpgradesRequestDto {
    /// Only upgrades of this provider; `null`/omitted means every registered provider.
    pub provider: Option<String>,
    /// Bypass the query cache.
    pub force: bool,
}

// ---------------------------------------------------------------------------------------------
// History
// ---------------------------------------------------------------------------------------------

/// Filter/paging for `list_history` (mirrors `wingui_runtime::HistoryQuery`).
///
/// Every field is optional; missing fields fall back to the defaults shown below. Results are
/// ordered newest first by `(created_at DESC, id DESC)`; `limit` is clamped by the runtime to
/// `1..=500`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct HistoryQueryDto {
    /// Maximum number of items to return (default `50`, allowed `1..=500`).
    pub limit: u32,
    /// Number of newest matching items to skip (default `0`).
    pub offset: u32,
    /// Only jobs of this provider.
    pub provider: Option<String>,
    /// Only jobs in this state.
    pub state: Option<JobStateFilterDto>,
    /// Only jobs of this action.
    pub action: Option<JobActionDto>,
    /// Substring of the title or package id (case-insensitive ASCII).
    pub text: Option<String>,
    /// Only jobs of this batch (UUID string).
    pub batch_id: Option<String>,
}

impl Default for HistoryQueryDto {
    fn default() -> Self {
        Self {
            limit: DEFAULT_HISTORY_LIMIT,
            offset: 0,
            provider: None,
            state: None,
            action: None,
            text: None,
            batch_id: None,
        }
    }
}

impl TryFrom<HistoryQueryDto> for HistoryQuery {
    type Error = ApiError;

    fn try_from(dto: HistoryQueryDto) -> Result<Self, ApiError> {
        let provider = match dto.provider {
            Some(provider) => Some(parse_provider_id(&provider)?),
            None => None,
        };
        let batch_id = match dto.batch_id {
            Some(batch_id) => Some(parse_batch_id(&batch_id)?),
            None => None,
        };
        Ok(Self {
            limit: dto.limit,
            offset: dto.offset,
            provider,
            state: dto.state.map(Into::into),
            action: dto.action.map(Into::into),
            text: dto.text,
            batch_id,
        })
    }
}

/// One page of job history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct HistoryPageDto {
    /// Matching jobs, newest first.
    pub items: Vec<JobSnapshotDto>,
    /// Total number of jobs matching the filters (ignoring limit/offset).
    pub total: u64,
}

impl From<HistoryPage> for HistoryPageDto {
    fn from(value: HistoryPage) -> Self {
        Self {
            items: value.items.into_iter().map(Into::into).collect(),
            total: value.total,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Diagnostics and frontend error reporting
// ---------------------------------------------------------------------------------------------

/// One recent failed/interrupted job summarized for diagnostics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct DiagnosticsFailureDto {
    /// Job id (UUID string).
    pub id: String,
    /// Operation kind.
    pub action: JobActionDto,
    /// Provider that executed (or was asked to execute) the job.
    pub provider: String,
    /// Package the job operates on, when known.
    pub target: Option<PackageRefDto>,
    /// Terminal state (`failed` or `interrupted`).
    pub state: JobStateDto,
    /// Stable machine-readable error code, when present.
    pub error_code: Option<String>,
    /// Human-readable diagnostic message, when present.
    pub error_message: Option<String>,
    /// When the job was submitted (RFC 3339 UTC).
    pub created_at: DateTime<Utc>,
    /// When the job reached its terminal state (RFC 3339 UTC).
    pub finished_at: Option<DateTime<Utc>>,
}

impl From<&JobSnapshot> for DiagnosticsFailureDto {
    fn from(snapshot: &JobSnapshot) -> Self {
        Self {
            id: snapshot.id.to_string(),
            action: snapshot.action.into(),
            provider: snapshot.provider.to_string(),
            target: snapshot.target.clone().map(Into::into),
            state: snapshot.state.clone().into(),
            error_code: snapshot.error.as_ref().map(|error| error.code.clone()),
            error_message: snapshot.error.as_ref().map(|error| error.message.clone()),
            created_at: snapshot.created_at,
            finished_at: snapshot.finished_at,
        }
    }
}

/// Complete diagnostics snapshot returned by `get_diagnostics` and exported to a file by
/// `export_diagnostics`.
///
/// Contains no secrets: application settings carry no credentials, provider entries only
/// expose ids/status/capabilities, recent failures carry provider error codes/messages, and
/// the application log tail is truncated (~16 KiB / 200 lines) and has obvious
/// token/password/secret assignments masked. Collection errors never fail the command; they
/// are listed in `warnings` alongside whatever partial data was gathered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct DiagnosticsDto {
    /// Report generation time (RFC 3339 UTC).
    pub generated_at: String,
    /// Application version (`CARGO_PKG_VERSION` of the desktop binary).
    pub app_version: String,
    /// Operating system description (for example `Windows 11 (build 10.0.26100)`).
    pub os: String,
    /// Active provider mode (`winget`, `fake`, `no-providers`).
    pub runtime_mode: String,
    /// Data directory (`WPH_DATA_DIR` or `%LOCALAPPDATA%\com.winpackagehub.desktop`).
    pub data_dir: String,
    /// Application log directory (`<data_dir>/logs`).
    pub log_dir: String,
    /// Job log directory (`<data_dir>/logs/jobs`).
    pub job_log_dir: String,
    /// Application log files currently present (full paths, newest first).
    pub log_files: Vec<String>,
    /// History database schema version (`PRAGMA user_version`), if readable.
    pub db_schema_version: Option<u32>,
    /// Current application settings (no secrets).
    pub settings: SettingsDto,
    /// Registered providers with cached status and capabilities.
    pub providers: Vec<ProviderSnapshotDto>,
    /// Current elevated helper state.
    pub helper_state: HelperStateDto,
    /// Warning captured when a corrupt settings file was reset at load time.
    pub settings_load_warning: Option<String>,
    /// Number of active jobs at collection time.
    pub active_jobs: usize,
    /// Up to 20 most recent failed/interrupted jobs (newest first).
    pub recent_failures: Vec<DiagnosticsFailureDto>,
    /// Partial collection problems; diagnostic data is still returned when non-empty.
    pub warnings: Vec<String>,
    /// Tail of the newest application log file (~16 KiB / 200 lines, masked).
    pub app_log_tail: String,
    /// Human-readable UTF-8 report (the text copied to clipboard/exported to a file).
    pub text: String,
}

/// Result of `export_diagnostics`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExportDiagnosticsResultDto {
    /// `false` when the user cancelled the native save dialog.
    pub saved: bool,
    /// Path chosen by the user in the native save dialog (only when `saved`).
    pub path: Option<String>,
    /// Number of UTF-8 bytes written to the file (`0` when cancelled).
    pub bytes: usize,
}

/// Payload of `report_frontend_error` (React error boundary / uncaught UI errors).
///
/// Every text field is truncated to 16 KiB on the Rust side before logging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FrontendErrorDto {
    /// Error message.
    pub message: String,
    /// JavaScript stack trace, when available.
    pub stack: Option<String>,
    /// React component stack, when available.
    pub component_stack: Option<String>,
    /// Route/path where the error happened, when available.
    pub route: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Snapshots and events
// ---------------------------------------------------------------------------------------------

/// Cached provider status plus capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProviderSnapshotDto {
    /// Provider id.
    pub id: String,
    /// Last known health status.
    pub status: ProviderStatusDto,
    /// Advertised capabilities.
    pub capabilities: CapabilitiesDto,
}

impl From<ProviderSnapshot> for ProviderSnapshotDto {
    fn from(value: ProviderSnapshot) -> Self {
        Self {
            id: value.id.into(),
            status: value.status.into(),
            capabilities: value.capabilities.into(),
        }
    }
}

/// State of the elevated helper connection (mirrors `wingui_runtime::HelperState`).
///
/// Serialized internally tagged by `state` (`snake_case`):
/// `{"state":"inactive"}`, `{"state":"starting"}`,
/// `{"state":"active","version":"0.1.0","winget_version":"...","pid":1234}`,
/// `{"state":"unavailable","code":"helper_uac_declined","message":"..."}`.
/// Optional `active` fields are omitted when absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HelperStateDto {
    /// No helper connection is open.
    Inactive,
    /// The helper is being launched/connected/handshaken (for example while UAC is shown).
    Starting,
    /// A helper connection is established and handshaken.
    Active {
        /// Helper version reported in `HelloAck.helper_version`.
        version: String,
        /// Winget version reported by the helper, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        winget_version: Option<String>,
        /// Helper process id, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pid: Option<u32>,
    },
    /// The last helper launch/connection/job-level failure; the next elevated job retries.
    Unavailable {
        /// Stable machine-readable code (`helper_uac_declined`, `helper_not_found`,
        /// `helper_version_mismatch`, `helper_lost`, `helper_busy`, ...).
        code: String,
        /// Human-readable diagnostic; never parsed by the UI.
        message: String,
    },
}

impl From<HelperState> for HelperStateDto {
    fn from(value: HelperState) -> Self {
        match value {
            HelperState::Inactive => Self::Inactive,
            HelperState::Starting => Self::Starting,
            HelperState::Active {
                version,
                winget_version,
                pid,
            } => Self::Active {
                version,
                winget_version,
                pid,
            },
            HelperState::Unavailable { code, message } => Self::Unavailable { code, message },
        }
    }
}

/// Consistent snapshot of the whole application state (`app_snapshot`).
///
/// `seq` is the sequence number of the last event included in this snapshot: apply only events
/// with a greater `seq` on top of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AppSnapshotDto {
    /// Last emitted event sequence number (`0` if nothing has been emitted yet).
    pub seq: u64,
    /// Registered providers with cached status and capabilities.
    pub providers: Vec<ProviderSnapshotDto>,
    /// Active jobs in submission order.
    pub active_jobs: Vec<JobSnapshotDto>,
    /// Batches created in this session (including finished ones).
    pub batches: Vec<BatchSnapshotDto>,
    /// Current state of the elevated helper connection.
    pub helper_state: HelperStateDto,
    /// Current settings.
    pub settings: SettingsDto,
}

impl From<AppSnapshot> for AppSnapshotDto {
    fn from(value: AppSnapshot) -> Self {
        Self {
            seq: value.seq,
            providers: value.providers.into_iter().map(Into::into).collect(),
            active_jobs: value.active_jobs.into_iter().map(Into::into).collect(),
            batches: value.batches.into_iter().map(Into::into).collect(),
            helper_state: value.helper_state.into(),
            settings: value.settings.into(),
        }
    }
}

/// Which dataset changed (cache invalidation signal for the UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DataScopeDto {
    /// Installed package list.
    Installed,
    /// Available upgrades list.
    Upgrades,
    /// Configured sources (reserved).
    Sources,
    /// Provider registry/statuses.
    Providers,
    /// Job history.
    History,
}

impl From<DataScope> for DataScopeDto {
    fn from(value: DataScope) -> Self {
        match value {
            DataScope::Installed => Self::Installed,
            DataScope::Upgrades => Self::Upgrades,
            DataScope::Sources => Self::Sources,
            DataScope::Providers => Self::Providers,
            DataScope::History => Self::History,
        }
    }
}

/// Runtime event payload (mirrors `wingui_runtime::AppEvent`).
///
/// Serialized adjacently tagged: `{"type":"job_updated","data":{...}}`; the unit variant is
/// `{"type":"resync_required"}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum AppEventDto {
    /// A job snapshot changed; apply only newer `revision`s.
    ///
    /// Boxed to keep the enum small (the snapshot is by far the largest payload); the JSON
    /// shape is identical to the runtime's `AppEvent::JobUpdated`.
    JobUpdated(Box<JobSnapshotDto>),
    /// A batch snapshot changed; apply only newer `revision`s.
    BatchUpdated(BatchSnapshotDto),
    /// Data behind a cached query changed; re-fetch that scope.
    DataChanged {
        /// Dataset that changed.
        scope: DataScopeDto,
    },
    /// Cached health/status of a provider changed.
    ProviderStatusChanged(ProviderStatusDto),
    /// The elevated helper connection state changed (`inactive`, `starting`, `active`,
    /// `unavailable`).
    HelperStateChanged(HelperStateDto),
    /// Settings were updated and persisted.
    SettingsChanged(SettingsDto),
    /// The event stream lagged; re-synchronize with `app_snapshot()` and invalidate queries.
    ResyncRequired,
}

impl From<AppEvent> for AppEventDto {
    fn from(value: AppEvent) -> Self {
        match value {
            AppEvent::JobUpdated(snapshot) => Self::JobUpdated(Box::new(snapshot.into())),
            AppEvent::BatchUpdated(snapshot) => Self::BatchUpdated(snapshot.into()),
            AppEvent::DataChanged { scope } => Self::DataChanged {
                scope: scope.into(),
            },
            AppEvent::ProviderStatusChanged(status) => Self::ProviderStatusChanged(status.into()),
            AppEvent::HelperStateChanged(state) => Self::HelperStateChanged(state.into()),
            AppEvent::SettingsChanged(settings) => Self::SettingsChanged(settings.into()),
            AppEvent::ResyncRequired => Self::ResyncRequired,
        }
    }
}

/// Sequenced event envelope delivered as the payload of the `app://event` Tauri event.
///
/// `seq` is a single global counter starting at `1`; it never resets while the process lives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, tauri_specta::Event)]
#[tauri_specta(event_name = "app://event")]
pub struct EventEnvelopeDto {
    /// Global monotonically increasing sequence number.
    pub seq: u64,
    /// Event payload.
    pub event: AppEventDto,
}

impl From<EventEnvelope> for EventEnvelopeDto {
    fn from(value: EventEnvelope) -> Self {
        Self {
            seq: value.seq,
            event: value.event.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wingui_core::{AgreementKind, PackageProvider as _, ProviderError};
    use wingui_testkit::FakeProvider;

    fn provider() -> ProviderId {
        ProviderId::new("fake").unwrap()
    }

    fn package_ref() -> PackageRef {
        PackageRef::new(provider(), "Git.Git")
    }

    #[test]
    fn api_error_from_app_error_keeps_code_retryable_and_details() {
        let download: AppError = ProviderError::Download {
            message: "reset".into(),
            url: Some("https://example.invalid/x".into()),
            hresult: None,
        }
        .into();
        let api = ApiError::from(download);
        assert_eq!(api.code, "download_failed");
        assert!(api.retryable);
        assert_eq!(
            api.details.as_ref().unwrap()["download"]["message"],
            "reset"
        );
        assert_eq!(
            api.details.as_ref().unwrap()["download"]["url"],
            "https://example.invalid/x"
        );
        assert!(api.message.contains("reset"));

        let installer = ApiError::from(AppError::Provider(ProviderError::InstallerFailed {
            hresult: Some(0x8007_0002_u32 as i32),
            exit_code: Some(1603),
            message: "msi failed".into(),
        }));
        assert_eq!(installer.code, "installer_failed");
        assert!(!installer.retryable);
        let details = installer.details.expect("installer details");
        assert_eq!(details["installer_failed"]["hresult"], -2147024894_i64);
        assert_eq!(details["installer_failed"]["exit_code"], 1603);
        assert_eq!(details["installer_failed"]["message"], "msi failed");

        let elevation = ApiError::from(AppError::Provider(ProviderError::RequiresElevation {
            package: Some(package_ref()),
        }));
        assert_eq!(elevation.code, "requires_elevation");
        assert!(!elevation.retryable);
        assert_eq!(
            elevation.details.as_ref().unwrap()["requires_elevation"]["package"]["id"],
            "Git.Git"
        );

        let not_found = ApiError::from(AppError::JobNotFound(JobId::new_v7()));
        assert_eq!(not_found.code, "job_not_found");
        assert!(!not_found.retryable);
        assert!(not_found.details.is_none());
        assert!(not_found.message.starts_with("job not found:"));

        let conflict = ApiError::from(AppError::Conflict("already active".into()));
        assert_eq!(conflict.code, "conflict");
        assert!(!conflict.retryable);
        assert!(conflict.details.is_none());

        let shutdown = ApiError::from(AppError::Shutdown);
        assert_eq!(shutdown.code, "shutdown");
        assert!(!shutdown.retryable);

        let provider_missing = ApiError::from(AppError::ProviderNotFound(
            ProviderId::new("winget").unwrap(),
        ));
        assert_eq!(provider_missing.code, "provider_not_found");

        let no_upgrades = ApiError::from(AppError::NoUpgrades(provider()));
        assert_eq!(no_upgrades.code, "no_upgrades");

        let retryable = ApiError::from(AppError::NotRetryable("not failed".into()));
        assert_eq!(retryable.code, "not_retryable");

        let unsupported = ApiError::from(AppError::Unsupported("nope".into()));
        assert_eq!(unsupported.code, "unsupported");

        let invalid = ApiError::from(AppError::InvalidRequest("bad".into()));
        assert_eq!(invalid.code, "invalid_request");

        let storage = ApiError::from(AppError::Storage("disk".into()));
        assert_eq!(storage.code, "storage_error");
    }

    #[test]
    fn api_error_serde_round_trip() {
        let error = ApiError::from(AppError::Provider(ProviderError::AgreementsRequired {
            kind: AgreementKind::Package,
            package: Some(package_ref()),
            source_id: None,
        }));
        let json = serde_json::to_value(&error).unwrap();
        assert_eq!(json["code"], "agreements_required");
        assert_eq!(json["retryable"], false);
        assert_eq!(json["details"]["agreements_required"]["kind"], "package");
        let back: ApiError = serde_json::from_value(json).unwrap();
        assert_eq!(back, error);
    }

    #[test]
    fn id_helpers_reject_garbage_with_invalid_request() {
        assert_eq!(parse_provider_id("fake").unwrap().as_str(), "fake");
        let bad_provider = parse_provider_id("bad provider!").unwrap_err();
        assert_eq!(bad_provider.code, "invalid_request");

        let job = JobId::new_v7();
        assert_eq!(parse_job_id(&job.to_string()).unwrap(), job);
        let bad_job = parse_job_id("not-a-uuid").unwrap_err();
        assert_eq!(bad_job.code, "invalid_request");

        let batch = BatchId::new_v7();
        assert_eq!(parse_batch_id(&batch.to_string()).unwrap(), batch);
        let bad_batch = parse_batch_id("nope").unwrap_err();
        assert_eq!(bad_batch.code, "invalid_request");
    }

    #[test]
    fn package_ref_dto_json_matches_core_and_validates() {
        let package = package_ref();
        let dto = PackageRefDto::from(package.clone());
        assert_eq!(
            serde_json::to_value(&dto).unwrap(),
            serde_json::to_value(&package).unwrap()
        );
        assert_eq!(PackageRef::try_from(dto).unwrap(), package);

        let invalid = PackageRefDto {
            provider: "fake".into(),
            id: "bad\nid".into(),
            source: None,
        };
        let error = PackageRef::try_from(invalid).unwrap_err();
        assert_eq!(error.code, "invalid_request");

        // ARP-style ids (inner spaces, backslashes, braces, non-ASCII) pass DTO validation.
        let arp_dto = PackageRefDto {
            provider: "winget".into(),
            id: r"ARP\Machine\X64\Приложение 2_is1".into(),
            source: None,
        };
        let arp = PackageRef::try_from(arp_dto.clone()).expect("ARP id must be valid");
        assert_eq!(PackageRefDto::from(arp), arp_dto);

        // The source and provider keep strict ASCII rules.
        let bad_source = PackageRefDto {
            provider: "winget".into(),
            id: r"ARP\Machine\X64\App Name_is1".into(),
            source: Some("bad source".into()),
        };
        assert_eq!(
            PackageRef::try_from(bad_source).unwrap_err().code,
            "invalid_request"
        );
        let bad_provider = PackageRefDto {
            provider: "bad provider".into(),
            id: "Git.Git".into(),
            source: None,
        };
        assert_eq!(
            PackageRef::try_from(bad_provider).unwrap_err().code,
            "invalid_request"
        );
    }

    #[test]
    fn submit_request_dto_json_matches_runtime() {
        let requests = vec![
            SubmitRequest::Install(InstallRequest {
                package: package_ref(),
                version: Some(Version::new("2.47.1")),
                scope: InstallScope::Machine,
                mode: wingui_core::InstallMode::Silent,
                install_location: None,
                accept_package_agreements: true,
                skip_dependencies: false,
            }),
            SubmitRequest::Uninstall(UninstallRequest::new(package_ref())),
            SubmitRequest::Upgrade(UpgradeRequest::new(package_ref())),
            SubmitRequest::UpgradeAll {
                provider: provider(),
                targets: None,
            },
            SubmitRequest::UpgradeAll {
                provider: provider(),
                targets: Some(vec![package_ref()]),
            },
        ];
        for request in requests {
            let dto = SubmitRequestDto::from(request.clone());
            let runtime_json = serde_json::to_value(&request).unwrap();
            let dto_json = serde_json::to_value(&dto).unwrap();
            assert_eq!(dto_json, runtime_json, "wire shape drifted for {request:?}");
            // The DTO JSON is accepted by the DTO and converts back to the same runtime value.
            let parsed: SubmitRequestDto = serde_json::from_value(dto_json).unwrap();
            assert_eq!(parsed, dto);
            assert_eq!(SubmitRequest::try_from(parsed).unwrap(), request);
        }

        // `targets` may be omitted in JSON (serde default).
        let minimal: SubmitRequestDto = serde_json::from_value(
            serde_json::json!({"action": "upgrade_all", "provider": "fake"}),
        )
        .unwrap();
        assert_eq!(
            minimal,
            SubmitRequestDto::UpgradeAll {
                provider: "fake".into(),
                targets: None
            }
        );
    }

    #[test]
    fn submit_request_dto_rejects_invalid_payloads() {
        let bad_provider = SubmitRequestDto::UpgradeAll {
            provider: "no good".into(),
            targets: None,
        };
        assert_eq!(
            SubmitRequest::try_from(bad_provider).unwrap_err().code,
            "invalid_request"
        );

        let bad_package = SubmitRequestDto::Install(InstallRequestDto {
            package: PackageRefDto {
                provider: "fake".into(),
                id: String::new(),
                source: None,
            },
            version: None,
            scope: InstallScopeDto::Any,
            mode: InstallModeDto::Default,
            install_location: None,
            accept_package_agreements: false,
            skip_dependencies: false,
        });
        assert_eq!(
            SubmitRequest::try_from(bad_package).unwrap_err().code,
            "invalid_request"
        );

        let bad_version = SubmitRequestDto::Upgrade(UpgradeRequestDto {
            package: PackageRefDto::from(package_ref()),
            version: Some("x".repeat(wingui_core::MAX_VERSION_LEN + 1)),
            scope: InstallScopeDto::Any,
            mode: InstallModeDto::Default,
            accept_package_agreements: false,
            skip_dependencies: false,
        });
        assert_eq!(
            SubmitRequest::try_from(bad_version).unwrap_err().code,
            "invalid_request"
        );
    }

    #[test]
    fn source_info_dto_matches_core_wire_shape() {
        let source = SourceInfo {
            id: "winget".into(),
            name: "winget".into(),
            kind: "Microsoft.PreIndexed.Package".into(),
            argument: Some("https://cdn.winget.microsoft.com/cache".into()),
            explicit: true,
        };
        let dto = SourceInfoDto::from(source.clone());
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["id"], "winget");
        assert_eq!(json["name"], "winget");
        assert_eq!(json["type"], "Microsoft.PreIndexed.Package");
        assert!(json.get("kind").is_none());
        assert_eq!(json["argument"], "https://cdn.winget.microsoft.com/cache");
        assert_eq!(json["explicit"], true);
        assert_eq!(serde_json::to_value(&source).unwrap(), json);
        let parsed: SourceInfoDto = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(parsed, dto);
    }

    #[test]
    fn search_request_dto_validates_query() {
        let ok: SearchQuery = SearchQueryDto {
            text: "git".into(),
            sources: Some(vec!["winget".into()]),
            limit: 20,
            exact_id: false,
        }
        .try_into()
        .unwrap();
        assert_eq!(ok.text, "git");
        assert_eq!(ok.limit, 20);
        let dto = SearchQueryDto::from(ok);
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["text"], "git");
        assert_eq!(json["sources"][0], "winget");

        let empty_text: Result<SearchQuery, _> = SearchQueryDto {
            text: "   ".into(),
            sources: None,
            limit: 20,
            exact_id: false,
        }
        .try_into();
        assert_eq!(empty_text.unwrap_err().code, "invalid_request");

        let bad_limit: Result<SearchQuery, _> = SearchQueryDto {
            text: "git".into(),
            sources: None,
            limit: 0,
            exact_id: false,
        }
        .try_into();
        assert_eq!(bad_limit.unwrap_err().code, "invalid_request");
    }

    #[test]
    fn settings_dto_round_trip_matches_runtime_json() {
        let mut settings = Settings::default();
        settings.ui.theme = Theme::Dark;
        settings.ui.language = Language::En;
        settings.install.default_scope = InstallScope::Machine;
        settings.install.default_mode = InstallMode::Silent;
        settings.install.accept_package_agreements = true;
        settings.history.retention_days = 30;
        settings.advanced.log_level = LogLevel::Debug;

        let dto = SettingsDto::from(settings.clone());
        assert_eq!(
            serde_json::to_value(&dto).unwrap(),
            serde_json::to_value(&settings).unwrap()
        );
        let back: Settings = dto.clone().into();
        assert_eq!(back, settings);
        let parsed: SettingsDto =
            serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
        assert_eq!(parsed, dto);
    }

    #[test]
    fn history_query_dto_defaults_and_conversion() {
        let empty: HistoryQueryDto = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(empty, HistoryQueryDto::default());
        let query: HistoryQuery = empty.try_into().unwrap();
        assert_eq!(query, HistoryQuery::default());

        let batch = BatchId::new_v7();
        let dto = HistoryQueryDto {
            limit: 10,
            offset: 5,
            provider: Some("fake".into()),
            state: Some(JobStateFilterDto::Failed),
            action: Some(JobActionDto::Install),
            text: Some("Git".into()),
            batch_id: Some(batch.to_string()),
        };
        let query: HistoryQuery = dto.try_into().unwrap();
        assert_eq!(query.limit, 10);
        assert_eq!(query.offset, 5);
        assert_eq!(query.provider, Some(provider()));
        assert_eq!(query.state, Some(JobStateFilter::Failed));
        assert_eq!(query.action, Some(JobAction::Install));
        assert_eq!(query.text.as_deref(), Some("Git"));
        assert_eq!(query.batch_id, Some(batch));

        let bad = HistoryQueryDto {
            provider: Some("bad provider".into()),
            ..HistoryQueryDto::default()
        };
        assert_eq!(
            HistoryQuery::try_from(bad).unwrap_err().code,
            "invalid_request"
        );
        let bad_batch = HistoryQueryDto {
            batch_id: Some("nope".into()),
            ..HistoryQueryDto::default()
        };
        assert_eq!(
            HistoryQuery::try_from(bad_batch).unwrap_err().code,
            "invalid_request"
        );
    }

    #[tokio::test]
    async fn event_envelope_dto_json_matches_runtime_and_keeps_revisions() {
        let fake = FakeProvider::demo();
        let envelope = EventEnvelope {
            seq: 7,
            event: AppEvent::JobUpdated(JobSnapshot {
                id: JobId::new_v7(),
                batch_id: None,
                provider: provider(),
                action: JobAction::Install,
                target: Some(package_ref()),
                title: "Install Git.Git".into(),
                state: JobState::Failed,
                progress: JobProgress::default(),
                execution: ExecutionLane::Local,
                revision: 3,
                created_at: Utc::now(),
                started_at: None,
                finished_at: None,
                error: Some(JobError::from_provider(&ProviderError::InstallerFailed {
                    hresult: Some(1),
                    exit_code: Some(2),
                    message: "boom".into(),
                })),
                outcome: None,
            }),
        };
        let dto = EventEnvelopeDto::from(envelope.clone());
        let dto_json = serde_json::to_value(&dto).unwrap();
        let runtime_json = serde_json::to_value(&envelope).unwrap();
        assert_eq!(dto_json, runtime_json);
        assert_eq!(dto_json["seq"], 7);
        assert_eq!(dto_json["event"]["type"], "job_updated");
        assert_eq!(dto_json["event"]["data"]["state"], "failed");
        assert_eq!(dto_json["event"]["data"]["revision"], 3);
        assert_eq!(
            dto_json["event"]["data"]["error"]["details"]["installer_failed"]["exit_code"],
            2
        );
        let back: EventEnvelopeDto = serde_json::from_value(dto_json).unwrap();
        assert_eq!(back, dto);

        // Unit variant shape is preserved.
        let resync = EventEnvelopeDto::from(EventEnvelope {
            seq: 8,
            event: AppEvent::ResyncRequired,
        });
        assert_eq!(
            serde_json::to_value(&resync).unwrap(),
            serde_json::json!({"seq": 8, "event": {"type": "resync_required"}})
        );

        // Interrupted state keeps the runtime's externally-tagged shape.
        let interrupted = EventEnvelopeDto::from(EventEnvelope {
            seq: 9,
            event: AppEvent::JobUpdated(JobSnapshot {
                id: JobId::new_v7(),
                batch_id: Some(BatchId::new_v7()),
                provider: provider(),
                action: JobAction::Upgrade,
                target: Some(package_ref()),
                title: "Upgrade Git.Git".into(),
                state: JobState::Interrupted {
                    reason: wingui_runtime::InterruptReason::AppExit,
                },
                progress: JobProgress::default(),
                execution: ExecutionLane::Local,
                revision: 4,
                created_at: Utc::now(),
                started_at: None,
                finished_at: None,
                error: Some(JobError::interrupted(
                    wingui_runtime::InterruptReason::AppExit,
                )),
                outcome: None,
            }),
        });
        let json = serde_json::to_value(&interrupted).unwrap();
        assert_eq!(
            json["event"]["data"]["state"],
            serde_json::json!({"interrupted": {"reason": "app_exit"}})
        );

        // DataChanged / SettingsChanged / ProviderStatusChanged shapes.
        let data_changed = EventEnvelopeDto::from(EventEnvelope {
            seq: 10,
            event: AppEvent::DataChanged {
                scope: DataScope::Installed,
            },
        });
        assert_eq!(
            serde_json::to_value(&data_changed).unwrap()["event"],
            serde_json::json!({"type": "data_changed", "data": {"scope": "installed"}})
        );
        let settings_changed = EventEnvelopeDto::from(EventEnvelope {
            seq: 11,
            event: AppEvent::SettingsChanged(Settings::default()),
        });
        let json = serde_json::to_value(&settings_changed).unwrap();
        assert_eq!(
            json["event"],
            serde_json::to_value(AppEvent::SettingsChanged(Settings::default())).unwrap()
        );
        let provider_changed = EventEnvelopeDto::from(EventEnvelope {
            seq: 12,
            event: AppEvent::ProviderStatusChanged(ProviderStatus::Checking),
        });
        assert_eq!(
            serde_json::to_value(&provider_changed).unwrap()["event"],
            serde_json::json!({"type": "provider_status_changed", "data": {"state": "checking"}})
        );
        let helper_changed = EventEnvelopeDto::from(EventEnvelope {
            seq: 13,
            event: AppEvent::HelperStateChanged(HelperState::Active {
                version: "0.1.0".into(),
                winget_version: Some("1.9.25200".into()),
                pid: Some(4242),
            }),
        });
        let helper_json = serde_json::to_value(&helper_changed).unwrap();
        assert_eq!(
            helper_json["event"],
            serde_json::json!({
                "type": "helper_state_changed",
                "data": {
                    "state": "active",
                    "version": "0.1.0",
                    "winget_version": "1.9.25200",
                    "pid": 4242
                }
            })
        );
        assert_eq!(
            helper_json,
            serde_json::to_value(EventEnvelope {
                seq: 13,
                event: AppEvent::HelperStateChanged(HelperState::Active {
                    version: "0.1.0".into(),
                    winget_version: Some("1.9.25200".into()),
                    pid: Some(4242),
                }),
            })
            .unwrap()
        );
        let back: EventEnvelopeDto = serde_json::from_value(helper_json).unwrap();
        assert_eq!(back, helper_changed);
        let _ = &fake;
    }

    #[test]
    fn helper_state_dto_json_matches_runtime() {
        let states = [
            HelperState::Inactive,
            HelperState::Starting,
            HelperState::Active {
                version: "0.1.0".into(),
                winget_version: Some("1.9.25200".into()),
                pid: Some(4242),
            },
            HelperState::Active {
                version: "0.1.0".into(),
                winget_version: None,
                pid: None,
            },
            HelperState::Unavailable {
                code: "helper_uac_declined".into(),
                message: "declined".into(),
            },
        ];
        for state in states {
            let dto = HelperStateDto::from(state.clone());
            let runtime_json = serde_json::to_value(&state).unwrap();
            let dto_json = serde_json::to_value(&dto).unwrap();
            assert_eq!(dto_json, runtime_json, "state {state:?}");
            let back: HelperStateDto = serde_json::from_value(dto_json).unwrap();
            assert_eq!(back, dto);
        }
        assert_eq!(
            serde_json::to_value(HelperStateDto::Inactive).unwrap(),
            serde_json::json!({"state": "inactive"})
        );
        assert_eq!(
            serde_json::to_value(HelperStateDto::Starting).unwrap(),
            serde_json::json!({"state": "starting"})
        );
    }

    #[tokio::test]
    async fn provider_status_dto_json_matches_core() {
        let fake = FakeProvider::demo();
        let ready = fake.status().await;
        let dto = ProviderStatusDto::from(ready.clone());
        assert_eq!(
            serde_json::to_value(&dto).unwrap(),
            serde_json::to_value(&ready).unwrap()
        );
        let ready_info = match &ready {
            ProviderStatus::Ready(info) => info.clone(),
            other => panic!("demo provider must be ready, got {other:?}"),
        };
        let dto_info = ProviderInfoDto::from(ready_info);
        assert_eq!(dto_info.id, "fake");
        assert_eq!(
            serde_json::to_value(ProviderStatusDto::Checking).unwrap(),
            serde_json::json!({"state": "checking"})
        );
        let degraded = ProviderStatus::Degraded {
            reason: "slow".into(),
            details: Some("timeout".into()),
        };
        assert_eq!(
            serde_json::to_value(ProviderStatusDto::from(degraded.clone())).unwrap(),
            serde_json::to_value(&degraded).unwrap()
        );
        let unavailable = ProviderStatus::Unavailable {
            reason: "missing".into(),
            details: None,
        };
        assert_eq!(
            serde_json::to_value(ProviderStatusDto::from(unavailable.clone())).unwrap(),
            serde_json::to_value(&unavailable).unwrap()
        );
    }

    #[test]
    fn op_outcome_and_progress_conversions() {
        let outcome = OpOutcome::installed(Version::new("2.47.1"))
            .with_reboot_required(true)
            .with_message("done");
        let dto = OpOutcomeDto::from(outcome);
        assert_eq!(dto.installed_version.as_deref(), Some("2.47.1"));
        assert!(dto.reboot_required);
        assert!(!dto.already_satisfied);
        assert_eq!(dto.message.as_deref(), Some("done"));

        let progress = JobProgress {
            phase: Some(Phase::Downloading),
            fraction: Some(0.5),
            bytes: Some(500),
            total: Some(1000),
            message: Some("halfway".into()),
            updated_at: Utc::now(),
        };
        let dto = JobProgressDto::from(progress.clone());
        assert_eq!(dto.phase, Some(PhaseDto::Downloading));
        assert_eq!(dto.bytes, Some(500));
        assert_eq!(dto.updated_at, progress.updated_at);
    }
}
