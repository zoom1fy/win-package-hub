//! Typed errors returned by the winget COM client.

/// Errors produced by [`crate::WingetClient`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WingetError {
    /// A COM call failed with an `HRESULT`.
    #[error("COM call `{operation}` failed with HRESULT 0x{code:08X}: {message}")]
    Com {
        /// Logical name of the failing COM operation.
        operation: &'static str,
        /// `HRESULT` value (for example `0x80073D54`).
        code: i32,
        /// Message from `FormatMessage`/`IErrorInfo`, when available.
        message: String,
    },

    /// `PackageCatalogReference::Connect` returned a non-`Ok` status.
    #[error("catalog connection failed: {status_name} (status {status}, extended error {extended_code:?})")]
    CatalogConnect {
        /// Raw `ConnectResultStatus` value.
        status: i32,
        /// Human-readable status name.
        status_name: &'static str,
        /// `ConnectResult.ExtendedErrorCode`, when the server provided it.
        extended_code: Option<i32>,
    },

    /// `PackageCatalog::FindPackages` returned a non-`Ok` status.
    #[error(
        "package search failed: {status_name} (status {status}, extended error {extended_code:?})"
    )]
    FindPackages {
        /// Raw `FindPackagesResultStatus` value.
        status: i32,
        /// Human-readable status name.
        status_name: &'static str,
        /// `FindPackagesResult.ExtendedErrorCode`, when the server provided it.
        extended_code: Option<i32>,
    },

    /// The caller passed an argument that cannot be used.
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),

    /// No remote catalog is usable for automatic composite operations.
    #[error("no usable package sources are available (all sources are explicit or require agreement acceptance)")]
    NoUsableSources,

    /// A mutation referenced a source that is not configured in winget.
    #[error("winget source `{0}` was not found")]
    SourceNotFound(String),

    /// No package with the requested id was found in the selected catalog(s).
    #[error("package `{id}` was not found (source: {requested_source:?})")]
    PackageNotFound {
        /// Requested package id.
        id: String,
        /// Requested source name/id, if any.
        requested_source: Option<String>,
    },

    /// The package is not installed, so it cannot be uninstalled or upgraded.
    #[error("package `{id}` is not installed")]
    PackageNotInstalled {
        /// Requested package id.
        id: String,
    },

    /// The requested exact package version is not offered by the package.
    #[error("version `{version}` of package `{id}` is not available")]
    VersionNotFound {
        /// Package id.
        id: String,
        /// Requested version string.
        version: String,
    },

    /// The operation log directory or path could not be prepared.
    #[error("failed to prepare operation log path `{path}`: {reason}")]
    LogPath {
        /// Requested log path.
        path: String,
        /// Underlying I/O error description.
        reason: String,
    },

    /// The dedicated COM worker thread could not be started or has stopped.
    #[error("winget COM worker is unavailable: {0}")]
    WorkerUnavailable(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn com_error_is_formatted_with_hex_code() {
        let err = WingetError::Com {
            operation: "CoCreateInstance(PackageManager)",
            code: 0x8007_3D54u32 as i32,
            message: "no proxy".to_owned(),
        };
        let text = err.to_string();
        assert!(text.contains("CoCreateInstance(PackageManager)"), "{text}");
        assert!(text.contains("0x80073D54"), "{text}");
        assert!(text.contains("no proxy"), "{text}");
    }

    #[test]
    fn status_error_mentions_status_name_and_extended_code() {
        let err = WingetError::FindPackages {
            status: 1,
            status_name: "BlockedByPolicy",
            extended_code: Some(0x8007_0005u32 as i32),
        };
        let text = err.to_string();
        assert!(text.contains("BlockedByPolicy"), "{text}");
        assert!(text.contains("Some(-2147024891)"), "{text}");
    }
}
