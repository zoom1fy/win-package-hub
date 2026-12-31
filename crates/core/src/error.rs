//! Typed provider errors shared by all providers and the runtime.

use std::fmt;

use serde::Serialize;
use thiserror::Error;

use crate::ids::{PackageRef, Version};

/// Kinds of license agreements a provider may require before an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgreementKind {
    /// Agreements attached to a package manifest (winget: package agreements).
    Package,
    /// Agreements attached to a source (winget: source agreements).
    Source,
}

impl AgreementKind {
    /// Stable machine-readable name (`"package"` or `"source"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Package => "package",
            Self::Source => "source",
        }
    }
}

impl fmt::Display for AgreementKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned by [`crate::PackageProvider`] operations.
///
/// # Codes
///
/// [`ProviderError::code`] returns a stable, provider-agnostic `snake_case` string
/// (without a provider prefix). The desktop/IPC layer may namespace it as
/// `<provider>.<code>` (for example `winget.requires_elevation`); the names below are the
/// contract and must not be renamed casually:
///
/// | Variant | Code |
/// |---|---|
/// | `Unavailable` | `unavailable` |
/// | `Unsupported` | `unsupported` |
/// | `NotFound` | `not_found` |
/// | `AlreadyInstalled` | `already_installed` |
/// | `AgreementsRequired` | `agreements_required` |
/// | `RequiresElevation` | `requires_elevation` |
/// | `BlockedByPolicy` | `blocked_by_policy` |
/// | `NoApplicableInstaller` | `no_applicable_installer` |
/// | `NoApplicableUpgrade` | `no_applicable_upgrade` |
/// | `Download` | `download_failed` |
/// | `InstallerFailed` | `installer_failed` |
/// | `Cancelled` | `cancelled` |
/// | `Timeout` | `timeout` |
/// | `Protocol` | `protocol_error` |
/// | `InvalidRequest` | `invalid_request` |
/// | `Conflict` | `conflict` |
///
/// # Serialization
///
/// The error derives `Serialize` (externally tagged, `snake_case` variant names) for
/// diagnostics and transport. It intentionally does not implement `Deserialize`:
/// `Unsupported` and `Timeout` borrow `&'static str`, and errors are always constructed
/// by providers, never parsed from untrusted input.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderError {
    /// The provider backend is not usable at all (not installed, COM activation failed).
    #[error("provider unavailable: {reason}")]
    Unavailable {
        /// Short machine-oriented reason (for example `winget_not_found`).
        reason: String,
        /// Optional verbose diagnostic text.
        details: Option<String>,
    },
    /// The provider does not implement the requested operation.
    #[error("unsupported operation: {0}")]
    Unsupported(&'static str),
    /// The package does not exist in the provider's sources.
    #[error("package not found: {package}")]
    NotFound {
        /// Package that was not found.
        package: PackageRef,
    },
    /// The package is already installed.
    #[error("package already installed: {package}")]
    AlreadyInstalled {
        /// Package that is already installed.
        package: PackageRef,
        /// Installed version, when known.
        version: Option<Version>,
    },
    /// The user must accept package or source agreements and retry.
    #[error("{kind} agreements not accepted")]
    AgreementsRequired {
        /// Which agreements are required.
        kind: AgreementKind,
        /// Package in question, for [`AgreementKind::Package`].
        package: Option<PackageRef>,
        /// Source id, for [`AgreementKind::Source`].
        source_id: Option<String>,
    },
    /// The operation needs administrator rights.
    ///
    /// Never retried automatically: the UI offers "retry as administrator", which routes
    /// the request through the elevated helper.
    #[error("elevation (administrator) is required")]
    RequiresElevation {
        /// Package that needs elevation, when known.
        package: Option<PackageRef>,
    },
    /// The operation was blocked by policy (winget or group policy).
    #[error("operation blocked by policy")]
    BlockedByPolicy {
        /// Optional diagnostic details from the provider.
        details: Option<String>,
    },
    /// No installer in the manifest is applicable to this machine.
    #[error("no applicable installer for {package}")]
    NoApplicableInstaller {
        /// Package without a suitable installer.
        package: PackageRef,
        /// Optional diagnostic details from the provider.
        details: Option<String>,
    },
    /// No applicable upgrade was found for the package.
    #[error("no applicable upgrade for {package}")]
    NoApplicableUpgrade {
        /// Package without an applicable upgrade.
        package: PackageRef,
        /// Optional diagnostic details from the provider.
        details: Option<String>,
    },
    /// Downloading the installer payload failed.
    #[error("download failed: {message}")]
    Download {
        /// Human-readable failure description.
        message: String,
        /// Download URL, when known.
        url: Option<String>,
        /// HRESULT reported by the backend, when available.
        hresult: Option<i32>,
    },
    /// The installer or uninstaller ran and failed.
    #[error("installer failed: {message}")]
    InstallerFailed {
        /// HRESULT reported by the backend, when available.
        hresult: Option<i32>,
        /// Installer process exit code, when available.
        exit_code: Option<u32>,
        /// Human-readable failure description.
        message: String,
    },
    /// The operation was cancelled via [`crate::OpCtx::cancel`].
    #[error("operation cancelled")]
    Cancelled,
    /// The operation exceeded its time limit.
    #[error("operation `{operation}` timed out")]
    Timeout {
        /// Name of the operation that timed out (for example `status` or `search`).
        operation: &'static str,
    },
    /// The provider violated its protocol or returned an unexpected response.
    #[error("protocol error: {message}")]
    Protocol {
        /// Human-readable description of the protocol violation.
        message: String,
        /// Optional verbose diagnostic text.
        details: Option<String>,
    },
    /// The request or query failed validation.
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    /// The operation conflicts with another operation or with machine state.
    #[error("conflict: {message}")]
    Conflict {
        /// Human-readable description of the conflict.
        message: String,
    },
}

impl ProviderError {
    /// Stable, provider-agnostic machine-readable error code (see the type-level table).
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unavailable { .. } => "unavailable",
            Self::Unsupported(_) => "unsupported",
            Self::NotFound { .. } => "not_found",
            Self::AlreadyInstalled { .. } => "already_installed",
            Self::AgreementsRequired { .. } => "agreements_required",
            Self::RequiresElevation { .. } => "requires_elevation",
            Self::BlockedByPolicy { .. } => "blocked_by_policy",
            Self::NoApplicableInstaller { .. } => "no_applicable_installer",
            Self::NoApplicableUpgrade { .. } => "no_applicable_upgrade",
            Self::Download { .. } => "download_failed",
            Self::InstallerFailed { .. } => "installer_failed",
            Self::Cancelled => "cancelled",
            Self::Timeout { .. } => "timeout",
            Self::Protocol { .. } => "protocol_error",
            Self::InvalidRequest(_) => "invalid_request",
            Self::Conflict { .. } => "conflict",
        }
    }

    /// Whether retrying the same request may succeed without any user action.
    ///
    /// Only transient failures are retryable: [`ProviderError::Download`],
    /// [`ProviderError::Timeout`], [`ProviderError::Protocol`] and
    /// [`ProviderError::Conflict`]. In particular [`ProviderError::RequiresElevation`]
    /// is **not** retryable (the UI offers an explicit admin retry instead), and
    /// agreement/policy/not-found/installer failures need a different request.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Download { .. }
                | Self::Timeout { .. }
                | Self::Protocol { .. }
                | Self::Conflict { .. }
        )
    }

    /// Convenience constructor for [`ProviderError::Unavailable`] without details.
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self::Unavailable {
            reason: reason.into(),
            details: None,
        }
    }

    /// Convenience constructor for [`ProviderError::InvalidRequest`].
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::InvalidRequest(message.into())
    }

    /// Convenience constructor for [`ProviderError::Protocol`] without details.
    pub fn protocol(message: impl Into<String>) -> Self {
        Self::Protocol {
            message: message.into(),
            details: None,
        }
    }

    /// Convenience constructor for [`ProviderError::Timeout`].
    pub fn timeout(operation: &'static str) -> Self {
        Self::Timeout { operation }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ProviderId;

    fn package() -> PackageRef {
        PackageRef::new(ProviderId::new("winget").unwrap(), "Git.Git")
    }

    #[test]
    fn codes_are_stable() {
        let cases: Vec<(ProviderError, &str)> = vec![
            (ProviderError::unavailable("no_com"), "unavailable"),
            (ProviderError::Unsupported("set_pin"), "unsupported"),
            (ProviderError::NotFound { package: package() }, "not_found"),
            (
                ProviderError::AlreadyInstalled {
                    package: package(),
                    version: None,
                },
                "already_installed",
            ),
            (
                ProviderError::AgreementsRequired {
                    kind: AgreementKind::Package,
                    package: Some(package()),
                    source_id: None,
                },
                "agreements_required",
            ),
            (
                ProviderError::RequiresElevation {
                    package: Some(package()),
                },
                "requires_elevation",
            ),
            (
                ProviderError::BlockedByPolicy { details: None },
                "blocked_by_policy",
            ),
            (
                ProviderError::NoApplicableInstaller {
                    package: package(),
                    details: None,
                },
                "no_applicable_installer",
            ),
            (
                ProviderError::NoApplicableUpgrade {
                    package: package(),
                    details: None,
                },
                "no_applicable_upgrade",
            ),
            (
                ProviderError::Download {
                    message: "reset".into(),
                    url: None,
                    hresult: None,
                },
                "download_failed",
            ),
            (
                ProviderError::InstallerFailed {
                    hresult: Some(-2147024891),
                    exit_code: Some(1603),
                    message: "fatal".into(),
                },
                "installer_failed",
            ),
            (ProviderError::Cancelled, "cancelled"),
            (ProviderError::timeout("search"), "timeout"),
            (ProviderError::protocol("bad frame"), "protocol_error"),
            (
                ProviderError::invalid_request("empty id"),
                "invalid_request",
            ),
            (
                ProviderError::Conflict {
                    message: "another operation in progress".into(),
                },
                "conflict",
            ),
        ];
        for (error, expected) in &cases {
            assert_eq!(error.code(), *expected);
            assert!(!error.to_string().is_empty());
        }
        // Every code is unique.
        let mut codes: Vec<&str> = cases.iter().map(|(_, code)| *code).collect();
        codes.sort_unstable();
        let count = codes.len();
        codes.dedup();
        assert_eq!(codes.len(), count);
    }

    #[test]
    fn retryable_classification() {
        let retryable = [
            ProviderError::Download {
                message: "reset".into(),
                url: None,
                hresult: None,
            },
            ProviderError::timeout("install"),
            ProviderError::protocol("bad frame"),
            ProviderError::Conflict {
                message: "busy".into(),
            },
        ];
        for error in &retryable {
            assert!(error.is_retryable(), "{error:?} should be retryable");
        }

        let non_retryable = [
            ProviderError::unavailable("no_com"),
            ProviderError::Unsupported("export"),
            ProviderError::NotFound { package: package() },
            ProviderError::AlreadyInstalled {
                package: package(),
                version: None,
            },
            ProviderError::AgreementsRequired {
                kind: AgreementKind::Source,
                package: None,
                source_id: Some("msstore".into()),
            },
            ProviderError::RequiresElevation { package: None },
            ProviderError::BlockedByPolicy { details: None },
            ProviderError::NoApplicableInstaller {
                package: package(),
                details: None,
            },
            ProviderError::NoApplicableUpgrade {
                package: package(),
                details: None,
            },
            ProviderError::InstallerFailed {
                hresult: None,
                exit_code: Some(1603),
                message: "fatal".into(),
            },
            ProviderError::Cancelled,
            ProviderError::invalid_request("bad"),
        ];
        for error in &non_retryable {
            assert!(!error.is_retryable(), "{error:?} should not be retryable");
        }
    }

    #[test]
    fn agreement_kind_display_and_serde() {
        assert_eq!(AgreementKind::Package.to_string(), "package");
        assert_eq!(AgreementKind::Source.to_string(), "source");
        let json = serde_json::to_string(&AgreementKind::Source).unwrap();
        assert_eq!(json, "\"source\"");
        let back: AgreementKind = serde_json::from_str(&json).unwrap();
        assert_eq!(back, AgreementKind::Source);
    }

    #[test]
    fn error_serializes_with_snake_case_variants() {
        let error = ProviderError::InstallerFailed {
            hresult: Some(-2147024891),
            exit_code: Some(1603),
            message: "fatal".into(),
        };
        let json = serde_json::to_value(&error).unwrap();
        assert_eq!(json["installer_failed"]["exit_code"], 1603);
        assert_eq!(json["installer_failed"]["message"], "fatal");

        let unsupported = serde_json::to_value(ProviderError::Unsupported("set_pin")).unwrap();
        assert_eq!(unsupported, serde_json::json!({"unsupported": "set_pin"}));
    }
}
