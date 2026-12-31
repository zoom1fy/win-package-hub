//! Provider-independent domain models: packages, sources, capabilities and provider state.
//!
//! Serialization conventions: enum variants are `snake_case`; struct fields keep their
//! Rust `snake_case` names (this crate is the domain layer, IPC/TS DTOs are produced by
//! the desktop adapter). `ProviderStatus` is an internally tagged enum with the tag
//! `state` so it maps directly to a TypeScript discriminated union.

use serde::{Deserialize, Serialize};

use crate::ids::{PackageRef, ProviderId, Version};

/// Requested install scope for install/uninstall/upgrade operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallScope {
    /// Let the provider decide (winget `Any`).
    #[default]
    Any,
    /// Per-user install, no elevation needed.
    User,
    /// Machine-wide install, requires administrator rights.
    Machine,
}

/// Requested install/uninstall mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallMode {
    /// Installer/provider default behavior.
    #[default]
    Default,
    /// Unattended operation.
    Silent,
    /// Show the installer UI to the user.
    Interactive,
}

/// Scope of an already installed package, as reported by a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallScopeInfo {
    /// Installed for the current user only.
    User,
    /// Installed machine-wide (all users).
    Machine,
    /// Scope is unknown or not reported by the provider.
    #[default]
    Unknown,
}

/// Pin state or requested pin action for an installed package.
///
/// Mirrors winget's pin model: `Pinning` pins a package to its currently installed
/// version, `PinningToVersion` pins it to an explicit version, `Unpinning` removes the pin.
/// `Blocked` is a read-only state reported by winget (upgrades blocked by policy): it can
/// appear in pin listings, but [`crate::SetPinRequest`] rejects it as a requested action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinPolicy {
    /// Pin to the currently installed version.
    Pinning,
    /// Pin to an explicit version supplied in the request.
    PinningToVersion,
    /// Remove an existing pin.
    Unpinning,
    /// Reported state: upgrades are blocked by policy (not requestable).
    Blocked,
}

/// Feature flags advertised by a provider.
///
/// All flags default to `false`; see [`Capabilities::none`] and [`Capabilities::all`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Capabilities {
    /// Provider implements package search.
    pub search: bool,
    /// Provider can return package details.
    pub details: bool,
    /// Provider can install packages.
    pub install: bool,
    /// Provider can uninstall packages.
    pub uninstall: bool,
    /// Provider can list and apply upgrades.
    pub upgrade: bool,
    /// Provider can change package pins (`set_pin`).
    pub pinning: bool,
    /// Provider can export its package list (`export`; `import` is optional).
    pub export_import: bool,
    /// Provider can manage and refresh sources (reserved for a later contract revision).
    pub source_management: bool,
    /// Provider emits byte/fraction progress (`Download`/`Install` events), not just phases.
    pub rich_progress: bool,
}

impl Capabilities {
    /// No capabilities at all (also what [`Capabilities::default`] returns).
    pub const fn none() -> Self {
        Self {
            search: false,
            details: false,
            install: false,
            uninstall: false,
            upgrade: false,
            pinning: false,
            export_import: false,
            source_management: false,
            rich_progress: false,
        }
    }

    /// Every capability enabled (useful for fakes and tests).
    pub const fn all() -> Self {
        Self {
            search: true,
            details: true,
            install: true,
            uninstall: true,
            upgrade: true,
            pinning: true,
            export_import: true,
            source_management: true,
            rich_progress: true,
        }
    }
}

/// Short package representation for search results and lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageSummary {
    /// Provider, package id and (optionally) source.
    pub package: PackageRef,
    /// Display name.
    pub name: String,
    /// Publisher name, when known.
    pub publisher: Option<String>,
    /// Latest version known to the provider, when known.
    pub latest_version: Option<Version>,
    /// Short one-line description, when known.
    pub summary: Option<String>,
    /// HTTPS icon URL, when known. Consumers must treat this as untrusted metadata.
    pub icon_url: Option<String>,
}

/// Detailed package information for the master-detail view and the install dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageDetails {
    /// Provider, package id and (optionally) source.
    pub package: PackageRef,
    /// Display name.
    pub name: String,
    /// Publisher name, when known.
    pub publisher: Option<String>,
    /// Full description, when known.
    pub description: Option<String>,
    /// Project homepage URL, when known (text only; never fetched by core).
    pub homepage: Option<String>,
    /// License name, when known.
    pub license: Option<String>,
    /// License URL, when known.
    pub license_url: Option<String>,
    /// Latest version known to the provider, when known.
    pub latest_version: Option<Version>,
    /// Available versions in provider order. No ordering is implied (versions are not semver).
    pub versions: Vec<Version>,
    /// Installer kinds offered for the package (for example `msi`, `exe`, `msix`), informational.
    pub installer_types: Vec<String>,
    /// Manifest tags, informational; may be empty.
    pub tags: Vec<String>,
    /// HTTPS icon URL, when known.
    pub icon_url: Option<String>,
}

/// A package currently installed on the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPackage {
    /// Provider, package id and (optionally) source.
    pub package: PackageRef,
    /// Display name.
    pub name: String,
    /// Publisher name, when known.
    pub publisher: Option<String>,
    /// Installed version.
    pub installed_version: Version,
    /// Scope reported for the installed package.
    pub scope: InstallScopeInfo,
}

/// An installed package for which a newer version is available.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeCandidate {
    /// Provider, package id and (optionally) source.
    pub package: PackageRef,
    /// Display name.
    pub name: String,
    /// Publisher name, when known.
    pub publisher: Option<String>,
    /// Currently installed version.
    pub installed_version: Version,
    /// Version the provider offers as the upgrade target.
    pub available_version: Version,
    /// Scope reported for the installed package (helps decide whether elevation is needed).
    pub scope: InstallScopeInfo,
}

/// Result of a search. There is no pagination: `truncated` means the provider hit the
/// query limit and the user should refine the query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResult {
    /// Matching packages.
    pub hits: Vec<PackageSummary>,
    /// `true` when more matches exist than were returned for this query.
    pub truncated: bool,
}

/// A package source configured in the provider (winget source).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceInfo {
    /// Source identifier (for example `winget` or `msstore`).
    pub id: String,
    /// Human-readable source name.
    pub name: String,
    /// Provider-specific source type (for example a winget source type GUID/name).
    #[serde(rename = "type")]
    pub kind: String,
    /// Provider-specific source argument (URL, path, or similar), when present.
    pub argument: Option<String>,
    /// `true` when the source was explicitly configured by the user (winget `Explicit` flag).
    pub explicit: bool,
}

/// Information about a healthy/ready provider, returned inside [`ProviderStatus::Ready`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderInfo {
    /// Provider identifier.
    pub id: ProviderId,
    /// Human-readable provider name.
    pub name: String,
    /// Version of the underlying engine (for winget, the winget/COM version), when known.
    pub version: Option<String>,
    /// Availability of the companion CLI, when the provider can report it (`None` = not applicable).
    pub cli_available: Option<bool>,
}

/// Health state of a provider.
///
/// Internally tagged with `state` for convenient IPC serialization:
/// `{"state":"checking"}`, `{"state":"ready","id":...,"name":...,...}`,
/// `{"state":"degraded","reason":...,"details":...}`,
/// `{"state":"unavailable","reason":...,"details":...}`.
///
/// `reason` is a short stable-ish reason (ideally a machine-friendly slug such as
/// `com_activation_failed` or `no_connected_sources`), `details` holds verbose diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ProviderStatus {
    /// Health check is in progress (initial state).
    Checking,
    /// Provider is fully usable.
    Ready(ProviderInfo),
    /// Provider works partially (for example COM is up but no source is connected, or
    /// CLI fallback is active).
    Degraded {
        /// Short reason slug.
        reason: String,
        /// Optional verbose diagnostics.
        details: Option<String>,
    },
    /// Provider cannot be used.
    Unavailable {
        /// Short reason slug.
        reason: String,
        /// Optional verbose diagnostics.
        details: Option<String>,
    },
}

impl ProviderStatus {
    /// `true` for [`ProviderStatus::Ready`].
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }

    /// `true` for [`ProviderStatus::Checking`].
    pub fn is_checking(&self) -> bool {
        matches!(self, Self::Checking)
    }
}

/// Result of a provider export (`PackageProvider::export`).
///
/// The payload is provider-specific and kept untouched, so it can be previewed/planned by
/// the runtime and re-exported without loss. `format` identifies the schema of `raw_json`
/// (for winget, something like `"winget.export.v1"`); `raw_json` is typically the parsed
/// JSON document produced by the provider (winget: `{"Sources": [...], "Packages": [...]}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportDoc {
    /// Provider that produced the document.
    pub provider: ProviderId,
    /// Schema/format identifier of `raw_json`.
    pub format: String,
    /// Untouched provider payload.
    pub raw_json: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package() -> PackageRef {
        PackageRef::new(ProviderId::new("winget").unwrap(), "Git.Git").with_source("winget")
    }

    #[test]
    fn capabilities_default_is_none() {
        let none = Capabilities::none();
        assert_eq!(none, Capabilities::default());
        assert_eq!(
            none,
            Capabilities {
                search: false,
                details: false,
                install: false,
                uninstall: false,
                upgrade: false,
                pinning: false,
                export_import: false,
                source_management: false,
                rich_progress: false,
            }
        );
        let all = Capabilities::all();
        assert!(all.search && all.details && all.install && all.uninstall && all.upgrade);
        assert!(all.pinning && all.export_import && all.source_management && all.rich_progress);
        assert_ne!(all, none);

        let json = serde_json::to_value(all).unwrap();
        assert_eq!(json["export_import"], true);
        let back: Capabilities = serde_json::from_value(json).unwrap();
        assert_eq!(back, all);
    }

    #[test]
    fn scope_mode_and_pin_serde() {
        assert_eq!(InstallScope::default(), InstallScope::Any);
        assert_eq!(InstallMode::default(), InstallMode::Default);
        assert_eq!(InstallScopeInfo::default(), InstallScopeInfo::Unknown);

        assert_eq!(
            serde_json::to_string(&InstallScope::Machine).unwrap(),
            "\"machine\""
        );
        assert_eq!(
            serde_json::to_string(&InstallMode::Silent).unwrap(),
            "\"silent\""
        );
        assert_eq!(
            serde_json::to_string(&InstallScopeInfo::User).unwrap(),
            "\"user\""
        );
        assert_eq!(
            serde_json::to_string(&PinPolicy::PinningToVersion).unwrap(),
            "\"pinning_to_version\""
        );
        let back: PinPolicy = serde_json::from_str("\"unpinning\"").unwrap();
        assert_eq!(back, PinPolicy::Unpinning);
    }

    #[test]
    fn provider_status_serialization_is_tagged_by_state() {
        let info = ProviderInfo {
            id: ProviderId::new("winget").unwrap(),
            name: "Windows Package Manager".into(),
            version: Some("1.9.25180".into()),
            cli_available: Some(true),
        };

        let checking = serde_json::to_value(ProviderStatus::Checking).unwrap();
        assert_eq!(checking, serde_json::json!({"state": "checking"}));

        let ready = serde_json::to_value(ProviderStatus::Ready(info.clone())).unwrap();
        assert_eq!(
            ready,
            serde_json::json!({
                "state": "ready",
                "id": "winget",
                "name": "Windows Package Manager",
                "version": "1.9.25180",
                "cli_available": true
            })
        );

        let degraded = serde_json::to_value(ProviderStatus::Degraded {
            reason: "no_connected_sources".into(),
            details: Some("winget source list is empty".into()),
        })
        .unwrap();
        assert_eq!(
            degraded,
            serde_json::json!({
                "state": "degraded",
                "reason": "no_connected_sources",
                "details": "winget source list is empty"
            })
        );

        let unavailable = serde_json::to_value(ProviderStatus::Unavailable {
            reason: "winget_not_found".into(),
            details: None,
        })
        .unwrap();
        assert_eq!(
            unavailable,
            serde_json::json!({"state": "unavailable", "reason": "winget_not_found", "details": null})
        );

        for status in [
            ProviderStatus::Checking,
            ProviderStatus::Ready(info),
            ProviderStatus::Degraded {
                reason: "partial".into(),
                details: None,
            },
            ProviderStatus::Unavailable {
                reason: "missing".into(),
                details: Some("COM activation failed".into()),
            },
        ] {
            let json = serde_json::to_string(&status).unwrap();
            let back: ProviderStatus = serde_json::from_str(&json).unwrap();
            assert_eq!(back, status);
        }

        let ready: ProviderStatus = serde_json::from_value(serde_json::json!({
            "state": "ready",
            "id": "fake",
            "name": "Fake",
            "version": null,
            "cli_available": null
        }))
        .unwrap();
        assert!(ready.is_ready());
        assert!(!ready.is_checking());
        assert!(ProviderStatus::Checking.is_checking());
        assert!(!ProviderStatus::Checking.is_ready());
    }

    #[test]
    fn package_models_roundtrip() {
        let summary = PackageSummary {
            package: package(),
            name: "Git".into(),
            publisher: Some("The Git Development Community".into()),
            latest_version: Some(Version::new("2.47.1")),
            summary: Some("Distributed version control system".into()),
            icon_url: Some("https://example.invalid/git.png".into()),
        };
        let json = serde_json::to_string(&summary).unwrap();
        let back: PackageSummary = serde_json::from_str(&json).unwrap();
        assert_eq!(back, summary);

        let details = PackageDetails {
            package: package(),
            name: "Git".into(),
            publisher: Some("The Git Development Community".into()),
            description: Some("Full description".into()),
            homepage: Some("https://git-scm.com".into()),
            license: Some("GPL-2.0".into()),
            license_url: Some("https://git-scm.com/about/free-and-open-source".into()),
            latest_version: Some(Version::new("2.47.1")),
            versions: vec![Version::new("2.47.1"), Version::new("2.47.0")],
            installer_types: vec!["exe".into(), "msi".into()],
            tags: vec!["vcs".into()],
            icon_url: None,
        };
        let json = serde_json::to_string(&details).unwrap();
        let back: PackageDetails = serde_json::from_str(&json).unwrap();
        assert_eq!(back, details);

        let installed = InstalledPackage {
            package: package(),
            name: "Git".into(),
            publisher: Some("The Git Development Community".into()),
            installed_version: Version::new("2.46.0"),
            scope: InstallScopeInfo::Machine,
        };
        let json = serde_json::to_string(&installed).unwrap();
        let back: InstalledPackage = serde_json::from_str(&json).unwrap();
        assert_eq!(back, installed);

        let upgrade = UpgradeCandidate {
            package: package(),
            name: "Git".into(),
            publisher: Some("The Git Development Community".into()),
            installed_version: Version::new("2.46.0"),
            available_version: Version::new("2.47.1"),
            scope: InstallScopeInfo::Machine,
        };
        let json = serde_json::to_string(&upgrade).unwrap();
        let back: UpgradeCandidate = serde_json::from_str(&json).unwrap();
        assert_eq!(back, upgrade);

        let result = SearchResult {
            hits: vec![summary],
            truncated: true,
        };
        let json = serde_json::to_string(&result).unwrap();
        let back: SearchResult = serde_json::from_str(&json).unwrap();
        assert_eq!(back, result);
    }

    #[test]
    fn source_info_and_export_doc_roundtrip() {
        let source = SourceInfo {
            id: "winget".into(),
            name: "winget".into(),
            kind: "Microsoft.PreIndexed.Package".into(),
            argument: Some("https://cdn.winget.microsoft.com/cache".into()),
            explicit: false,
        };
        let json = serde_json::to_value(&source).unwrap();
        assert_eq!(json["type"], "Microsoft.PreIndexed.Package");
        let back: SourceInfo = serde_json::from_value(json).unwrap();
        assert_eq!(back, source);

        let doc = ExportDoc {
            provider: ProviderId::new("winget").unwrap(),
            format: "winget.export.v1".into(),
            raw_json: serde_json::json!({
                "Sources": ["winget"],
                "Packages": [{"PackageIdentifier": "Git.Git"}]
            }),
        };
        let json = serde_json::to_string(&doc).unwrap();
        let back: ExportDoc = serde_json::from_str(&json).unwrap();
        assert_eq!(back, doc);
    }
}
