//! Runtime-level error type ([`AppError`]) shared by every service in this crate.
//!
//! [`AppError`] is the error type returned by [`crate::AppService`] and its components.
//! It wraps [`ProviderError`] and adds runtime concerns (missing jobs/batches/providers,
//! conflicts between active jobs, persistence failures, shutdown). The desktop/IPC layer
//! maps it to its own `ApiError { code, message, retryable, details }`.

use wingui_core::{BatchId, JobId, ProviderError, ProviderId};

/// Top-level error returned by runtime APIs.
///
/// `From<ProviderError>` maps validation/conflict errors to the dedicated
/// [`AppError::InvalidRequest`] / [`AppError::Conflict`] variants so callers get a
/// uniform classification; every other provider error stays wrapped in
/// [`AppError::Provider`].
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// A provider operation failed.
    #[error(transparent)]
    Provider(ProviderError),

    /// No job with the given id exists.
    #[error("job not found: {0}")]
    JobNotFound(JobId),

    /// No batch with the given id exists.
    #[error("batch not found: {0}")]
    BatchNotFound(BatchId),

    /// No provider with the given id is registered.
    #[error("provider not found: {0}")]
    ProviderNotFound(ProviderId),

    /// The operation conflicts with an active job or with existing state.
    #[error("conflict: {0}")]
    Conflict(String),

    /// The request or settings value failed validation.
    #[error("invalid request: {0}")]
    InvalidRequest(String),

    /// There is nothing to upgrade (no candidates after filtering).
    #[error("no upgrades available for provider {0}")]
    NoUpgrades(ProviderId),

    /// The job cannot be retried (not failed, or its error is not retryable).
    #[error("job cannot be retried: {0}")]
    NotRetryable(String),

    /// Persistence (SQLite) failure.
    #[error("storage error: {0}")]
    Storage(String),

    /// Filesystem I/O failure.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON (de)serialization failure.
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// The operation is not supported by the runtime in its current configuration.
    #[error("unsupported: {0}")]
    Unsupported(String),

    /// The service has been shut down and no longer accepts mutations.
    #[error("service is shut down")]
    Shutdown,
}

impl AppError {
    /// Stable machine-readable error code (for `ApiError.code` in the IPC layer).
    ///
    /// Provider errors keep [`ProviderError::code`]; runtime errors use their own
    /// `snake_case` codes. In particular codes are never localized and must not be
    /// parsed from `Display` output.
    pub fn code(&self) -> &str {
        match self {
            Self::Provider(error) => error.code(),
            Self::JobNotFound(_) => "job_not_found",
            Self::BatchNotFound(_) => "batch_not_found",
            Self::ProviderNotFound(_) => "provider_not_found",
            Self::Conflict(_) => "conflict",
            Self::InvalidRequest(_) => "invalid_request",
            Self::NoUpgrades(_) => "no_upgrades",
            Self::NotRetryable(_) => "not_retryable",
            Self::Storage(_) => "storage_error",
            Self::Io(_) => "io_error",
            Self::Serialization(_) => "serialization_error",
            Self::Unsupported(_) => "unsupported",
            Self::Shutdown => "shutdown",
        }
    }

    /// Whether retrying the same call may succeed without user action.
    ///
    /// Only wrapped transient [`ProviderError`]s are retryable; runtime/validation
    /// errors are not.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Provider(error) => error.is_retryable(),
            _ => false,
        }
    }

    /// Structured diagnostics for the IPC layer (`ApiError.details`).
    ///
    /// For wrapped provider errors this is the serialized [`ProviderError`] (for example
    /// `{"requires_elevation": {"package": ...}}`); runtime errors have no details.
    pub fn details(&self) -> Option<serde_json::Value> {
        match self {
            Self::Provider(error) => serde_json::to_value(error).ok(),
            _ => None,
        }
    }
}

impl From<ProviderError> for AppError {
    fn from(error: ProviderError) -> Self {
        match error {
            ProviderError::InvalidRequest(message) => Self::InvalidRequest(message),
            ProviderError::Conflict { message } => Self::Conflict(message),
            other => Self::Provider(other),
        }
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_retryability_are_stable() {
        let invalid: AppError = ProviderError::invalid_request("bad").into();
        assert!(matches!(invalid, AppError::InvalidRequest(_)));
        assert_eq!(invalid.code(), "invalid_request");
        assert!(!invalid.is_retryable());

        let conflict: AppError = ProviderError::Conflict {
            message: "busy".into(),
        }
        .into();
        assert!(matches!(conflict, AppError::Conflict(_)));
        assert_eq!(conflict.code(), "conflict");
        assert!(!conflict.is_retryable());

        let download: AppError = ProviderError::Download {
            message: "reset".into(),
            url: None,
            hresult: None,
        }
        .into();
        assert!(matches!(download, AppError::Provider(_)));
        assert_eq!(download.code(), "download_failed");
        assert!(download.is_retryable());
        assert_eq!(download.details().unwrap()["download"]["message"], "reset");
        assert!(conflict.details().is_none());

        let not_found = AppError::JobNotFound(JobId::new_v7());
        assert_eq!(not_found.code(), "job_not_found");
        assert!(!not_found.is_retryable());

        let storage: AppError = rusqlite::Error::InvalidQuery.into();
        assert_eq!(storage.code(), "storage_error");

        let io: AppError = std::io::Error::other("boom").into();
        assert_eq!(io.code(), "io_error");

        let serialization: AppError = serde_json::from_str::<u32>("nope").unwrap_err().into();
        assert_eq!(serialization.code(), "serialization_error");

        let provider = ProviderId::new("fake").unwrap();
        assert_eq!(AppError::NoUpgrades(provider).code(), "no_upgrades");
        assert_eq!(AppError::Shutdown.code(), "shutdown");
        assert_eq!(AppError::Unsupported("x".into()).code(), "unsupported");
        assert_eq!(AppError::NotRetryable("x".into()).code(), "not_retryable");
        assert_eq!(AppError::Conflict("x".into()).code(), "conflict");
        assert_eq!(
            AppError::BatchNotFound(BatchId::new_v7()).code(),
            "batch_not_found"
        );
        assert_eq!(
            AppError::InvalidRequest("x".into()).code(),
            "invalid_request"
        );
    }
}
