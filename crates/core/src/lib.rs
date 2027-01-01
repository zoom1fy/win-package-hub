//! Domain contract of `win-package-hub`: provider-independent models, validated requests,
//! typed errors, operation context and the [`PackageProvider`] trait.
//!
//! This crate performs no IO, knows nothing about Tauri, COM or Windows APIs, and is
//! shared by the runtime, the winget provider, the testkit and the desktop adapter.
//!
//! # Conventions
//!
//! * **Identifiers** — [`ProviderId`], [`JobId`] and [`BatchId`] are newtypes; JSON uses
//!   plain strings (UUIDs hyphenated, lowercase). [`Timestamp`] is `chrono::DateTime<Utc>`
//!   and serializes as RFC 3339 with a `Z` suffix.
//! * **Versions** — [`Version`] is an opaque string (not semver) with exact equality only
//!   and no ordering; see its documentation.
//! * **Validation** — [`PackageRef`], all request types and [`SearchQuery`] validate their
//!   contents in `validate()` and again on deserialization. Failures are always
//!   [`ProviderError::InvalidRequest`]. Limits are exported as constants ([`MAX_ID_LEN`],
//!   [`MAX_SEARCH_LIMIT`], ...).
//! * **JSON** — enum variants use `snake_case`; struct fields keep Rust `snake_case`
//!   names; [`ProviderStatus`] is tagged by `state`, [`ProgressEvent`] is adjacently
//!   tagged by `kind`/`data`. Core is the domain layer; TS-facing camelCase DTOs belong
//!   to the desktop adapter.
//! * **Errors** — [`ProviderError::code`] returns stable provider-agnostic codes;
//!   [`ProviderError::is_retryable`] marks only transient failures. The IPC layer may
//!   namespace codes as `<provider>.<code>`.
//! * **Mutations** — every mutating [`PackageProvider`] method receives an [`OpCtx`]
//!   (job id, cancellation token, progress sender, [`LogSink`]) by value and returns an
//!   [`OpOutcome`].
//!
//! # Not in this revision
//!
//! Source management methods (add/remove/refresh) are reserved for T5.1; only the
//! read-only [`PackageProvider::sources`] listing, the [`Capabilities::source_management`]
//! flag and the [`SourceInfo`] model exist here.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod error;
mod ids;
mod model;
mod op;
mod provider;
mod request;
mod validate;

pub use error::{AgreementKind, ProviderError};
pub use ids::{BatchId, JobId, PackageRef, ProviderId, Timestamp, Version};
pub use model::{
    Capabilities, ExportDoc, InstallMode, InstallScope, InstallScopeInfo, InstalledPackage,
    PackageDetails, PackageSummary, PinPolicy, ProviderInfo, ProviderStatus, SearchResult,
    SourceInfo, UpgradeCandidate,
};
pub use op::{
    LogLine, LogSink, LogStream, LogWriter, MemoryLog, NoopLog, OpCtx, OpOutcome, Phase,
    ProgressEvent, ProgressSender, DEFAULT_LOG_LINES,
};
pub use provider::PackageProvider;
pub use request::{InstallRequest, SearchQuery, SetPinRequest, UninstallRequest, UpgradeRequest};
pub use validate::{
    DEFAULT_SEARCH_LIMIT, MAX_ID_LEN, MAX_INSTALL_LOCATION_LEN, MAX_SEARCH_LIMIT,
    MAX_SEARCH_TEXT_LEN, MAX_SOURCE_LEN, MAX_VERSION_LEN, MIN_SEARCH_LIMIT,
};
