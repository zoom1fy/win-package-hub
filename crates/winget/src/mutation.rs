//! Public request/response types and execution context for winget mutations
//! (`install`, `uninstall`, `upgrade`).
//!
//! This module is deliberately independent of the generated COM bindings: the
//! public API exposes plain Rust data types and status codes.

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Installation or uninstallation scope.
///
/// `Machine` maps to the COM `System` scope and normally requires elevation
/// (in `win-package-hub` it is executed by the elevated helper, not by the UI process).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MutationScope {
    /// Let winget pick the default scope (COM `Any`).
    #[default]
    Any,
    /// Per-user installation scope.
    User,
    /// Machine-wide installation scope (COM `System`).
    Machine,
}

/// How installer/uninstaller processes are run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MutationMode {
    /// Use the package manifest default (COM `Default`).
    #[default]
    Default,
    /// Pass silent flags to the installer (COM `Silent`).
    Silent,
    /// Show installer UI when supported (COM `Interactive`).
    Interactive,
}

/// Options for [`crate::WingetClient::install`] and [`crate::WingetClient::upgrade`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MutationOptions {
    /// Exact package version to install/upgrade to (`PackageVersionId`); `None` means the
    /// winget default (latest applicable).
    pub version: Option<String>,
    /// Install scope passed as `InstallOptions.PackageInstallScope`.
    pub scope: MutationScope,
    /// Installer mode passed as `InstallOptions.PackageInstallMode`.
    pub mode: MutationMode,
    /// Optional `InstallOptions.PreferredInstallLocation`.
    pub install_location: Option<String>,
    /// Value for `InstallOptions.AcceptPackageAgreements` (default `false`).
    pub accept_package_agreements: bool,
    /// Value for `InstallOptions.SkipDependencies` (default `false`).
    pub skip_dependencies: bool,
    /// Explicit path for `InstallOptions.LogOutputPath`. When `None`, the client uses
    /// `%TEMP%\win-package-hub-poc-logs\<id>-<timestamp>-<seq>.log` and creates the directory.
    pub log_path: Option<PathBuf>,
    /// Explicit JSON object for `InstallOptions.CorrelationData` (for example
    /// `{"job_id":"..."}`). When `None`, the client generates `{"job_id":"poc-<uuid v7>"}`.
    /// Invalid JSON is rejected with [`crate::WingetError::InvalidArgument`].
    pub correlation_data: Option<String>,
}

/// Options for [`crate::WingetClient::uninstall`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UninstallOptions {
    /// Uninstall scope passed as `UninstallOptions.PackageUninstallScope` when not `Any`.
    pub scope: MutationScope,
    /// Uninstaller mode passed as `UninstallOptions.PackageUninstallMode`.
    pub mode: MutationMode,
    /// Explicit path for `UninstallOptions.LogOutputPath`; `None` uses the same default
    /// location as [`MutationOptions::log_path`].
    pub log_path: Option<PathBuf>,
    /// Explicit JSON object for `UninstallOptions.CorrelationData`; `None` generates one.
    pub correlation_data: Option<String>,
}

/// Phase of an install or uninstall operation reported by winget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationPhase {
    /// Operation is queued (not started yet).
    Queued,
    /// Payload is being downloaded (install/upgrade only).
    Downloading,
    /// Installer is running.
    Installing,
    /// Post-install steps are running.
    PostInstall,
    /// Operation finished (terminal progress state).
    Finished,
    /// Uninstaller is running.
    Uninstalling,
    /// Post-uninstall steps are running.
    PostUninstall,
    /// Unrecognized raw state value from a newer winget build.
    Unknown(i32),
}

impl MutationPhase {
    /// Maps `PackageInstallProgressState` (`InstallProgress.State`) to a phase.
    pub const fn from_install_state(raw: i32) -> Self {
        match raw {
            0 => Self::Queued,
            1 => Self::Downloading,
            2 => Self::Installing,
            3 => Self::PostInstall,
            4 => Self::Finished,
            _ => Self::Unknown(raw),
        }
    }

    /// Maps `PackageUninstallProgressState` (`UninstallProgress.State`) to a phase.
    pub const fn from_uninstall_state(raw: i32) -> Self {
        match raw {
            0 => Self::Queued,
            1 => Self::Uninstalling,
            2 => Self::PostUninstall,
            3 => Self::Finished,
            _ => Self::Unknown(raw),
        }
    }

    /// Stable short name of the phase.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Downloading => "Downloading",
            Self::Installing => "Installing",
            Self::PostInstall => "PostInstall",
            Self::Finished => "Finished",
            Self::Uninstalling => "Uninstalling",
            Self::PostUninstall => "PostUninstall",
            Self::Unknown(_) => "Unknown",
        }
    }
}

impl fmt::Display for MutationPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(raw) => write!(f, "Unknown({raw})"),
            other => f.write_str(other.as_str()),
        }
    }
}

/// Progress snapshot delivered while an install/uninstall/upgrade is running.
///
/// Progress callbacks are invoked from a COM/RPC callback thread while the operation is in
/// flight; callbacks must be cheap and thread-safe. For uninstall operations the download
/// fields are zero and `install_fraction` carries `UninstallProgress.UninstallationProgress`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MutationProgress {
    /// Human-friendly phase derived from the raw progress state.
    pub phase: MutationPhase,
    /// Raw `PackageInstallProgressState`/`PackageUninstallProgressState` value.
    pub raw_state: i32,
    /// Bytes downloaded so far.
    pub bytes_downloaded: u64,
    /// Total bytes required for the download (0 when unknown/not applicable).
    pub bytes_required: u64,
    /// Download progress as reported by winget (0.0..=1.0).
    pub download_fraction: f64,
    /// Install (or uninstall) progress as reported by winget (0.0..=1.0).
    pub install_fraction: f64,
}

/// Result status of a mutation, mapped from `InstallResultStatus` or
/// `UninstallResultStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationStatus {
    /// Operation completed successfully.
    Success,
    /// Operation was blocked by policy.
    BlockedByPolicy,
    /// Catalog error while resolving/processing the package.
    CatalogError,
    /// Internal winget error.
    InternalError,
    /// Invalid options were passed to winget.
    InvalidOptions,
    /// Download failed.
    DownloadError,
    /// Installer failed (install/upgrade).
    InstallError,
    /// Uninstaller failed (uninstall only).
    UninstallError,
    /// Manifest could not be processed.
    ManifestError,
    /// No applicable installer for the requested package/options.
    NoApplicableInstallers,
    /// No applicable upgrade for the installed package.
    NoApplicableUpgrade,
    /// Package agreements were not accepted (`AcceptPackageAgreements = false`).
    PackageAgreementsNotAccepted,
    /// The operation was cancelled through [`CancelToken`] before completion.
    Cancelled,
    /// Unrecognized status code from a newer winget build.
    Unknown(i32),
}

impl MutationStatus {
    /// Maps `InstallResultStatus` raw values (0..=10) to [`MutationStatus`].
    pub const fn from_install_status(raw: i32) -> Self {
        match raw {
            0 => Self::Success,
            1 => Self::BlockedByPolicy,
            2 => Self::CatalogError,
            3 => Self::InternalError,
            4 => Self::InvalidOptions,
            5 => Self::DownloadError,
            6 => Self::InstallError,
            7 => Self::ManifestError,
            8 => Self::NoApplicableInstallers,
            9 => Self::NoApplicableUpgrade,
            10 => Self::PackageAgreementsNotAccepted,
            _ => Self::Unknown(raw),
        }
    }

    /// Maps `UninstallResultStatus` raw values (0..=6) to [`MutationStatus`].
    pub const fn from_uninstall_status(raw: i32) -> Self {
        match raw {
            0 => Self::Success,
            1 => Self::BlockedByPolicy,
            2 => Self::CatalogError,
            3 => Self::InternalError,
            4 => Self::InvalidOptions,
            5 => Self::UninstallError,
            6 => Self::ManifestError,
            _ => Self::Unknown(raw),
        }
    }

    /// Stable short name of the status.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "Success",
            Self::BlockedByPolicy => "BlockedByPolicy",
            Self::CatalogError => "CatalogError",
            Self::InternalError => "InternalError",
            Self::InvalidOptions => "InvalidOptions",
            Self::DownloadError => "DownloadError",
            Self::InstallError => "InstallError",
            Self::UninstallError => "UninstallError",
            Self::ManifestError => "ManifestError",
            Self::NoApplicableInstallers => "NoApplicableInstallers",
            Self::NoApplicableUpgrade => "NoApplicableUpgrade",
            Self::PackageAgreementsNotAccepted => "PackageAgreementsNotAccepted",
            Self::Cancelled => "Cancelled",
            Self::Unknown(_) => "Unknown",
        }
    }

    /// Whether the operation succeeded.
    pub const fn is_success(self) -> bool {
        matches!(self, Self::Success)
    }

    /// Whether the operation was cancelled through [`CancelToken`].
    pub const fn is_cancelled(self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

impl fmt::Display for MutationStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(raw) => write!(f, "Unknown({raw})"),
            other => f.write_str(other.as_str()),
        }
    }
}

/// Final result of an install/uninstall/upgrade operation.
///
/// Non-`Success` winget statuses are returned as `Ok(MutationOutcome)` with a non-success
/// [`MutationStatus`]; `Err(WingetError)` is reserved for transport/COM failures and
/// argument/package lookup errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationOutcome {
    /// Mapped result status.
    pub status: MutationStatus,
    /// Installed version after a successful install/upgrade (best-effort read-back from the
    /// local catalog); always `None` for uninstall.
    pub installed_version: Option<String>,
    /// `RebootRequired` reported by winget.
    pub reboot_required: bool,
    /// `ExtendedErrorCode` (`HRESULT`) when non-zero.
    pub extended_error_code: Option<i32>,
    /// `InstallerErrorCode` for install/upgrade or `UninstallerErrorCode` for uninstall.
    pub installer_error_code: Option<u32>,
    /// Human-readable explanation for non-success statuses.
    pub message: Option<String>,
    /// Path passed to `LogOutputPath` for this operation.
    pub log_path: Option<String>,
    /// Correlation JSON echoed by winget (or the generated value when winget did not echo it).
    pub correlation_data: Option<String>,
}

impl MutationOutcome {
    /// Whether [`MutationOutcome::status`] is [`MutationStatus::Success`].
    pub fn is_success(&self) -> bool {
        self.status.is_success()
    }
}

#[derive(Debug, Default)]
struct CancelTokenInner {
    cancelled: AtomicBool,
}

/// Cloneable cancellation flag for a mutation.
///
/// Call [`CancelToken::cancel`] from any thread: the COM worker observes the flag, calls
/// `Cancel()` on the running `IAsyncOperationWithProgress` and reports
/// [`MutationStatus::Cancelled`] once the operation finishes in the canceled state.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    inner: Arc<CancelTokenInner>,
}

impl CancelToken {
    /// Creates a fresh, not-yet-cancelled token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation. Idempotent and safe to call from any thread.
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::SeqCst);
    }

    /// Whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
    }
}

type ProgressCallback = Arc<dyn Fn(MutationProgress) + Send + Sync + 'static>;

/// Execution context for a mutation: cancellation token + progress callback.
///
/// This mirrors the future `OpCtx` shape (cancel + progress sink) without depending on
/// `wingui-core`. The callback is invoked from a COM callback thread for every progress
/// event; panics inside the callback are caught and ignored so they cannot unwind across
/// the COM boundary.
#[derive(Clone)]
pub struct MutationContext {
    cancel: CancelToken,
    progress: ProgressCallback,
}

impl MutationContext {
    /// Creates a context with a fresh cancellation token and the given progress callback.
    pub fn new(progress: impl Fn(MutationProgress) + Send + Sync + 'static) -> Self {
        Self {
            cancel: CancelToken::new(),
            progress: Arc::new(progress),
        }
    }

    /// Creates a context from an existing cancellation token and progress callback.
    pub fn with_cancel(
        cancel: CancelToken,
        progress: impl Fn(MutationProgress) + Send + Sync + 'static,
    ) -> Self {
        Self {
            cancel,
            progress: Arc::new(progress),
        }
    }

    /// Returns a clone of the cancellation token.
    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }

    /// Requests cancellation (same as `self.cancel_token().cancel()`).
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub(crate) fn emit(&self, progress: MutationProgress) {
        let callback = &self.progress;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(progress)));
    }
}

impl Default for MutationContext {
    fn default() -> Self {
        Self::new(|_| {})
    }
}

impl fmt::Debug for MutationContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MutationContext")
            .field("cancelled", &self.cancel.is_cancelled())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn install_status_mapping_covers_generated_enum() {
        assert_eq!(
            MutationStatus::from_install_status(0),
            MutationStatus::Success
        );
        assert_eq!(
            MutationStatus::from_install_status(1),
            MutationStatus::BlockedByPolicy
        );
        assert_eq!(
            MutationStatus::from_install_status(2),
            MutationStatus::CatalogError
        );
        assert_eq!(
            MutationStatus::from_install_status(3),
            MutationStatus::InternalError
        );
        assert_eq!(
            MutationStatus::from_install_status(4),
            MutationStatus::InvalidOptions
        );
        assert_eq!(
            MutationStatus::from_install_status(5),
            MutationStatus::DownloadError
        );
        assert_eq!(
            MutationStatus::from_install_status(6),
            MutationStatus::InstallError
        );
        assert_eq!(
            MutationStatus::from_install_status(7),
            MutationStatus::ManifestError
        );
        assert_eq!(
            MutationStatus::from_install_status(8),
            MutationStatus::NoApplicableInstallers
        );
        assert_eq!(
            MutationStatus::from_install_status(9),
            MutationStatus::NoApplicableUpgrade
        );
        assert_eq!(
            MutationStatus::from_install_status(10),
            MutationStatus::PackageAgreementsNotAccepted
        );
        assert_eq!(
            MutationStatus::from_install_status(99),
            MutationStatus::Unknown(99)
        );
        assert_eq!(MutationStatus::Unknown(99).to_string(), "Unknown(99)");
    }

    #[test]
    fn uninstall_status_mapping_covers_generated_enum() {
        assert_eq!(
            MutationStatus::from_uninstall_status(0),
            MutationStatus::Success
        );
        assert_eq!(
            MutationStatus::from_uninstall_status(1),
            MutationStatus::BlockedByPolicy
        );
        assert_eq!(
            MutationStatus::from_uninstall_status(2),
            MutationStatus::CatalogError
        );
        assert_eq!(
            MutationStatus::from_uninstall_status(3),
            MutationStatus::InternalError
        );
        assert_eq!(
            MutationStatus::from_uninstall_status(4),
            MutationStatus::InvalidOptions
        );
        assert_eq!(
            MutationStatus::from_uninstall_status(5),
            MutationStatus::UninstallError
        );
        assert_eq!(
            MutationStatus::from_uninstall_status(6),
            MutationStatus::ManifestError
        );
        assert_eq!(
            MutationStatus::from_uninstall_status(42),
            MutationStatus::Unknown(42)
        );
    }

    #[test]
    fn status_helpers_distinguish_success_and_cancel() {
        assert!(MutationStatus::Success.is_success());
        assert!(!MutationStatus::Cancelled.is_success());
        assert!(MutationStatus::Cancelled.is_cancelled());
        assert!(!MutationStatus::InstallError.is_cancelled());
        assert_eq!(
            MutationStatus::PackageAgreementsNotAccepted.as_str(),
            "PackageAgreementsNotAccepted"
        );
        assert_eq!(MutationStatus::DownloadError.to_string(), "DownloadError");
    }

    #[test]
    fn phase_mapping_covers_install_and_uninstall_states() {
        assert_eq!(MutationPhase::from_install_state(0), MutationPhase::Queued);
        assert_eq!(
            MutationPhase::from_install_state(1),
            MutationPhase::Downloading
        );
        assert_eq!(
            MutationPhase::from_install_state(2),
            MutationPhase::Installing
        );
        assert_eq!(
            MutationPhase::from_install_state(3),
            MutationPhase::PostInstall
        );
        assert_eq!(
            MutationPhase::from_install_state(4),
            MutationPhase::Finished
        );
        assert_eq!(
            MutationPhase::from_install_state(7),
            MutationPhase::Unknown(7)
        );
        assert_eq!(
            MutationPhase::from_uninstall_state(1),
            MutationPhase::Uninstalling
        );
        assert_eq!(
            MutationPhase::from_uninstall_state(2),
            MutationPhase::PostUninstall
        );
        assert_eq!(
            MutationPhase::from_uninstall_state(3),
            MutationPhase::Finished
        );
        assert_eq!(
            MutationPhase::from_uninstall_state(9),
            MutationPhase::Unknown(9)
        );
        assert_eq!(MutationPhase::Unknown(7).to_string(), "Unknown(7)");
        assert_eq!(MutationPhase::Downloading.to_string(), "Downloading");
    }

    #[test]
    fn cancel_token_is_shared_between_clones() {
        let token = CancelToken::new();
        let clone = token.clone();
        assert!(!clone.is_cancelled());
        token.cancel();
        assert!(clone.is_cancelled());
        assert!(token.is_cancelled());
    }

    #[test]
    fn context_emits_progress_and_survives_panicking_callback() {
        let events = Arc::new(AtomicUsize::new(0));
        let counter = events.clone();
        let context = MutationContext::new(move |_progress| {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(events.load(Ordering::SeqCst), 0);
        let progress = MutationProgress {
            phase: MutationPhase::Downloading,
            raw_state: 1,
            bytes_downloaded: 10,
            bytes_required: 100,
            download_fraction: 0.1,
            install_fraction: 0.0,
        };
        context.emit(progress);
        assert_eq!(events.load(Ordering::SeqCst), 1);

        let panicking = MutationContext::new(|_| panic!("callback panic must not escape"));
        panicking.emit(progress);
        assert!(!panicking.is_cancelled());
        panicking.cancel();
        assert!(panicking.cancel_token().is_cancelled());
    }

    #[test]
    fn default_options_are_safe() {
        let options = MutationOptions::default();
        assert_eq!(options.scope, MutationScope::Any);
        assert_eq!(options.mode, MutationMode::Default);
        assert!(!options.accept_package_agreements);
        assert!(!options.skip_dependencies);
        assert!(options.version.is_none());
        assert!(options.log_path.is_none());
        assert!(options.correlation_data.is_none());
    }
}
