//! Pure mapping between winget COM DTOs and the `wingui-core` domain contract.
//!
//! Everything here is deterministic and IO-free so it can be unit-tested without a COM
//! server. The only subtle rules:
//!
//! * `PackageRef::source` is the winget **source display name** (`PackageHit::source_name`
//!   / `InstalledHit::source_name` / `UpgradeHit::source_name`, for example `winget` or
//!   `msstore`), not the internal catalog id (`Microsoft.Winget.Source_8wekyb3d8bbwe`).
//!   `WingetClient::install`/`uninstall`/`upgrade` resolve sources by id **or** display
//!   name case-insensitively, and `source_name` is what search/details hits return.
//! * Missing installed versions become [`Version::new("Unknown")`] because
//!   `wingui_core::InstalledPackage::installed_version` is not optional; missing upgrade
//!   target versions cause the entry to be skipped (with a warning).
//! * `InstallScopeInfo::Unknown` is returned for installed packages and upgrades: the COM
//!   read DTOs do not expose the installed scope without extra per-package calls.
//! * Source fields that have no place in `wingui_core::SourceInfo` (`origin`, `trusted`,
//!   `priority`, `is_composite`, agreements) are dropped here; `kind`/`argument`/`explicit`
//!   are kept.

use std::collections::HashSet;
use std::path::PathBuf;

use wingui_core::{
    AgreementKind, InstallMode, InstallRequest, InstallScope, InstallScopeInfo, InstalledPackage,
    JobId, OpOutcome, PackageDetails, PackageRef, PackageSummary, Phase, ProgressEvent,
    ProviderError, ProviderId, ProviderInfo, ProviderStatus, SearchResult, SourceInfo,
    UninstallRequest, UpgradeCandidate, UpgradeRequest, Version, MAX_SOURCE_LEN,
};

use crate::dto::{
    InstalledHit, ListResult, PackageDetailsHit, PackageHit, SourceInfo as WingetSourceInfo,
    UpgradeHit,
};
use crate::error::WingetError;
use crate::mutation::{
    MutationMode, MutationOptions, MutationOutcome, MutationPhase, MutationProgress, MutationScope,
    MutationStatus, UninstallOptions,
};

/// Human-readable provider name used in [`ProviderInfo::name`].
pub(crate) const PROVIDER_DISPLAY_NAME: &str = "Windows Package Manager";

/// Installed/upgrade version placeholder when winget reports no version.
pub(crate) const UNKNOWN_VERSION: &str = "Unknown";

/// `HRESULT` returned when the WinMD is missing next to the executable
/// (`0x80073D54`, "no proxy server registration found").
pub(crate) const HRESULT_WINMD_MISSING: i32 = 0x8007_3D54u32 as i32;
/// `REGDB_E_CLASSNOTREG`: the winget out-of-proc COM class is not registered
/// (Desktop App Installer is not installed).
pub(crate) const HRESULT_CLASS_NOT_REGISTERED: i32 = 0x8004_0154u32 as i32;
/// `E_ACCESSDENIED`: the operation needs administrator rights (elevation).
pub(crate) const HRESULT_ACCESS_DENIED: i32 = 0x8007_0005u32 as i32;
/// `APPINSTALLER_CLI_ERROR_INVALID_CL_ARGUMENTS` (`0x8A150002`): the CLI rejected its
/// arguments.
pub(crate) const CLI_EXIT_INVALID_ARGUMENTS: u32 = 0x8A15_0002;
/// winget CLI exit code observed for `winget pin add/remove --id <unknown>` on winget
/// 1.30.320 (`0x8A150014`, no matching installed package/application found).
pub(crate) const CLI_EXIT_NO_APPLICATIONS_FOUND: u32 = 0x8A15_0014;

/// Status reason: WinMD is missing next to the executable.
pub(crate) const REASON_WINMD_MISSING: &str = "winmd_missing";
/// Status reason: Desktop App Installer (winget) / its COM server is not available.
pub(crate) const REASON_APP_INSTALLER_MISSING: &str = "app_installer_missing";
/// Status reason: the COM worker thread could not be started or has stopped.
pub(crate) const REASON_WORKER_UNAVAILABLE: &str = "worker_unavailable";
/// Status reason: COM activation failed for another reason (see details for HRESULT).
pub(crate) const REASON_COM_ACTIVATION_FAILED: &str = "com_activation_failed";
/// Status reason: no source is usable by default (all explicit or agreements pending).
pub(crate) const REASON_NO_USABLE_SOURCES: &str = "no_usable_sources";
/// Status reason: winget version is empty or could not be queried.
pub(crate) const REASON_VERSION_UNAVAILABLE: &str = "version_unavailable";
/// Status reason: configured sources could not be listed.
pub(crate) const REASON_SOURCES_UNAVAILABLE: &str = "sources_unavailable";

/// `ConnectResultStatus::SourceAgreementsNotAccepted`.
const CONNECT_STATUS_AGREEMENTS_NOT_ACCEPTED: i32 = 2;
/// `FindPackagesResultStatus::BlockedByPolicy`.
const FIND_STATUS_BLOCKED_BY_POLICY: i32 = 1;
/// `FindPackagesResultStatus::AuthenticationError`.
const FIND_STATUS_AUTHENTICATION_ERROR: i32 = 5;
/// `FindPackagesResultStatus::AccessDenied`.
const FIND_STATUS_ACCESS_DENIED: i32 = 6;

fn non_empty(value: impl Into<String>) -> Option<String> {
    let value = value.into();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

/// Returns `source_name` only when it is a valid `wingui_core::PackageRef` source id.
fn sanitize_source(source_name: Option<&str>) -> Option<String> {
    let name = source_name?;
    if name.is_empty() || name.chars().count() > MAX_SOURCE_LEN {
        return None;
    }
    let valid = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if valid {
        Some(name.to_owned())
    } else {
        None
    }
}

fn dedupe_non_empty(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        if !value.is_empty() && seen.insert(value.clone()) {
            out.push(value);
        }
    }
    out
}

/// Builds a core `PackageRef` with the provider id and a validated source display name.
pub(crate) fn map_package_ref(
    provider: &ProviderId,
    id: &str,
    source_name: Option<&str>,
) -> PackageRef {
    PackageRef {
        provider: provider.clone(),
        id: id.to_owned(),
        source: sanitize_source(source_name),
    }
}

/// Maps a winget source description to the core model.
///
/// `origin`, `trusted`, `priority`, `is_composite` and agreements have no field in
/// `wingui_core::SourceInfo` and are dropped; an empty `argument` becomes `None`.
pub(crate) fn map_source(source: WingetSourceInfo) -> SourceInfo {
    SourceInfo {
        id: source.id,
        name: source.name,
        kind: source.kind,
        argument: non_empty(source.argument),
        explicit: source.explicit,
    }
}

/// Maps a search hit to a [`PackageSummary`].
///
/// `summary` and `icon_url` are `None`: the search DTO does not carry them and fetching
/// manifest metadata for every hit would be too expensive.
pub(crate) fn map_search_hit(provider: &ProviderId, hit: PackageHit) -> PackageSummary {
    let package = map_package_ref(provider, &hit.id, Some(&hit.source_name));
    let name = if hit.name.is_empty() {
        hit.id.clone()
    } else {
        hit.name
    };
    PackageSummary {
        package,
        name,
        publisher: non_empty(hit.publisher.unwrap_or_default()),
        latest_version: hit.version.and_then(non_empty).map(Version::new),
        summary: None,
        icon_url: None,
    }
}

/// Maps a winget search result to a core [`SearchResult`].
///
/// Hits with an empty package id are dropped defensively.
pub(crate) fn map_search_result(
    provider: &ProviderId,
    result: ListResult<PackageHit>,
) -> SearchResult {
    let hits = result
        .items
        .into_iter()
        .filter(|hit| {
            if hit.id.trim().is_empty() {
                tracing::warn!(name = %hit.name, "skipping winget search hit with empty id");
                false
            } else {
                true
            }
        })
        .map(|hit| map_search_hit(provider, hit))
        .collect();
    SearchResult {
        hits,
        truncated: result.limit_exceeded,
    }
}

/// Maps one installed hit; `None` when the hit has no usable package id.
pub(crate) fn map_installed_hit(
    provider: &ProviderId,
    hit: InstalledHit,
) -> Option<InstalledPackage> {
    if hit.id.trim().is_empty() {
        tracing::warn!(name = %hit.name, "skipping winget installed entry with empty id");
        return None;
    }
    let package = map_package_ref(provider, &hit.id, hit.source_name.as_deref());
    let name = if hit.name.is_empty() {
        hit.id.clone()
    } else {
        hit.name
    };
    let installed_version = hit
        .installed_version
        .and_then(non_empty)
        .unwrap_or_else(|| UNKNOWN_VERSION.to_owned());
    Some(InstalledPackage {
        package,
        name,
        publisher: hit.publisher.and_then(non_empty),
        installed_version: Version::new(installed_version),
        scope: InstallScopeInfo::Unknown,
    })
}

/// Maps installed hits that winget associates with a configured source.
///
/// winget's installed catalog also returns arbitrary Add/Remove Programs (ARP) registry
/// entries (for example `ARP\Machine\X64\Steam App 2050650`, `Waves Ultimate_is1`, audio
/// plug-ins) and uncorrelated MSIX records. They have no `source` and are not winget
/// packages (winget cannot update them and uninstalling them via winget is unreliable), so
/// they are hidden from the Installed view.
pub(crate) fn map_installed_hits(
    provider: &ProviderId,
    hits: Vec<InstalledHit>,
) -> Vec<InstalledPackage> {
    hits.into_iter()
        .filter(|hit| {
            let correlated = hit
                .source_name
                .as_deref()
                .map(str::trim)
                .is_some_and(|name| !name.is_empty());
            if !correlated {
                tracing::debug!(
                    id = %hit.id,
                    name = %hit.name,
                    "skipping installed entry not associated with a winget source (ARP/MSIX)"
                );
            }
            correlated
        })
        .filter_map(|hit| map_installed_hit(provider, hit))
        .collect()
}

/// Maps one upgrade hit; `None` when the id or the available version is missing.
pub(crate) fn map_upgrade_hit(provider: &ProviderId, hit: UpgradeHit) -> Option<UpgradeCandidate> {
    if hit.id.trim().is_empty() {
        tracing::warn!(name = %hit.name, "skipping winget upgrade with empty id");
        return None;
    }
    let Some(available_version) = hit.available_version.and_then(non_empty) else {
        tracing::warn!(
            id = %hit.id,
            "skipping winget upgrade without an available version"
        );
        return None;
    };
    let package = map_package_ref(provider, &hit.id, Some(&hit.source_name));
    let name = if hit.name.is_empty() {
        hit.id.clone()
    } else {
        hit.name
    };
    let installed_version = hit
        .installed_version
        .and_then(non_empty)
        .unwrap_or_else(|| UNKNOWN_VERSION.to_owned());
    Some(UpgradeCandidate {
        package,
        name,
        publisher: hit.publisher.and_then(non_empty),
        installed_version: Version::new(installed_version),
        available_version: Version::new(available_version),
        scope: InstallScopeInfo::Unknown,
    })
}

/// Maps all upgrade hits, skipping entries without id or available version.
pub(crate) fn map_upgrade_hits(
    provider: &ProviderId,
    hits: Vec<UpgradeHit>,
) -> Vec<UpgradeCandidate> {
    hits.into_iter()
        .filter_map(|hit| map_upgrade_hit(provider, hit))
        .collect()
}

/// Maps a details hit to [`PackageDetails`].
///
/// The returned `package.source` is the canonical source display name reported by winget
/// (falling back to `input_source` when the hit has none). Versions are deduplicated in
/// provider order; when the list is empty it falls back to `latest_version`. `icon_url`
/// is kept only when it is an `https://` URL.
pub(crate) fn map_details(
    provider: &ProviderId,
    input_source: Option<&str>,
    hit: PackageDetailsHit,
) -> PackageDetails {
    let source_for_ref = if hit.source_name.is_empty() {
        input_source
    } else {
        Some(hit.source_name.as_str())
    };
    let package = map_package_ref(provider, &hit.id, source_for_ref);
    let latest_version = hit.latest_version.and_then(non_empty).map(Version::new);
    let mut versions: Vec<Version> = Vec::new();
    let mut seen = HashSet::new();
    for version in hit.versions {
        if !version.is_empty() && seen.insert(version.clone()) {
            versions.push(Version::new(version));
        }
    }
    if versions.is_empty() {
        if let Some(latest) = &latest_version {
            versions.push(latest.clone());
        }
    }
    let icon_url = hit
        .icon_url
        .and_then(non_empty)
        .filter(|url| url.starts_with("https://"));
    PackageDetails {
        package,
        name: if hit.name.is_empty() {
            hit.id.clone()
        } else {
            hit.name
        },
        publisher: hit.publisher.and_then(non_empty),
        description: hit.description.and_then(non_empty),
        homepage: hit.homepage.and_then(non_empty),
        license: hit.license.and_then(non_empty),
        license_url: hit.license_url.and_then(non_empty),
        latest_version,
        versions,
        installer_types: dedupe_non_empty(hit.installer_types),
        tags: dedupe_non_empty(hit.tags),
        icon_url,
    }
}

fn describe_unusable_sources(sources: &[WingetSourceInfo]) -> String {
    if sources.is_empty() {
        return "no winget sources are configured".to_owned();
    }
    let parts: Vec<String> = sources
        .iter()
        .map(|source| {
            let pending_agreements = !source.agreements.is_empty() && !source.agreements_accepted;
            format!(
                "{} ({}): explicit={}, agreements_pending={}",
                source.name, source.id, source.explicit, pending_agreements
            )
        })
        .collect();
    format!(
        "no winget source is usable for default operations: {}",
        parts.join("; ")
    )
}

/// Computes [`ProviderStatus`] from the raw results of the health check.
///
/// * `sources` failed to load → `Unavailable { reason: "sources_unavailable" }`.
/// * no source is default-usable (`!explicit` and agreements accepted/absent) →
///   `Degraded { reason: "no_usable_sources" }`.
/// * `version` failed or is empty → `Degraded { reason: "version_unavailable" }`.
/// * otherwise → `Ready(ProviderInfo { name: "Windows Package Manager", .. })`.
pub(crate) fn evaluate_status(
    id: &ProviderId,
    version: Result<String, WingetError>,
    sources: Result<Vec<WingetSourceInfo>, WingetError>,
    cli_available: bool,
) -> ProviderStatus {
    let sources = match sources {
        Ok(sources) => sources,
        Err(err) => {
            return ProviderStatus::Unavailable {
                reason: REASON_SOURCES_UNAVAILABLE.to_owned(),
                details: Some(format!("failed to list winget sources: {err}")),
            };
        }
    };
    if !sources.iter().any(WingetSourceInfo::is_default_usable) {
        return ProviderStatus::Degraded {
            reason: REASON_NO_USABLE_SOURCES.to_owned(),
            details: Some(describe_unusable_sources(&sources)),
        };
    }
    let version = match version {
        Ok(version) if !version.trim().is_empty() => version,
        Ok(_) => {
            return ProviderStatus::Degraded {
                reason: REASON_VERSION_UNAVAILABLE.to_owned(),
                details: Some("winget reported an empty version string".to_owned()),
            };
        }
        Err(err) => {
            return ProviderStatus::Degraded {
                reason: REASON_VERSION_UNAVAILABLE.to_owned(),
                details: Some(format!("failed to query winget version: {err}")),
            };
        }
    };
    ProviderStatus::Ready(ProviderInfo {
        id: id.clone(),
        name: PROVIDER_DISPLAY_NAME.to_owned(),
        version: Some(version),
        cli_available: Some(cli_available),
    })
}

/// Maps a failure to create/activate the COM client to an `Unavailable` status.
///
/// Reason codes: `winmd_missing` (`0x80073D54`), `app_installer_missing`
/// (`REGDB_E_CLASSNOTREG`/`0x80040154`), `worker_unavailable`, otherwise
/// `com_activation_failed`; `details` always contains the underlying error/HRESULT.
pub(crate) fn status_from_init_error(err: &WingetError) -> ProviderStatus {
    match err {
        WingetError::Com { code, .. } if *code == HRESULT_WINMD_MISSING => {
            ProviderStatus::Unavailable {
                reason: REASON_WINMD_MISSING.to_owned(),
                details: Some(format!(
                    "{err}. Microsoft.Management.Deployment.winmd must be deployed next to \
                     the executable so COM can marshal the winget interfaces."
                )),
            }
        }
        WingetError::Com { code, .. } if *code == HRESULT_CLASS_NOT_REGISTERED => {
            ProviderStatus::Unavailable {
                reason: REASON_APP_INSTALLER_MISSING.to_owned(),
                details: Some(format!(
                    "{err}. Desktop App Installer (winget) is not installed or its \
                     out-of-proc COM server is not registered."
                )),
            }
        }
        WingetError::WorkerUnavailable(_) => ProviderStatus::Unavailable {
            reason: REASON_WORKER_UNAVAILABLE.to_owned(),
            details: Some(format!(
                "{err}. The winget COM worker thread could not be started or has stopped."
            )),
        },
        other => ProviderStatus::Unavailable {
            reason: REASON_COM_ACTIVATION_FAILED.to_owned(),
            details: Some(other.to_string()),
        },
    }
}

fn format_find_packages_failure(
    status: i32,
    status_name: &str,
    extended_code: Option<i32>,
) -> String {
    let mut text = format!("{status_name} (status {status}");
    if let Some(code) = extended_code {
        text.push_str(&format!(", extended error 0x{:08X}", code as u32));
    }
    text.push(')');
    text
}

/// Maps a [`WingetError`] to a [`ProviderError`].
///
/// * `Com` with `0x80073D54` → `Unavailable { reason: "winmd_missing" }`;
///   `0x80040154` → `Unavailable { reason: "app_installer_missing" }`;
///   `0x80070005` (`E_ACCESSDENIED`) → `RequiresElevation`; other COM failures
///   → `Unavailable { reason: "com_error" }` (details include operation and HRESULT).
/// * `CatalogConnect` with `SourceAgreementsNotAccepted` → `AgreementsRequired`
///   (`AgreementKind::Source`); other connect failures → `Unavailable`.
/// * `FindPackages`: `BlockedByPolicy` → `BlockedByPolicy`; `AccessDenied` /
///   `AuthenticationError` → `Unavailable`; other non-`Ok` statuses → `Protocol`.
/// * `InvalidArgument` → `InvalidRequest`.
/// * `NoUsableSources` → `Unavailable { reason: "no_usable_sources" }`.
/// * `SourceNotFound` → `NotFound` when a package context is supplied (for example
///   `details` for a package pinned to an unknown source), otherwise `InvalidRequest`
///   (for example a search restricted to an unknown source).
/// * `PackageNotFound` / `PackageNotInstalled` / `VersionNotFound` → `NotFound`
///   (the version is not carried by `ProviderError::NotFound`).
/// * `LogPath` (mutations only) → `Protocol`.
/// * `WorkerUnavailable` → `Unavailable { reason: "worker_unavailable" }`.
/// * CLI failures: `CliNotFound`/`CliSpawn` → `Unavailable` with `winget_cli_*` reasons;
///   `CliCancelled` → `Cancelled`; `CliTimeout` → `Timeout { operation: "winget_cli" }`
///   (pin/export callers use [`map_cli_error`] to report the real operation name);
///   `CliFailed` → `Protocol` with the exit code and captured output.
pub(crate) fn map_winget_error(
    error: WingetError,
    provider: &ProviderId,
    package: Option<&PackageRef>,
) -> ProviderError {
    match error {
        WingetError::Com {
            operation,
            code,
            message,
        } => {
            if code == HRESULT_ACCESS_DENIED {
                return ProviderError::RequiresElevation {
                    package: package.cloned(),
                };
            }
            let raw = format!(
                "COM call `{operation}` failed with HRESULT 0x{:08X}: {message}",
                code as u32
            );
            match code {
                HRESULT_WINMD_MISSING => ProviderError::Unavailable {
                    reason: REASON_WINMD_MISSING.to_owned(),
                    details: Some(format!(
                        "{raw}. Microsoft.Management.Deployment.winmd must be deployed next \
                         to the executable so COM can marshal the winget interfaces."
                    )),
                },
                HRESULT_CLASS_NOT_REGISTERED => ProviderError::Unavailable {
                    reason: REASON_APP_INSTALLER_MISSING.to_owned(),
                    details: Some(format!(
                        "{raw}. Desktop App Installer (winget) is not installed or its \
                         out-of-proc COM server is not registered."
                    )),
                },
                _ => ProviderError::Unavailable {
                    reason: "com_error".to_owned(),
                    details: Some(raw),
                },
            }
        }
        WingetError::CatalogConnect {
            status,
            status_name,
            extended_code,
        } => {
            if status == CONNECT_STATUS_AGREEMENTS_NOT_ACCEPTED {
                ProviderError::AgreementsRequired {
                    kind: AgreementKind::Source,
                    package: None,
                    source_id: package.and_then(|pkg| pkg.source.clone()),
                }
            } else {
                ProviderError::Unavailable {
                    reason: "catalog_connect_failed".to_owned(),
                    details: Some(format!(
                        "winget catalog connection failed: {}",
                        format_find_packages_failure(status, status_name, extended_code)
                    )),
                }
            }
        }
        WingetError::FindPackages {
            status,
            status_name,
            extended_code,
        } => {
            let text = format_find_packages_failure(status, status_name, extended_code);
            match status {
                FIND_STATUS_BLOCKED_BY_POLICY => ProviderError::BlockedByPolicy {
                    details: Some(format!("winget FindPackages blocked by policy: {text}")),
                },
                FIND_STATUS_AUTHENTICATION_ERROR => ProviderError::Unavailable {
                    reason: "authentication_failed".to_owned(),
                    details: Some(format!("winget FindPackages failed: {text}")),
                },
                FIND_STATUS_ACCESS_DENIED => ProviderError::Unavailable {
                    reason: "access_denied".to_owned(),
                    details: Some(format!("winget FindPackages failed: {text}")),
                },
                _ => ProviderError::Protocol {
                    message: format!("winget FindPackages failed: {status_name} (status {status})"),
                    details: Some(text),
                },
            }
        }
        WingetError::InvalidArgument(message) => ProviderError::InvalidRequest(message.to_owned()),
        WingetError::SearchSuperseded => ProviderError::Cancelled,
        WingetError::NoUsableSources => ProviderError::Unavailable {
            reason: REASON_NO_USABLE_SOURCES.to_owned(),
            details: None,
        },
        WingetError::SourceNotFound(source) => match package {
            Some(pkg) => ProviderError::NotFound {
                package: pkg.clone(),
            },
            None => ProviderError::InvalidRequest(format!("unknown winget source `{source}`")),
        },
        WingetError::PackageNotFound {
            id,
            requested_source,
        } => {
            let pkg = package.cloned().unwrap_or_else(|| PackageRef {
                provider: provider.clone(),
                id,
                source: requested_source
                    .as_deref()
                    .and_then(|s| sanitize_source(Some(s))),
            });
            ProviderError::NotFound { package: pkg }
        }
        WingetError::PackageNotInstalled { id } => {
            let pkg = package.cloned().unwrap_or_else(|| PackageRef {
                provider: provider.clone(),
                id,
                source: None,
            });
            ProviderError::NotFound { package: pkg }
        }
        WingetError::VersionNotFound { id, .. } => {
            let pkg = package.cloned().unwrap_or_else(|| PackageRef {
                provider: provider.clone(),
                id,
                source: None,
            });
            ProviderError::NotFound { package: pkg }
        }
        WingetError::LogPath { path, reason } => ProviderError::Protocol {
            message: format!("failed to prepare winget log path `{path}`"),
            details: Some(reason),
        },
        WingetError::WorkerUnavailable(message) => ProviderError::Unavailable {
            reason: REASON_WORKER_UNAVAILABLE.to_owned(),
            details: Some(message),
        },
        WingetError::CliNotFound => ProviderError::Unavailable {
            reason: "winget_cli_not_found".to_owned(),
            details: Some(
                "winget.exe was not found on PATH or in %LOCALAPPDATA%\\Microsoft\\WindowsApps"
                    .to_owned(),
            ),
        },
        WingetError::CliSpawn { program, message } => ProviderError::Unavailable {
            reason: "winget_cli_spawn_failed".to_owned(),
            details: Some(format!("failed to run `{program}`: {message}")),
        },
        WingetError::CliTimeout { .. } => ProviderError::Timeout {
            operation: "winget_cli",
        },
        WingetError::CliCancelled => ProviderError::Cancelled,
        WingetError::CliFailed {
            exit_code,
            stdout,
            stderr,
        } => ProviderError::Protocol {
            message: format!(
                "winget CLI failed with exit code {}",
                format_exit_code(exit_code)
            ),
            details: Some(cli_output_text(&stdout, &stderr)),
        },
    }
}

/// Formats a process exit code as a winget HRESULT-style hex value plus the signed
/// decimal value Rust reports (`0x8A150014 (-1978335212)`).
pub(crate) fn format_exit_code(exit_code: Option<i32>) -> String {
    match exit_code {
        Some(code) => format!("0x{:08X} ({code})", code as u32),
        None => "unknown".to_owned(),
    }
}

/// Maximum number of characters of CLI output kept in a [`ProviderError`] detail.
const CLI_ERROR_OUTPUT_MAX_CHARS: usize = 4000;

/// Combines captured CLI stdout/stderr into a single diagnostic string, truncated to a
/// bounded size (`details` should stay presentable in the UI).
pub(crate) fn cli_output_text(stdout: &str, stderr: &str) -> String {
    let mut parts = Vec::new();
    let out = stdout.trim();
    if !out.is_empty() {
        parts.push(format!("stdout:\n{out}"));
    }
    let err = stderr.trim();
    if !err.is_empty() {
        parts.push(format!("stderr:\n{err}"));
    }
    let combined = if parts.is_empty() {
        "no output".to_owned()
    } else {
        parts.join("\n")
    };
    truncate_chars(&combined, CLI_ERROR_OUTPUT_MAX_CHARS)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut truncated: String = text.chars().take(max_chars).collect();
    truncated.push_str("\n... [truncated]");
    truncated
}

/// Maps a CLI [`WingetError`] to a [`ProviderError`] with the real operation name in
/// `ProviderError::Timeout`.
///
/// `CliFailed` is normally classified by the caller ([`map_pin_cli_failure`] /
/// [`map_export_cli_failure`]); this function provides a generic `Protocol` mapping for it.
pub(crate) fn map_cli_error(
    error: WingetError,
    provider: &ProviderId,
    operation: &'static str,
    package: Option<&PackageRef>,
) -> ProviderError {
    match error {
        WingetError::CliTimeout { .. } => ProviderError::Timeout { operation },
        WingetError::CliFailed {
            exit_code,
            stdout,
            stderr,
        } => ProviderError::Protocol {
            message: format!(
                "winget {operation} failed with exit code {}",
                format_exit_code(exit_code)
            ),
            details: Some(cli_output_text(&stdout, &stderr)),
        },
        other => map_winget_error(other, provider, package),
    }
}

/// Classifies a non-zero `winget pin add/remove` exit code.
///
/// * `0x80070005` (`E_ACCESSDENIED`) → [`ProviderError::RequiresElevation`];
/// * `0x8A150014` (no matching installed package, observed for `pin add/remove --id` on
///   1.30.320) → [`ProviderError::NotFound`];
/// * `0x8A150002` (invalid CLI arguments) → [`ProviderError::InvalidRequest`];
/// * anything else → [`ProviderError::Protocol`] with the exit code and CLI output.
pub(crate) fn map_pin_cli_failure(
    exit_code: Option<i32>,
    stdout: &str,
    stderr: &str,
    package: &PackageRef,
    action: &str,
) -> ProviderError {
    let code = exit_code.map(|code| code as u32);
    let output = cli_output_text(stdout, stderr);
    match code {
        Some(code) if code == HRESULT_ACCESS_DENIED as u32 => ProviderError::RequiresElevation {
            package: Some(package.clone()),
        },
        Some(code) if code == CLI_EXIT_NO_APPLICATIONS_FOUND => ProviderError::NotFound {
            package: package.clone(),
        },
        Some(code) if code == CLI_EXIT_INVALID_ARGUMENTS => ProviderError::InvalidRequest(format!(
            "winget {action} rejected the arguments: {output}"
        )),
        _ => ProviderError::Protocol {
            message: format!(
                "winget {action} failed with exit code {}",
                format_exit_code(exit_code)
            ),
            details: Some(output),
        },
    }
}

/// Classifies a non-zero `winget export` exit code.
///
/// Partial-export warnings on winget 1.30.320 still exit with code 0; a non-zero exit code
/// is treated as a failure with the captured output in `details` (mapped to `Protocol`),
/// except `E_ACCESSDENIED` which maps to `RequiresElevation`.
pub(crate) fn map_export_cli_failure(
    exit_code: Option<i32>,
    stdout: &str,
    stderr: &str,
) -> ProviderError {
    let code = exit_code.map(|code| code as u32);
    let output = cli_output_text(stdout, stderr);
    match code {
        Some(code) if code == HRESULT_ACCESS_DENIED as u32 => {
            ProviderError::RequiresElevation { package: None }
        }
        _ => ProviderError::Protocol {
            message: format!(
                "winget export failed with exit code {}",
                format_exit_code(exit_code)
            ),
            details: Some(output),
        },
    }
}

/// Correlation JSON passed to COM (`CorrelationData`) for a provider job.
pub(crate) fn correlation_data_for_job(job_id: &JobId) -> String {
    serde_json::json!({ "job_id": job_id.to_string() }).to_string()
}

/// Maps core [`InstallScope`] to the winget mutation scope.
pub(crate) const fn map_install_scope(scope: InstallScope) -> MutationScope {
    match scope {
        InstallScope::Any => MutationScope::Any,
        InstallScope::User => MutationScope::User,
        InstallScope::Machine => MutationScope::Machine,
    }
}

/// Maps core [`InstallMode`] to the winget mutation mode.
pub(crate) const fn map_install_mode(mode: InstallMode) -> MutationMode {
    match mode {
        InstallMode::Default => MutationMode::Default,
        InstallMode::Silent => MutationMode::Silent,
        InstallMode::Interactive => MutationMode::Interactive,
    }
}

/// Maps an [`InstallRequest`] to winget [`MutationOptions`].
///
/// `log_path` and `correlation_data` are supplied by the provider (`%TEMP%` log file and
/// `{"job_id": ...}`); the request itself carries neither.
pub(crate) fn install_options_from_request(
    request: &InstallRequest,
    log_path: Option<PathBuf>,
    correlation_data: Option<String>,
) -> MutationOptions {
    MutationOptions {
        version: request
            .version
            .as_ref()
            .map(|version| version.as_str().to_owned()),
        scope: map_install_scope(request.scope),
        mode: map_install_mode(request.mode),
        install_location: request.install_location.clone(),
        accept_package_agreements: request.accept_package_agreements,
        skip_dependencies: request.skip_dependencies,
        log_path,
        correlation_data,
    }
}

/// Maps an [`UpgradeRequest`] to winget [`MutationOptions`] (`install_location` is always
/// `None`: the request has no install location field).
pub(crate) fn upgrade_options_from_request(
    request: &UpgradeRequest,
    log_path: Option<PathBuf>,
    correlation_data: Option<String>,
) -> MutationOptions {
    MutationOptions {
        version: request
            .version
            .as_ref()
            .map(|version| version.as_str().to_owned()),
        scope: map_install_scope(request.scope),
        mode: map_install_mode(request.mode),
        install_location: None,
        accept_package_agreements: request.accept_package_agreements,
        skip_dependencies: request.skip_dependencies,
        log_path,
        correlation_data,
    }
}

/// Maps an [`UninstallRequest`] to winget [`UninstallOptions`].
pub(crate) fn uninstall_options_from_request(
    request: &UninstallRequest,
    log_path: Option<PathBuf>,
    correlation_data: Option<String>,
) -> UninstallOptions {
    UninstallOptions {
        scope: map_install_scope(request.scope),
        mode: map_install_mode(request.mode),
        log_path,
        correlation_data,
    }
}

/// Mutable dedupe state for [`map_mutation_progress`]; keep one instance per operation.
#[derive(Debug, Default)]
pub(crate) struct ProgressMapState {
    last_phase: Option<Phase>,
    last_unknown_state: Option<i32>,
}

/// Maps one winget progress snapshot to zero, one or two core [`ProgressEvent`]s.
///
/// * `Queued` → `Phase::Preparing`;
/// * `Downloading` → `Phase::Downloading` + `Download { bytes, total, fraction }`;
/// * `Installing`/`Uninstalling` → `Phase::Installing` + `Install { fraction }`;
/// * `PostInstall`/`PostUninstall` → `Phase::Finalizing` + `Install { fraction }`;
/// * `Finished` → nothing (terminal state; the final result is reported via `OpOutcome`);
/// * `Unknown(raw)` → one `Message` per distinct raw value (never treated as a phase).
///
/// A `Phase` event is emitted only when the mapped phase changes. Fractions are clamped to
/// `0.0..=1.0`; non-finite values become `None` (download falls back to `bytes / total`).
pub(crate) fn map_mutation_progress(
    progress: &MutationProgress,
    state: &mut ProgressMapState,
) -> Vec<ProgressEvent> {
    let mut events = Vec::new();
    let (phase, metric) = match progress.phase {
        MutationPhase::Queued => (Some(Phase::Preparing), None),
        MutationPhase::Downloading => {
            let total = (progress.bytes_required > 0).then_some(progress.bytes_required);
            let fraction = normalize_fraction(progress.download_fraction).or_else(|| {
                total.map(|total| {
                    (progress.bytes_downloaded as f64 / total as f64).clamp(0.0, 1.0) as f32
                })
            });
            (
                Some(Phase::Downloading),
                Some(ProgressEvent::Download {
                    bytes: progress.bytes_downloaded,
                    total,
                    fraction,
                }),
            )
        }
        MutationPhase::Installing | MutationPhase::Uninstalling => (
            Some(Phase::Installing),
            Some(ProgressEvent::install(normalize_fraction(
                progress.install_fraction,
            ))),
        ),
        MutationPhase::PostInstall | MutationPhase::PostUninstall => (
            Some(Phase::Finalizing),
            Some(ProgressEvent::install(normalize_fraction(
                progress.install_fraction,
            ))),
        ),
        MutationPhase::Finished => return events,
        MutationPhase::Unknown(raw) => {
            if state.last_unknown_state != Some(raw) {
                state.last_unknown_state = Some(raw);
                events.push(ProgressEvent::message(format!(
                    "winget progress state {raw}"
                )));
            }
            return events;
        }
    };
    if let Some(phase) = phase {
        if state.last_phase != Some(phase) {
            state.last_phase = Some(phase);
            events.push(ProgressEvent::Phase(phase));
        }
    }
    if let Some(metric) = metric {
        events.push(metric);
    }
    events
}

fn normalize_fraction(value: f64) -> Option<f32> {
    if value.is_finite() {
        Some(value.clamp(0.0, 1.0) as f32)
    } else {
        None
    }
}

/// Lowercase label for logging core phases.
pub(crate) const fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Preparing => "preparing",
        Phase::Downloading => "downloading",
        Phase::Installing => "installing",
        Phase::Finalizing => "finalizing",
    }
}

/// Maps a winget [`MutationOutcome`] to a core [`OpOutcome`] or [`ProviderError`].
///
/// * `Success` → `OpOutcome` with `installed_version` (when non-empty) and
///   `reboot_required`; `already_satisfied` stays `false` (winget `Success` does not tell
///   us whether anything changed).
/// * `Cancelled` → [`ProviderError::Cancelled`].
/// * any other status with `extended_error_code == 0x80070005` (`E_ACCESSDENIED`) →
///   [`ProviderError::RequiresElevation`] (elevation wins over the generic status).
/// * `BlockedByPolicy` → `BlockedByPolicy`;
/// * `DownloadError` → `Download` (`hresult` = extended error);
/// * `InstallError`/`UninstallError` → `InstallerFailed` (`hresult` = non-zero extended
///   error, `exit_code` = non-zero installer error);
/// * `NoApplicableInstallers` → `NoApplicableInstaller`;
/// * `NoApplicableUpgrade` → `NoApplicableUpgrade`;
/// * `PackageAgreementsNotAccepted` → `AgreementsRequired { kind: Package }`;
/// * `CatalogError`/`InternalError` → `Unavailable` with reason `catalog_error` /
///   `winget_internal_error`;
/// * `ManifestError` → `Protocol`; `InvalidOptions` → `InvalidRequest`;
/// * `Unknown(raw)` → `Protocol` mentioning the raw value.
///
/// Every non-success mapping carries a message with the status name and the extended /
/// installer codes in hex and decimal (see [`failure_message`]).
pub(crate) fn map_mutation_outcome(
    outcome: MutationOutcome,
    package: &PackageRef,
) -> Result<OpOutcome, ProviderError> {
    if outcome.status == MutationStatus::Success {
        let mut result = OpOutcome::success().with_reboot_required(outcome.reboot_required);
        if let Some(version) = outcome
            .installed_version
            .filter(|version| !version.is_empty())
        {
            result = result.with_installed_version(Version::new(version));
        }
        return Ok(result);
    }
    if outcome.status == MutationStatus::Cancelled {
        return Err(ProviderError::Cancelled);
    }
    let text = failure_message(&outcome);
    if outcome.extended_error_code == Some(HRESULT_ACCESS_DENIED) {
        return Err(ProviderError::RequiresElevation {
            package: Some(package.clone()),
        });
    }
    let error = match outcome.status {
        MutationStatus::BlockedByPolicy => ProviderError::BlockedByPolicy {
            details: Some(text),
        },
        MutationStatus::CatalogError => ProviderError::Unavailable {
            reason: "catalog_error".to_owned(),
            details: Some(text),
        },
        MutationStatus::InternalError => ProviderError::Unavailable {
            reason: "winget_internal_error".to_owned(),
            details: Some(text),
        },
        MutationStatus::InvalidOptions => ProviderError::InvalidRequest(text),
        MutationStatus::DownloadError => ProviderError::Download {
            message: text,
            url: None,
            hresult: outcome.extended_error_code.filter(|code| *code != 0),
        },
        MutationStatus::InstallError | MutationStatus::UninstallError => {
            ProviderError::InstallerFailed {
                hresult: outcome.extended_error_code.filter(|code| *code != 0),
                exit_code: outcome.installer_error_code.filter(|code| *code != 0),
                message: text,
            }
        }
        MutationStatus::ManifestError => ProviderError::Protocol {
            message: "winget failed to process the package manifest (ManifestError)".to_owned(),
            details: Some(text),
        },
        MutationStatus::NoApplicableInstallers => ProviderError::NoApplicableInstaller {
            package: package.clone(),
            details: Some(text),
        },
        MutationStatus::NoApplicableUpgrade => ProviderError::NoApplicableUpgrade {
            package: package.clone(),
            details: Some(text),
        },
        MutationStatus::PackageAgreementsNotAccepted => ProviderError::AgreementsRequired {
            kind: AgreementKind::Package,
            package: Some(package.clone()),
            source_id: None,
        },
        MutationStatus::Unknown(raw) => ProviderError::Protocol {
            message: format!("winget returned unrecognized mutation status {raw}"),
            details: Some(text),
        },
        // `Success` and `Cancelled` are handled above; this arm keeps the match total
        // without panicking if the order of checks ever changes.
        MutationStatus::Success | MutationStatus::Cancelled => ProviderError::Protocol {
            message: format!("unexpected winget mutation status {}", outcome.status),
            details: Some(text),
        },
    };
    Err(error)
}

/// Human-readable failure text with the status name and extended/installer codes.
///
/// Prefers `outcome.message` when it was produced by the client (it already starts with
/// the status name and contains both codes in hex/decimal); otherwise builds the text from
/// the structured fields and appends any free-form message.
fn failure_message(outcome: &MutationOutcome) -> String {
    if let Some(message) = outcome
        .message
        .as_deref()
        .map(str::trim)
        .filter(|message| !message.is_empty())
    {
        if message.starts_with(outcome.status.as_str()) {
            return message.to_owned();
        }
    }
    let mut parts = vec![outcome.status.to_string()];
    if let Some(code) = outcome.extended_error_code {
        parts.push(format!("extended error 0x{:08X}", code as u32));
    }
    if let Some(code) = outcome.installer_error_code.filter(|code| *code != 0) {
        parts.push(format!("installer error code {code} (0x{code:08X})"));
    }
    if let Some(message) = outcome
        .message
        .as_deref()
        .map(str::trim)
        .filter(|message| !message.is_empty())
    {
        parts.push(message.to_owned());
    }
    parts.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{SourceAgreement, SourceOrigin};

    fn provider() -> ProviderId {
        ProviderId::new("winget").unwrap()
    }

    fn source(
        id: &str,
        name: &str,
        explicit: bool,
        agreements: usize,
        accepted: bool,
    ) -> WingetSourceInfo {
        WingetSourceInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            kind: "Microsoft.PreIndexed.Package".to_owned(),
            argument: "https://example.invalid/cache".to_owned(),
            origin: SourceOrigin::Predefined,
            trusted: true,
            explicit,
            priority: 10,
            is_composite: false,
            agreements: (0..agreements)
                .map(|_| SourceAgreement {
                    label: "Terms".to_owned(),
                    text: "text".to_owned(),
                    url: "https://example.invalid/terms".to_owned(),
                })
                .collect(),
            agreements_accepted: accepted,
        }
    }

    fn package_hit() -> PackageHit {
        PackageHit {
            id: "Git.Git".to_owned(),
            name: "Git".to_owned(),
            source_id: "Microsoft.Winget.Source_8wekyb3d8bbwe".to_owned(),
            source_name: "winget".to_owned(),
            version: Some("2.56.1.2".to_owned()),
            publisher: Some("The Git Development Community".to_owned()),
            installed_version: None,
            update_available: false,
        }
    }

    fn installed_hit() -> InstalledHit {
        InstalledHit {
            id: "Git.Git".to_owned(),
            name: "Git".to_owned(),
            installed_version: Some("2.56.1.2".to_owned()),
            available_version: Some("2.56.1.2".to_owned()),
            publisher: Some("The Git Development Community".to_owned()),
            source_id: Some("Microsoft.Winget.Source_8wekyb3d8bbwe".to_owned()),
            source_name: Some("winget".to_owned()),
            update_available: false,
        }
    }

    fn upgrade_hit() -> UpgradeHit {
        UpgradeHit {
            id: "GitHub.cli".to_owned(),
            name: "GitHub CLI".to_owned(),
            installed_version: Some("2.102.0".to_owned()),
            available_version: Some("2.108.0".to_owned()),
            publisher: Some("GitHub, Inc.".to_owned()),
            source_id: "Microsoft.Winget.Source_8wekyb3d8bbwe".to_owned(),
            source_name: "winget".to_owned(),
        }
    }

    fn details_hit() -> PackageDetailsHit {
        PackageDetailsHit {
            id: "Git.Git".to_owned(),
            name: "Git".to_owned(),
            source_id: "Microsoft.Winget.Source_8wekyb3d8bbwe".to_owned(),
            source_name: "winget".to_owned(),
            publisher: Some("The Git Development Community".to_owned()),
            description: Some("Distributed version control system".to_owned()),
            homepage: Some("https://git-scm.com".to_owned()),
            license: Some("GPL-2.0".to_owned()),
            license_url: Some("https://git-scm.com/about/free-and-open-source".to_owned()),
            latest_version: Some("2.56.1.2".to_owned()),
            versions: vec![
                "2.56.1.2".to_owned(),
                "2.55.0".to_owned(),
                "2.56.1.2".to_owned(),
                String::new(),
            ],
            installer_types: vec!["exe".to_owned(), "exe".to_owned(), String::new()],
            tags: vec!["vcs".to_owned(), "git".to_owned(), "vcs".to_owned()],
            icon_url: Some("https://example.invalid/git.png".to_owned()),
        }
    }

    fn com_error(code: u32) -> WingetError {
        WingetError::Com {
            operation: "CoCreateInstance(PackageManager)",
            code: code as i32,
            message: "test failure".to_owned(),
        }
    }

    #[test]
    fn search_hit_maps_to_summary_with_source_name() {
        let summary = map_search_hit(&provider(), package_hit());
        assert_eq!(summary.package.provider, provider());
        assert_eq!(summary.package.id, "Git.Git");
        assert_eq!(summary.package.source.as_deref(), Some("winget"));
        assert_eq!(summary.name, "Git");
        assert_eq!(
            summary.publisher.as_deref(),
            Some("The Git Development Community")
        );
        assert_eq!(summary.latest_version, Some(Version::new("2.56.1.2")));
        assert_eq!(summary.summary, None);
        assert_eq!(summary.icon_url, None);
        summary.package.validate().unwrap();
    }

    #[test]
    fn search_hit_edge_cases() {
        let mut hit = package_hit();
        hit.name = String::new();
        hit.version = Some(String::new());
        hit.publisher = None;
        hit.source_name = "bad source!".to_owned();
        let summary = map_search_hit(&provider(), hit);
        assert_eq!(summary.name, "Git.Git");
        assert_eq!(summary.latest_version, None);
        assert_eq!(summary.publisher, None);
        assert_eq!(summary.package.source, None);
        summary.package.validate().unwrap();

        let mut msstore = package_hit();
        msstore.source_name = "msstore".to_owned();
        assert_eq!(
            map_search_hit(&provider(), msstore)
                .package
                .source
                .as_deref(),
            Some("msstore")
        );
    }

    #[test]
    fn search_result_maps_truncated_and_skips_empty_ids() {
        let mut empty = package_hit();
        empty.id = "  ".to_owned();
        let result = map_search_result(
            &provider(),
            ListResult {
                items: vec![package_hit(), empty],
                limit_exceeded: true,
            },
        );
        assert_eq!(result.hits.len(), 1);
        assert!(result.truncated);
        assert_eq!(result.hits[0].package.id, "Git.Git");

        let result = map_search_result(
            &provider(),
            ListResult {
                items: Vec::new(),
                limit_exceeded: false,
            },
        );
        assert!(result.hits.is_empty());
        assert!(!result.truncated);
    }

    #[test]
    fn installed_hit_maps_version_source_and_scope() {
        let installed = map_installed_hit(&provider(), installed_hit()).unwrap();
        assert_eq!(installed.package.provider, provider());
        assert_eq!(installed.package.id, "Git.Git");
        assert_eq!(installed.package.source.as_deref(), Some("winget"));
        assert_eq!(installed.name, "Git");
        assert_eq!(
            installed.publisher.as_deref(),
            Some("The Git Development Community")
        );
        assert_eq!(installed.installed_version, Version::new("2.56.1.2"));
        assert_eq!(installed.scope, InstallScopeInfo::Unknown);
    }

    #[test]
    fn installed_hit_unknown_version_and_missing_source() {
        let mut hit = installed_hit();
        hit.installed_version = None;
        hit.source_name = None;
        hit.publisher = None;
        let installed = map_installed_hit(&provider(), hit).unwrap();
        assert_eq!(installed.installed_version, Version::new("Unknown"));
        assert_eq!(installed.package.source, None);
        assert_eq!(installed.publisher, None);

        let mut empty_version = installed_hit();
        empty_version.installed_version = Some(String::new());
        assert_eq!(
            map_installed_hit(&provider(), empty_version)
                .unwrap()
                .installed_version,
            Version::new("Unknown")
        );
    }

    #[test]
    fn installed_hit_without_id_is_skipped() {
        let mut hit = installed_hit();
        hit.id = String::new();
        assert!(map_installed_hit(&provider(), hit).is_none());
        let hits = map_installed_hits(
            &provider(),
            vec![installed_hit(), {
                let mut empty = installed_hit();
                empty.id = " ".to_owned();
                empty
            }],
        );
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn installed_uncorrelated_arp_and_msix_entries_are_filtered_out() {
        // Uncorrelated ARP records (Steam games, Waves plug-ins, ...) and MSIX records
        // have no source and must not appear in the Installed list; source-correlated
        // packages stay.
        let normal = installed_hit();
        let normal_id = normal.id.clone();
        assert!(normal.source_name.is_some());
        let mut arp = installed_hit();
        arp.id = "ARP\\Machine\\X64\\Steam App 2050650".to_owned();
        arp.source_name = None;
        arp.source_id = None;
        let mut msix = installed_hit();
        msix.id = "MSIX\\Microsoft.AV1VideoExtension_1.3.20.0_x64__8wekyb3d8bbwe".to_owned();
        msix.source_name = None;
        msix.source_id = None;

        let installed = map_installed_hits(&provider(), vec![arp, normal, msix]);
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].package.id, normal_id);
        assert_eq!(installed[0].package.source.as_deref(), Some("winget"));
    }

    #[test]
    fn upgrade_hit_maps_versions() {
        let upgrade = map_upgrade_hit(&provider(), upgrade_hit()).unwrap();
        assert_eq!(upgrade.package.id, "GitHub.cli");
        assert_eq!(upgrade.package.source.as_deref(), Some("winget"));
        assert_eq!(upgrade.name, "GitHub CLI");
        assert_eq!(upgrade.publisher.as_deref(), Some("GitHub, Inc."));
        assert_eq!(upgrade.installed_version, Version::new("2.102.0"));
        assert_eq!(upgrade.available_version, Version::new("2.108.0"));
        assert_eq!(upgrade.scope, InstallScopeInfo::Unknown);
    }

    #[test]
    fn upgrade_hit_missing_available_version_is_skipped() {
        let mut hit = upgrade_hit();
        hit.available_version = None;
        assert!(map_upgrade_hit(&provider(), hit).is_none());

        let mut empty = upgrade_hit();
        empty.available_version = Some(String::new());
        assert!(map_upgrade_hit(&provider(), empty).is_none());

        let mut unknown_installed = upgrade_hit();
        unknown_installed.installed_version = None;
        let upgrade = map_upgrade_hit(&provider(), unknown_installed).unwrap();
        assert_eq!(upgrade.installed_version, Version::new("Unknown"));

        let hits = map_upgrade_hits(
            &provider(),
            vec![upgrade_hit(), {
                let mut bad = upgrade_hit();
                bad.available_version = None;
                bad
            }],
        );
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn details_hit_maps_metadata_and_dedupes() {
        let details = map_details(&provider(), Some("winget"), details_hit());
        assert_eq!(details.package.provider, provider());
        assert_eq!(details.package.id, "Git.Git");
        assert_eq!(details.package.source.as_deref(), Some("winget"));
        assert_eq!(details.name, "Git");
        assert_eq!(
            details.publisher.as_deref(),
            Some("The Git Development Community")
        );
        assert_eq!(
            details.description.as_deref(),
            Some("Distributed version control system")
        );
        assert_eq!(details.homepage.as_deref(), Some("https://git-scm.com"));
        assert_eq!(details.license.as_deref(), Some("GPL-2.0"));
        assert_eq!(
            details.license_url.as_deref(),
            Some("https://git-scm.com/about/free-and-open-source")
        );
        assert_eq!(details.latest_version, Some(Version::new("2.56.1.2")));
        assert_eq!(
            details.versions,
            vec![Version::new("2.56.1.2"), Version::new("2.55.0")]
        );
        assert_eq!(details.installer_types, vec!["exe".to_owned()]);
        assert_eq!(details.tags, vec!["vcs".to_owned(), "git".to_owned()]);
        assert_eq!(
            details.icon_url.as_deref(),
            Some("https://example.invalid/git.png")
        );
        details.package.validate().unwrap();
    }

    #[test]
    fn details_source_fallbacks_and_version_fallback() {
        let mut hit = details_hit();
        hit.source_name = String::new();
        hit.versions = Vec::new();
        hit.icon_url = Some("http://insecure.invalid/icon.png".to_owned());
        let details = map_details(&provider(), Some("msstore"), hit);
        assert_eq!(details.package.source.as_deref(), Some("msstore"));
        assert_eq!(
            details.versions,
            vec![Version::new("2.56.1.2")],
            "empty versions fall back to latest_version"
        );
        assert_eq!(details.icon_url, None, "only https icon URLs are kept");

        let mut no_latest = details_hit();
        no_latest.source_name = String::new();
        no_latest.versions = Vec::new();
        no_latest.latest_version = None;
        no_latest.name = String::new();
        let details = map_details(&provider(), None, no_latest);
        assert_eq!(details.package.source, None);
        assert_eq!(details.name, "Git.Git");
        assert!(details.versions.is_empty());
        assert_eq!(details.latest_version, None);
    }

    #[test]
    fn source_maps_core_fields_and_drops_winget_only_fields() {
        let mapped = map_source(source(
            "Microsoft.Winget.Source_8wekyb3d8bbwe",
            "winget",
            false,
            0,
            true,
        ));
        assert_eq!(mapped.id, "Microsoft.Winget.Source_8wekyb3d8bbwe");
        assert_eq!(mapped.name, "winget");
        assert_eq!(mapped.kind, "Microsoft.PreIndexed.Package");
        assert_eq!(
            mapped.argument.as_deref(),
            Some("https://example.invalid/cache")
        );
        assert!(!mapped.explicit);

        let mut explicit = source("winget-font", "winget-font", true, 0, true);
        explicit.argument = String::new();
        let mapped = map_source(explicit);
        assert!(mapped.explicit);
        assert_eq!(mapped.argument, None);
    }

    #[test]
    fn status_ready_when_version_and_usable_source_exist() {
        let status = evaluate_status(
            &provider(),
            Ok("1.30.320".to_owned()),
            Ok(vec![
                source("StoreEdgeFD", "msstore", false, 1, true),
                source("winget-id", "winget", false, 0, true),
                source("winget-font-id", "winget-font", true, 0, true),
            ]),
            true,
        );
        assert_eq!(
            status,
            ProviderStatus::Ready(ProviderInfo {
                id: provider(),
                name: "Windows Package Manager".to_owned(),
                version: Some("1.30.320".to_owned()),
                cli_available: Some(true),
            })
        );
    }

    #[test]
    fn status_degraded_without_usable_sources() {
        let all_explicit = evaluate_status(
            &provider(),
            Ok("1.30.320".to_owned()),
            Ok(vec![source("winget-font-id", "winget-font", true, 0, true)]),
            false,
        );
        match all_explicit {
            ProviderStatus::Degraded { reason, details } => {
                assert_eq!(reason, "no_usable_sources");
                let details = details.unwrap();
                assert!(details.contains("winget-font"), "{details}");
                assert!(details.contains("explicit=true"), "{details}");
            }
            other => panic!("expected Degraded, got {other:?}"),
        }

        let agreements_pending = evaluate_status(
            &provider(),
            Ok("1.30.320".to_owned()),
            Ok(vec![source("StoreEdgeFD", "msstore", false, 1, false)]),
            true,
        );
        match agreements_pending {
            ProviderStatus::Degraded { reason, details } => {
                assert_eq!(reason, "no_usable_sources");
                assert!(details.unwrap().contains("agreements_pending=true"));
            }
            other => panic!("expected Degraded, got {other:?}"),
        }

        let empty = evaluate_status(&provider(), Ok("1.30.320".to_owned()), Ok(Vec::new()), true);
        match empty {
            ProviderStatus::Degraded { reason, details } => {
                assert_eq!(reason, "no_usable_sources");
                assert_eq!(details.as_deref(), Some("no winget sources are configured"));
            }
            other => panic!("expected Degraded, got {other:?}"),
        }
    }

    #[test]
    fn status_degraded_on_bad_version() {
        let sources = || Ok(vec![source("winget-id", "winget", false, 0, true)]);

        for version in [
            Ok(String::new()),
            Ok("   ".to_owned()),
            Err(com_error(0x8000_4005)),
        ] {
            match evaluate_status(&provider(), version, sources(), true) {
                ProviderStatus::Degraded { reason, details } => {
                    assert_eq!(reason, "version_unavailable");
                    assert!(details.is_some());
                }
                other => panic!("expected Degraded, got {other:?}"),
            }
        }
    }

    #[test]
    fn status_unavailable_when_sources_cannot_be_listed() {
        let status = evaluate_status(
            &provider(),
            Ok("1.30.320".to_owned()),
            Err(com_error(0x8007_0005)),
            true,
        );
        match status {
            ProviderStatus::Unavailable { reason, details } => {
                assert_eq!(reason, "sources_unavailable");
                assert!(details.unwrap().contains("0x80070005"));
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }

    #[test]
    fn init_errors_map_to_stable_status_reasons() {
        match status_from_init_error(&com_error(0x8007_3D54)) {
            ProviderStatus::Unavailable { reason, details } => {
                assert_eq!(reason, "winmd_missing");
                let details = details.unwrap();
                assert!(details.contains("0x80073D54"), "{details}");
                assert!(details.contains("winmd"), "{details}");
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }
        match status_from_init_error(&com_error(0x8004_0154)) {
            ProviderStatus::Unavailable { reason, details } => {
                assert_eq!(reason, "app_installer_missing");
                let details = details.unwrap();
                assert!(details.contains("0x80040154"), "{details}");
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }
        match status_from_init_error(&WingetError::WorkerUnavailable("spawn failed".to_owned())) {
            ProviderStatus::Unavailable { reason, details } => {
                assert_eq!(reason, "worker_unavailable");
                assert!(details.unwrap().contains("spawn failed"));
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }
        match status_from_init_error(&com_error(0x8008_0005)) {
            ProviderStatus::Unavailable { reason, details } => {
                assert_eq!(reason, "com_activation_failed");
                assert!(details.unwrap().contains("0x80080005"));
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }

    #[test]
    fn com_errors_map_to_unavailable_with_codes() {
        let pkg = PackageRef::new(provider(), "Git.Git");
        let err = map_winget_error(com_error(0x8007_3D54), &provider(), Some(&pkg));
        match err {
            ProviderError::Unavailable { reason, details } => {
                assert_eq!(reason, "winmd_missing");
                assert!(details.unwrap().contains("0x80073D54"));
            }
            other => panic!("unexpected {other:?}"),
        }

        let err = map_winget_error(com_error(0x8004_0154), &provider(), None);
        match err {
            ProviderError::Unavailable { reason, details } => {
                assert_eq!(reason, "app_installer_missing");
                assert!(details.unwrap().contains("0x80040154"));
            }
            other => panic!("unexpected {other:?}"),
        }

        // E_ACCESSDENIED from COM means the operation needs elevation, not a generic
        // unavailable error.
        let err = map_winget_error(com_error(0x8007_0005), &provider(), None);
        assert_eq!(err, ProviderError::RequiresElevation { package: None });
        assert!(!err.is_retryable());

        let pkg = PackageRef::new(provider(), "Git.Git").with_source("winget");
        let err = map_winget_error(com_error(0x8007_0005), &provider(), Some(&pkg));
        assert_eq!(err, ProviderError::RequiresElevation { package: Some(pkg) });
    }

    #[test]
    fn superseded_search_maps_to_cancelled() {
        assert_eq!(
            map_winget_error(WingetError::SearchSuperseded, &provider(), None),
            ProviderError::Cancelled
        );
    }

    #[test]
    fn catalog_and_find_errors_map_by_status() {
        let err = map_winget_error(
            WingetError::CatalogConnect {
                status: 2,
                status_name: "SourceAgreementsNotAccepted",
                extended_code: None,
            },
            &provider(),
            None,
        );
        assert_eq!(
            err,
            ProviderError::AgreementsRequired {
                kind: AgreementKind::Source,
                package: None,
                source_id: None,
            }
        );

        let pkg = PackageRef::new(provider(), "Store.App").with_source("msstore");
        let err = map_winget_error(
            WingetError::CatalogConnect {
                status: 2,
                status_name: "SourceAgreementsNotAccepted",
                extended_code: None,
            },
            &provider(),
            Some(&pkg),
        );
        assert_eq!(
            err,
            ProviderError::AgreementsRequired {
                kind: AgreementKind::Source,
                package: None,
                source_id: Some("msstore".to_owned()),
            }
        );

        let err = map_winget_error(
            WingetError::CatalogConnect {
                status: 1,
                status_name: "CatalogError",
                extended_code: Some(0x8007_0005u32 as i32),
            },
            &provider(),
            None,
        );
        match err {
            ProviderError::Unavailable { reason, details } => {
                assert_eq!(reason, "catalog_connect_failed");
                assert!(details.unwrap().contains("0x80070005"));
            }
            other => panic!("unexpected {other:?}"),
        }

        let blocked = map_winget_error(
            WingetError::FindPackages {
                status: 1,
                status_name: "BlockedByPolicy",
                extended_code: None,
            },
            &provider(),
            None,
        );
        assert!(matches!(blocked, ProviderError::BlockedByPolicy { .. }));
        assert_eq!(blocked.code(), "blocked_by_policy");

        let denied = map_winget_error(
            WingetError::FindPackages {
                status: 6,
                status_name: "AccessDenied",
                extended_code: None,
            },
            &provider(),
            None,
        );
        assert!(matches!(
            denied,
            ProviderError::Unavailable { ref reason, .. } if reason == "access_denied"
        ));

        let auth = map_winget_error(
            WingetError::FindPackages {
                status: 5,
                status_name: "AuthenticationError",
                extended_code: None,
            },
            &provider(),
            None,
        );
        assert!(matches!(
            auth,
            ProviderError::Unavailable { ref reason, .. } if reason == "authentication_failed"
        ));

        let internal = map_winget_error(
            WingetError::FindPackages {
                status: 3,
                status_name: "InternalError",
                extended_code: Some(0x8000_4005u32 as i32),
            },
            &provider(),
            None,
        );
        match &internal {
            ProviderError::Protocol { message, details } => {
                assert!(message.contains("InternalError"), "{message}");
                assert!(details.as_deref().unwrap().contains("0x80004005"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(internal.is_retryable());
    }

    #[test]
    fn not_found_and_invalid_request_mapping() {
        let pkg = PackageRef::new(provider(), "Git.Git").with_source("private");

        let err = map_winget_error(
            WingetError::InvalidArgument("search query must not be empty"),
            &provider(),
            None,
        );
        assert_eq!(
            err,
            ProviderError::InvalidRequest("search query must not be empty".to_owned())
        );

        let err = map_winget_error(WingetError::NoUsableSources, &provider(), None);
        assert!(matches!(
            err,
            ProviderError::Unavailable { ref reason, .. } if reason == "no_usable_sources"
        ));

        let err = map_winget_error(
            WingetError::SourceNotFound("private".to_owned()),
            &provider(),
            Some(&pkg),
        );
        assert_eq!(
            err,
            ProviderError::NotFound {
                package: pkg.clone()
            }
        );

        let err = map_winget_error(
            WingetError::SourceNotFound("private".to_owned()),
            &provider(),
            None,
        );
        assert!(matches!(err, ProviderError::InvalidRequest(ref msg) if msg.contains("private")));

        let err = map_winget_error(
            WingetError::PackageNotFound {
                id: "Nope.App".to_owned(),
                requested_source: Some("winget".to_owned()),
            },
            &provider(),
            None,
        );
        match &err {
            ProviderError::NotFound { package } => {
                assert_eq!(package.provider, provider());
                assert_eq!(package.id, "Nope.App");
                assert_eq!(package.source.as_deref(), Some("winget"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(err.code(), "not_found");

        let err = map_winget_error(
            WingetError::PackageNotFound {
                id: "Other.App".to_owned(),
                requested_source: Some("winget".to_owned()),
            },
            &provider(),
            Some(&pkg),
        );
        assert_eq!(
            err,
            ProviderError::NotFound {
                package: pkg.clone()
            }
        );

        let err = map_winget_error(
            WingetError::PackageNotInstalled {
                id: "Git.Git".to_owned(),
            },
            &provider(),
            None,
        );
        assert!(matches!(err, ProviderError::NotFound { ref package } if package.id == "Git.Git"));

        let err = map_winget_error(
            WingetError::VersionNotFound {
                id: "Git.Git".to_owned(),
                version: "0.0.0".to_owned(),
            },
            &provider(),
            Some(&pkg),
        );
        assert_eq!(err, ProviderError::NotFound { package: pkg });
    }

    #[test]
    fn log_path_and_worker_errors_mapping() {
        let err = map_winget_error(
            WingetError::LogPath {
                path: "C:\\Temp\\log.txt".to_owned(),
                reason: "access denied".to_owned(),
            },
            &provider(),
            None,
        );
        match err {
            ProviderError::Protocol { message, details } => {
                assert!(message.contains("C:\\Temp\\log.txt"), "{message}");
                assert_eq!(details.as_deref(), Some("access denied"));
            }
            other => panic!("unexpected {other:?}"),
        }

        let err = map_winget_error(
            WingetError::WorkerUnavailable("worker stopped".to_owned()),
            &provider(),
            None,
        );
        match &err {
            ProviderError::Unavailable { reason, details } => {
                assert_eq!(reason, "worker_unavailable");
                assert_eq!(details.as_deref(), Some("worker stopped"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(!err.is_retryable());
    }

    fn sample_package() -> PackageRef {
        PackageRef::new(provider(), "Git.Git").with_source("winget")
    }

    fn mutation_outcome(status: MutationStatus) -> MutationOutcome {
        MutationOutcome {
            status,
            installed_version: None,
            reboot_required: false,
            extended_error_code: None,
            installer_error_code: None,
            message: None,
            log_path: None,
            correlation_data: None,
        }
    }

    fn progress(
        phase: MutationPhase,
        raw_state: i32,
        bytes_downloaded: u64,
        bytes_required: u64,
        download_fraction: f64,
        install_fraction: f64,
    ) -> MutationProgress {
        MutationProgress {
            phase,
            raw_state,
            bytes_downloaded,
            bytes_required,
            download_fraction,
            install_fraction,
        }
    }

    #[test]
    fn request_options_mapping_covers_all_fields_and_enums() {
        assert_eq!(map_install_scope(InstallScope::Any), MutationScope::Any);
        assert_eq!(map_install_scope(InstallScope::User), MutationScope::User);
        assert_eq!(
            map_install_scope(InstallScope::Machine),
            MutationScope::Machine
        );
        assert_eq!(
            map_install_mode(InstallMode::Default),
            MutationMode::Default
        );
        assert_eq!(map_install_mode(InstallMode::Silent), MutationMode::Silent);
        assert_eq!(
            map_install_mode(InstallMode::Interactive),
            MutationMode::Interactive
        );

        let log_path = PathBuf::from(r"C:\Temp\win-package-hub-logs\job.log");
        let mut install = InstallRequest::new(sample_package());
        install.version = Some(Version::new("2.47.1"));
        install.scope = InstallScope::User;
        install.mode = InstallMode::Silent;
        install.install_location = Some(r"C:\Apps\Git".to_owned());
        install.accept_package_agreements = true;
        install.skip_dependencies = true;
        let options = install_options_from_request(
            &install,
            Some(log_path.clone()),
            Some(r#"{"job_id":"j1"}"#.to_owned()),
        );
        assert_eq!(
            options,
            MutationOptions {
                version: Some("2.47.1".to_owned()),
                scope: MutationScope::User,
                mode: MutationMode::Silent,
                install_location: Some(r"C:\Apps\Git".to_owned()),
                accept_package_agreements: true,
                skip_dependencies: true,
                log_path: Some(log_path.clone()),
                correlation_data: Some(r#"{"job_id":"j1"}"#.to_owned()),
            }
        );
        assert_eq!(
            install_options_from_request(&InstallRequest::new(sample_package()), None, None),
            MutationOptions::default()
        );

        let mut upgrade = UpgradeRequest::new(sample_package());
        upgrade.version = Some(Version::new("3.0.0"));
        upgrade.scope = InstallScope::Machine;
        upgrade.mode = InstallMode::Interactive;
        upgrade.accept_package_agreements = true;
        upgrade.skip_dependencies = true;
        let options = upgrade_options_from_request(
            &upgrade,
            Some(log_path.clone()),
            Some(r#"{"job_id":"j2"}"#.to_owned()),
        );
        assert_eq!(
            options,
            MutationOptions {
                version: Some("3.0.0".to_owned()),
                scope: MutationScope::Machine,
                mode: MutationMode::Interactive,
                install_location: None,
                accept_package_agreements: true,
                skip_dependencies: true,
                log_path: Some(log_path.clone()),
                correlation_data: Some(r#"{"job_id":"j2"}"#.to_owned()),
            }
        );
        assert_eq!(
            upgrade_options_from_request(&UpgradeRequest::new(sample_package()), None, None),
            MutationOptions::default()
        );

        let mut uninstall = UninstallRequest::new(sample_package());
        uninstall.scope = InstallScope::Machine;
        uninstall.mode = InstallMode::Silent;
        let options = uninstall_options_from_request(
            &uninstall,
            Some(log_path.clone()),
            Some(r#"{"job_id":"j3"}"#.to_owned()),
        );
        assert_eq!(
            options,
            UninstallOptions {
                scope: MutationScope::Machine,
                mode: MutationMode::Silent,
                log_path: Some(log_path),
                correlation_data: Some(r#"{"job_id":"j3"}"#.to_owned()),
            }
        );
        assert_eq!(
            uninstall_options_from_request(&UninstallRequest::new(sample_package()), None, None),
            UninstallOptions::default()
        );
    }

    #[test]
    fn correlation_data_contains_job_id() {
        let job_id = JobId::new_v7();
        let value: serde_json::Value =
            serde_json::from_str(&correlation_data_for_job(&job_id)).unwrap();
        assert_eq!(value, serde_json::json!({ "job_id": job_id.to_string() }));
    }

    #[test]
    fn progress_mapping_covers_phases_and_dedupes_phase_events() {
        let mut state = ProgressMapState::default();

        // Queued -> Preparing (once).
        assert_eq!(
            map_mutation_progress(
                &progress(MutationPhase::Queued, 0, 0, 0, 0.0, 0.0),
                &mut state
            ),
            vec![ProgressEvent::Phase(Phase::Preparing)]
        );
        assert!(map_mutation_progress(
            &progress(MutationPhase::Queued, 0, 0, 0, 0.0, 0.0),
            &mut state
        )
        .is_empty());

        // Downloading -> Phase + Download on the first sample, then only Download.
        assert_eq!(
            map_mutation_progress(
                &progress(MutationPhase::Downloading, 1, 50, 100, 0.5, 0.0),
                &mut state
            ),
            vec![
                ProgressEvent::Phase(Phase::Downloading),
                ProgressEvent::Download {
                    bytes: 50,
                    total: Some(100),
                    fraction: Some(0.5),
                },
            ]
        );
        assert_eq!(
            map_mutation_progress(
                &progress(MutationPhase::Downloading, 1, 75, 100, 0.75, 0.0),
                &mut state
            ),
            vec![ProgressEvent::Download {
                bytes: 75,
                total: Some(100),
                fraction: Some(0.75),
            }]
        );

        // Installing / Uninstalling both map to Installing.
        assert_eq!(
            map_mutation_progress(
                &progress(MutationPhase::Installing, 2, 100, 100, 1.0, 0.5),
                &mut state
            ),
            vec![
                ProgressEvent::Phase(Phase::Installing),
                ProgressEvent::Install {
                    fraction: Some(0.5)
                },
            ]
        );
        assert_eq!(
            map_mutation_progress(
                &progress(MutationPhase::Uninstalling, 1, 0, 0, 0.0, 1.0),
                &mut state
            ),
            vec![ProgressEvent::Install {
                fraction: Some(1.0)
            }]
        );

        // PostInstall / PostUninstall both map to Finalizing.
        assert_eq!(
            map_mutation_progress(
                &progress(MutationPhase::PostInstall, 3, 100, 100, 1.0, 0.5),
                &mut state
            ),
            vec![
                ProgressEvent::Phase(Phase::Finalizing),
                ProgressEvent::Install {
                    fraction: Some(0.5)
                },
            ]
        );
        assert_eq!(
            map_mutation_progress(
                &progress(MutationPhase::PostUninstall, 2, 0, 0, 0.0, 1.0),
                &mut state
            ),
            vec![ProgressEvent::Install {
                fraction: Some(1.0)
            }]
        );

        // Finished is terminal and never emitted as progress.
        assert!(map_mutation_progress(
            &progress(MutationPhase::Finished, 4, 100, 100, 1.0, 1.0),
            &mut state
        )
        .is_empty());
        assert_eq!(state.last_phase, Some(Phase::Finalizing));
    }

    #[test]
    fn progress_mapping_handles_missing_or_invalid_fractions() {
        // Unknown total and non-finite fraction -> None fraction/total.
        let mut state = ProgressMapState::default();
        assert_eq!(
            map_mutation_progress(
                &progress(MutationPhase::Downloading, 1, 10, 0, f64::NAN, 0.0),
                &mut state
            ),
            vec![
                ProgressEvent::Phase(Phase::Downloading),
                ProgressEvent::Download {
                    bytes: 10,
                    total: None,
                    fraction: None,
                },
            ]
        );

        // Non-finite winget fraction falls back to bytes / total.
        let mut state = ProgressMapState::default();
        let events = map_mutation_progress(
            &progress(MutationPhase::Downloading, 1, 25, 100, f64::INFINITY, 0.0),
            &mut state,
        );
        assert_eq!(
            events[1],
            ProgressEvent::Download {
                bytes: 25,
                total: Some(100),
                fraction: Some(0.25),
            }
        );

        // Fractions are clamped to 0..=1 and non-finite install fractions become None.
        let events = map_mutation_progress(
            &progress(MutationPhase::Downloading, 1, 150, 100, 1.5, 0.0),
            &mut state,
        );
        assert_eq!(
            events.last(),
            Some(&ProgressEvent::Download {
                bytes: 150,
                total: Some(100),
                fraction: Some(1.0),
            })
        );
        let events = map_mutation_progress(
            &progress(MutationPhase::Installing, 2, 0, 0, 0.0, f64::NAN),
            &mut state,
        );
        assert_eq!(
            events.last(),
            Some(&ProgressEvent::Install { fraction: None })
        );
        let events = map_mutation_progress(
            &progress(MutationPhase::Installing, 2, 0, 0, 0.0, -0.5),
            &mut state,
        );
        assert_eq!(
            events.last(),
            Some(&ProgressEvent::Install {
                fraction: Some(0.0)
            })
        );
    }

    #[test]
    fn progress_mapping_reports_unknown_states_as_messages_once() {
        let mut state = ProgressMapState::default();
        assert_eq!(
            map_mutation_progress(
                &progress(MutationPhase::Unknown(9), 9, 0, 0, 0.0, 0.0),
                &mut state
            ),
            vec![ProgressEvent::Message("winget progress state 9".to_owned())]
        );
        assert!(map_mutation_progress(
            &progress(MutationPhase::Unknown(9), 9, 0, 0, 0.0, 0.0),
            &mut state
        )
        .is_empty());
        assert_eq!(
            map_mutation_progress(
                &progress(MutationPhase::Unknown(10), 10, 0, 0, 0.0, 0.0),
                &mut state
            ),
            vec![ProgressEvent::Message(
                "winget progress state 10".to_owned()
            )]
        );
        assert_eq!(state.last_phase, None);
        assert_eq!(phase_label(Phase::Preparing), "preparing");
        assert_eq!(phase_label(Phase::Downloading), "downloading");
        assert_eq!(phase_label(Phase::Installing), "installing");
        assert_eq!(phase_label(Phase::Finalizing), "finalizing");
    }

    #[test]
    fn mutation_outcome_success_maps_installed_version_and_reboot() {
        let pkg = sample_package();
        let mut out = mutation_outcome(MutationStatus::Success);
        out.installed_version = Some("2.47.1".to_owned());
        out.reboot_required = true;
        // Codes are ignored on success.
        out.extended_error_code = Some(0);
        out.installer_error_code = Some(0);
        assert_eq!(
            map_mutation_outcome(out, &pkg).unwrap(),
            OpOutcome {
                installed_version: Some(Version::new("2.47.1")),
                reboot_required: true,
                already_satisfied: false,
                message: None,
            }
        );

        assert_eq!(
            map_mutation_outcome(mutation_outcome(MutationStatus::Success), &pkg).unwrap(),
            OpOutcome::success()
        );

        let mut out = mutation_outcome(MutationStatus::Success);
        out.installed_version = Some(String::new());
        assert_eq!(
            map_mutation_outcome(out, &pkg).unwrap().installed_version,
            None
        );
    }

    #[test]
    fn mutation_outcome_cancelled_and_elevation_mapping() {
        let pkg = sample_package();
        assert_eq!(
            map_mutation_outcome(mutation_outcome(MutationStatus::Cancelled), &pkg).unwrap_err(),
            ProviderError::Cancelled
        );
        // Cancelled wins over an accidental E_ACCESSDENIED code.
        let mut out = mutation_outcome(MutationStatus::Cancelled);
        out.extended_error_code = Some(HRESULT_ACCESS_DENIED);
        assert_eq!(
            map_mutation_outcome(out, &pkg).unwrap_err(),
            ProviderError::Cancelled
        );

        // E_ACCESSDENIED in ExtendedErrorCode always means elevation for non-success.
        for status in [
            MutationStatus::InstallError,
            MutationStatus::UninstallError,
            MutationStatus::BlockedByPolicy,
            MutationStatus::DownloadError,
            MutationStatus::InternalError,
        ] {
            let mut out = mutation_outcome(status);
            out.extended_error_code = Some(HRESULT_ACCESS_DENIED);
            out.installer_error_code = Some(1603);
            out.message = Some("Access is denied.".to_owned());
            assert_eq!(
                map_mutation_outcome(out, &pkg).unwrap_err(),
                ProviderError::RequiresElevation {
                    package: Some(pkg.clone())
                },
                "status {status:?} with E_ACCESSDENIED must map to RequiresElevation"
            );
        }
    }

    #[test]
    fn mutation_outcome_installer_download_and_agreement_errors() {
        let pkg = sample_package();

        let mut out = mutation_outcome(MutationStatus::DownloadError);
        out.extended_error_code = Some(0x8A15_0005u32 as i32);
        match map_mutation_outcome(out, &pkg).unwrap_err() {
            ProviderError::Download {
                message,
                url,
                hresult,
            } => {
                assert!(message.contains("DownloadError"), "{message}");
                assert!(message.contains("0x8A150005"), "{message}");
                assert_eq!(url, None);
                assert_eq!(hresult, Some(0x8A15_0005u32 as i32));
            }
            other => panic!("expected Download, got {other:?}"),
        }

        let mut out = mutation_outcome(MutationStatus::InstallError);
        out.extended_error_code = Some(0x8A15_0006u32 as i32);
        out.installer_error_code = Some(1603);
        match map_mutation_outcome(out, &pkg).unwrap_err() {
            ProviderError::InstallerFailed {
                hresult,
                exit_code,
                message,
            } => {
                assert_eq!(hresult, Some(0x8A15_0006u32 as i32));
                assert_eq!(exit_code, Some(1603));
                assert!(message.contains("InstallError"), "{message}");
                assert!(message.contains("0x8A150006"), "{message}");
                assert!(
                    message.contains("installer error code 1603 (0x00000643)"),
                    "{message}"
                );
            }
            other => panic!("expected InstallerFailed, got {other:?}"),
        }

        // Zero extended/installer codes become None.
        let mut out = mutation_outcome(MutationStatus::UninstallError);
        out.extended_error_code = Some(0);
        out.installer_error_code = Some(0);
        match map_mutation_outcome(out, &pkg).unwrap_err() {
            ProviderError::InstallerFailed {
                hresult,
                exit_code,
                message,
            } => {
                assert_eq!(hresult, None);
                assert_eq!(exit_code, None);
                assert!(message.contains("UninstallError"), "{message}");
            }
            other => panic!("expected InstallerFailed, got {other:?}"),
        }

        // UninstallError with an installer code and no HRESULT.
        let mut out = mutation_outcome(MutationStatus::UninstallError);
        out.installer_error_code = Some(3010);
        match map_mutation_outcome(out, &pkg).unwrap_err() {
            ProviderError::InstallerFailed {
                hresult,
                exit_code,
                message,
            } => {
                assert_eq!(hresult, None);
                assert_eq!(exit_code, Some(3010));
                assert!(message.contains("3010"), "{message}");
            }
            other => panic!("expected InstallerFailed, got {other:?}"),
        }

        let err = map_mutation_outcome(
            mutation_outcome(MutationStatus::NoApplicableInstallers),
            &pkg,
        )
        .unwrap_err();
        match err {
            ProviderError::NoApplicableInstaller { package, details } => {
                assert_eq!(package, pkg);
                assert!(details.unwrap().contains("NoApplicableInstallers"));
            }
            other => panic!("expected NoApplicableInstaller, got {other:?}"),
        }

        let err = map_mutation_outcome(mutation_outcome(MutationStatus::NoApplicableUpgrade), &pkg)
            .unwrap_err();
        match err {
            ProviderError::NoApplicableUpgrade { package, details } => {
                assert_eq!(package, pkg);
                assert!(details.unwrap().contains("NoApplicableUpgrade"));
            }
            other => panic!("expected NoApplicableUpgrade, got {other:?}"),
        }

        let mut out = mutation_outcome(MutationStatus::PackageAgreementsNotAccepted);
        out.message = Some("PackageAgreementsNotAccepted; user must accept".to_owned());
        assert_eq!(
            map_mutation_outcome(out, &pkg).unwrap_err(),
            ProviderError::AgreementsRequired {
                kind: AgreementKind::Package,
                package: Some(pkg),
                source_id: None,
            }
        );
    }

    #[test]
    fn mutation_outcome_remaining_statuses_map_to_typed_errors() {
        let pkg = sample_package();

        let mut out = mutation_outcome(MutationStatus::BlockedByPolicy);
        out.extended_error_code = Some(0x8A15_0001u32 as i32);
        match map_mutation_outcome(out, &pkg).unwrap_err() {
            ProviderError::BlockedByPolicy { details } => {
                let details = details.unwrap();
                assert!(details.contains("BlockedByPolicy"), "{details}");
                assert!(details.contains("0x8A150001"), "{details}");
            }
            other => panic!("expected BlockedByPolicy, got {other:?}"),
        }

        let mut out = mutation_outcome(MutationStatus::CatalogError);
        out.extended_error_code = Some(0x8A15_0002u32 as i32);
        match map_mutation_outcome(out, &pkg).unwrap_err() {
            ProviderError::Unavailable { reason, details } => {
                assert_eq!(reason, "catalog_error");
                let details = details.unwrap();
                assert!(details.contains("CatalogError"), "{details}");
                assert!(details.contains("0x8A150002"), "{details}");
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }

        let mut out = mutation_outcome(MutationStatus::InternalError);
        out.extended_error_code = Some(0x8A15_0003u32 as i32);
        match map_mutation_outcome(out, &pkg).unwrap_err() {
            ProviderError::Unavailable { reason, details } => {
                assert_eq!(reason, "winget_internal_error");
                assert!(details.unwrap().contains("InternalError"));
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }

        let err = map_mutation_outcome(mutation_outcome(MutationStatus::ManifestError), &pkg)
            .unwrap_err();
        match err {
            ProviderError::Protocol { message, details } => {
                assert!(message.contains("ManifestError"), "{message}");
                assert!(details.unwrap().contains("ManifestError"));
            }
            other => panic!("expected Protocol, got {other:?}"),
        }

        let mut out = mutation_outcome(MutationStatus::InvalidOptions);
        out.extended_error_code = Some(0x8007_0057u32 as i32);
        match map_mutation_outcome(out, &pkg).unwrap_err() {
            ProviderError::InvalidRequest(message) => {
                assert!(message.contains("InvalidOptions"), "{message}");
                assert!(message.contains("0x80070057"), "{message}");
            }
            other => panic!("expected InvalidRequest, got {other:?}"),
        }

        let mut out = mutation_outcome(MutationStatus::Unknown(77));
        out.message = Some("something new".to_owned());
        match map_mutation_outcome(out, &pkg).unwrap_err() {
            ProviderError::Protocol { message, details } => {
                assert!(message.contains("77"), "{message}");
                let details = details.unwrap();
                assert!(details.contains("Unknown(77)"), "{details}");
                assert!(details.contains("something new"), "{details}");
            }
            other => panic!("expected Protocol, got {other:?}"),
        }
    }

    #[test]
    fn mutation_outcome_prefers_client_message_when_it_starts_with_status() {
        let pkg = sample_package();
        let client_text =
            "InstallError; extended error 0x8A150006: failed; installer error code 1603 (0x00000643)";
        let mut out = mutation_outcome(MutationStatus::InstallError);
        out.extended_error_code = Some(0x8A15_0006u32 as i32);
        out.installer_error_code = Some(1603);
        out.message = Some(client_text.to_owned());
        match map_mutation_outcome(out, &pkg).unwrap_err() {
            ProviderError::InstallerFailed { message, .. } => assert_eq!(message, client_text),
            other => panic!("expected InstallerFailed, got {other:?}"),
        }

        // A free-form message is appended after the canonical status/codes prefix.
        let mut out = mutation_outcome(MutationStatus::BlockedByPolicy);
        out.extended_error_code = Some(0x8A15_0001u32 as i32);
        out.message = Some("blocked by group policy".to_owned());
        match map_mutation_outcome(out, &pkg).unwrap_err() {
            ProviderError::BlockedByPolicy { details } => {
                let details = details.unwrap();
                assert!(details.starts_with("BlockedByPolicy; "), "{details}");
                assert!(details.contains("0x8A150001"), "{details}");
                assert!(details.ends_with("blocked by group policy"), "{details}");
            }
            other => panic!("expected BlockedByPolicy, got {other:?}"),
        }
    }

    #[test]
    fn cli_failure_mapping_for_pin_and_export() {
        let pkg = sample_package();
        let denied = HRESULT_ACCESS_DENIED;
        let not_found = CLI_EXIT_NO_APPLICATIONS_FOUND as i32;
        let invalid_args = CLI_EXIT_INVALID_ARGUMENTS as i32;

        assert_eq!(
            map_pin_cli_failure(Some(denied), "", "Access is denied.", &pkg, "pin add"),
            ProviderError::RequiresElevation {
                package: Some(pkg.clone())
            }
        );
        assert_eq!(
            map_pin_cli_failure(
                Some(not_found),
                "",
                "No installed package found",
                &pkg,
                "pin add"
            ),
            ProviderError::NotFound {
                package: pkg.clone()
            }
        );
        match map_pin_cli_failure(
            Some(invalid_args),
            "",
            "Invalid arguments",
            &pkg,
            "pin remove",
        ) {
            ProviderError::InvalidRequest(message) => {
                assert!(message.contains("pin remove"), "{message}");
                assert!(message.contains("Invalid arguments"), "{message}");
            }
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
        match map_pin_cli_failure(
            Some(0x8A15_0001u32 as i32),
            "some stdout",
            "some stderr",
            &pkg,
            "pin add",
        ) {
            ProviderError::Protocol { message, details } => {
                assert!(message.contains("pin add"), "{message}");
                assert!(message.contains("0x8A150001"), "{message}");
                let details = details.unwrap();
                assert!(details.contains("stdout:\nsome stdout"), "{details}");
                assert!(details.contains("stderr:\nsome stderr"), "{details}");
            }
            other => panic!("expected Protocol, got {other:?}"),
        }
        // Unknown / missing exit code still maps to Protocol with the output text.
        match map_pin_cli_failure(None, "", "boom", &pkg, "pin add") {
            ProviderError::Protocol { message, details } => {
                assert!(message.contains("unknown"), "{message}");
                assert!(details.unwrap().contains("boom"));
            }
            other => panic!("expected Protocol, got {other:?}"),
        }

        assert_eq!(
            map_export_cli_failure(Some(denied), "", "denied"),
            ProviderError::RequiresElevation { package: None }
        );
        match map_export_cli_failure(Some(0x8A15_0002u32 as i32), "partial export", "warning") {
            ProviderError::Protocol { message, details } => {
                assert!(message.contains("export"), "{message}");
                assert!(message.contains("0x8A150002"), "{message}");
                let details = details.unwrap();
                assert!(details.contains("partial export"), "{details}");
                assert!(details.contains("warning"), "{details}");
            }
            other => panic!("expected Protocol, got {other:?}"),
        }
    }

    #[test]
    fn cli_error_helper_maps_common_variants() {
        let pkg = sample_package();

        assert_eq!(
            map_cli_error(
                WingetError::CliTimeout { timeout_secs: 120 },
                &provider(),
                "export",
                None
            ),
            ProviderError::Timeout {
                operation: "export"
            }
        );
        assert_eq!(
            map_cli_error(
                WingetError::CliCancelled,
                &provider(),
                "set_pin",
                Some(&pkg)
            ),
            ProviderError::Cancelled
        );
        assert_eq!(
            map_cli_error(WingetError::CliNotFound, &provider(), "export", None),
            ProviderError::Unavailable {
                reason: "winget_cli_not_found".to_owned(),
                details: Some(
                    "winget.exe was not found on PATH or in %LOCALAPPDATA%\\Microsoft\\WindowsApps"
                        .to_owned()
                ),
            }
        );
        match map_cli_error(
            WingetError::CliSpawn {
                program: "winget.exe".to_owned(),
                message: "access denied".to_owned(),
            },
            &provider(),
            "set_pin",
            Some(&pkg),
        ) {
            ProviderError::Unavailable { reason, details } => {
                assert_eq!(reason, "winget_cli_spawn_failed");
                assert!(details.unwrap().contains("access denied"));
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // Direct map_winget_error fallbacks for the CLI variants.
        assert_eq!(
            format_exit_code(Some(-1978335212)),
            "0x8A150014 (-1978335212)"
        );
        assert_eq!(format_exit_code(None), "unknown");
        assert_eq!(cli_output_text("  ", ""), "no output");
        let long = "x".repeat(CLI_ERROR_OUTPUT_MAX_CHARS + 10);
        assert!(cli_output_text(&long, "").contains("[truncated]"));
    }
}
