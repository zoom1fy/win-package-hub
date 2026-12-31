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

use wingui_core::{
    AgreementKind, InstallScopeInfo, InstalledPackage, PackageDetails, PackageRef, PackageSummary,
    ProviderError, ProviderId, ProviderInfo, ProviderStatus, SearchResult, SourceInfo,
    UpgradeCandidate, Version, MAX_SOURCE_LEN,
};

use crate::dto::{
    InstalledHit, ListResult, PackageDetailsHit, PackageHit, SourceInfo as WingetSourceInfo,
    UpgradeHit,
};
use crate::error::WingetError;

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

/// Maps all installed hits, skipping entries without id.
pub(crate) fn map_installed_hits(
    provider: &ProviderId,
    hits: Vec<InstalledHit>,
) -> Vec<InstalledPackage> {
    hits.into_iter()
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
///   `0x80040154` → `Unavailable { reason: "app_installer_missing" }`; other COM failures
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
    }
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
    fn installed_arp_style_ids_pass_through_unchanged() {
        // winget's installed catalog reports uncorrelated entries with ARP ids that do
        // not satisfy PackageRef::validate(); they are passed through so the Installed
        // list is complete (see the T2.1 report).
        let mut hit = installed_hit();
        hit.id = "ARP\\Machine\\X64\\FabFilter Micro_is1".to_owned();
        hit.source_name = None;
        hit.source_id = None;
        let installed = map_installed_hit(&provider(), hit).unwrap();
        assert_eq!(
            installed.package.id,
            "ARP\\Machine\\X64\\FabFilter Micro_is1"
        );
        assert!(installed.package.validate().is_err());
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

        let err = map_winget_error(com_error(0x8007_0005), &provider(), None);
        match &err {
            ProviderError::Unavailable { reason, details } => {
                assert_eq!(reason, "com_error");
                let details = details.as_deref().unwrap();
                assert!(details.contains("0x80070005"), "{details}");
                assert!(
                    details.contains("CoCreateInstance(PackageManager)"),
                    "{details}"
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(!err.is_retryable());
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
}
