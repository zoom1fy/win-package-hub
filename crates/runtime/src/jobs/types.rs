//! Job and batch domain types shared by the queue, the history store and the event bus.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use wingui_core::{
    BatchId, JobId, OpOutcome, PackageRef, Phase, ProgressEvent, ProviderError, ProviderId,
    Timestamp, UpgradeRequest,
};

use crate::jobs::request::JobRequest;

/// Operation a job performs.
///
/// Only [`JobAction::Install`], [`JobAction::Uninstall`] and [`JobAction::Upgrade`] can be
/// submitted in this revision. The remaining variants are reserved so history rows and
/// future features (`SetPin`, export/import, source refresh) share one enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobAction {
    /// Install a package.
    Install,
    /// Uninstall a package.
    Uninstall,
    /// Upgrade an installed package.
    Upgrade,
    /// Change a package pin (reserved; not submitted yet).
    Pin,
    /// Export the installed package list (reserved; not submitted yet).
    Export,
    /// Import from an export document (reserved; not submitted yet).
    Import,
    /// Refresh package sources (reserved; requires the provider contract revision in T5.1).
    RefreshSources,
}

impl JobAction {
    /// Stable lowercase name used in the database and logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Uninstall => "uninstall",
            Self::Upgrade => "upgrade",
            Self::Pin => "pin",
            Self::Export => "export",
            Self::Import => "import",
            Self::RefreshSources => "refresh_sources",
        }
    }

    /// Parses [`JobAction::as_str`].
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "install" => Some(Self::Install),
            "uninstall" => Some(Self::Uninstall),
            "upgrade" => Some(Self::Upgrade),
            "pin" => Some(Self::Pin),
            "export" => Some(Self::Export),
            "import" => Some(Self::Import),
            "refresh_sources" => Some(Self::RefreshSources),
            _ => None,
        }
    }
}

/// Why an active job was interrupted by the runtime (as opposed to failing on its own).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterruptReason {
    /// The application restarted while the job was unfinished (found in history at start).
    AppRestart,
    /// The application shut down while the job was still active.
    AppExit,
    /// The elevated helper process/connection was lost while the job was running.
    HelperLost,
}

impl InterruptReason {
    /// Stable lowercase slug (`"app_restart"`, `"app_exit"`, `"helper_lost"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AppRestart => "app_restart",
            Self::AppExit => "app_exit",
            Self::HelperLost => "helper_lost",
        }
    }

    /// Parses [`InterruptReason::as_str`].
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "app_restart" => Some(Self::AppRestart),
            "app_exit" => Some(Self::AppExit),
            "helper_lost" => Some(Self::HelperLost),
            _ => None,
        }
    }

    /// Error code recorded for jobs interrupted for this reason (`interrupted.<reason>`).
    pub fn error_code(self) -> String {
        format!("interrupted.{}", self.as_str())
    }
}

/// Lifecycle state of a job.
///
/// Active states: `Queued`, `WaitingForElevation`, `Running`, `Cancelling`.
/// Terminal states: `Succeeded`, `Failed`, `Cancelled`, `Interrupted`.
///
/// `WaitingForElevation` is entered by the worker of an elevated job (`scope == Machine`)
/// while the helper is being launched (UAC), connected and handshaken and until the
/// helper replies `Accepted`; the job then moves to `Running`. Cancelling a
/// `WaitingForElevation` job behaves like cancelling a `Running` job: it becomes
/// `Cancelling`, the worker's cancellation token fires and the job ends as `Cancelled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// Waiting in the provider's FIFO queue.
    Queued,
    /// Waiting for the elevated helper (launch/UAC/handshake/`Accepted`).
    WaitingForElevation,
    /// The provider operation is executing.
    Running,
    /// Cancellation was requested; waiting for the provider to stop.
    Cancelling,
    /// Finished successfully; `outcome` holds the provider result.
    Succeeded,
    /// Finished with an error; `error` describes it.
    Failed,
    /// Cancelled before completion (`error` is `None`).
    Cancelled,
    /// Interrupted by the runtime (restart, exit, helper loss) rather than by the provider.
    Interrupted {
        /// What interrupted the job.
        reason: InterruptReason,
    },
}

impl JobState {
    /// Stable lowercase name for the `jobs.state` column and [`crate::HistoryQuery`]
    /// filters. `Interrupted` is stored as `"interrupted"` (the reason lives in
    /// `state_reason` and in the snapshot).
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::WaitingForElevation => "waiting_for_elevation",
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted { .. } => "interrupted",
        }
    }

    /// `true` for states a job can still leave (`Queued`, `WaitingForElevation`,
    /// `Running`, `Cancelling`).
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Queued | Self::WaitingForElevation | Self::Running | Self::Cancelling
        )
    }

    /// `true` for states a job never leaves (`Succeeded`, `Failed`, `Cancelled`,
    /// `Interrupted`).
    pub fn is_terminal(&self) -> bool {
        !self.is_active()
    }
}

/// Where a job executes: locally in-process or through the elevated helper (T4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionLane {
    /// Executed by the runtime through the regular provider instance.
    Local,
    /// Routed through the elevated helper (`win-package-hub-helper.exe`).
    Elevated,
}

impl ExecutionLane {
    /// Stable lowercase name (`"local"` / `"elevated"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Elevated => "elevated",
        }
    }
}

/// Structured error of a failed job (maps [`ProviderError`] to a flat DTO).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobError {
    /// Stable machine-readable code (for provider errors: [`ProviderError::code`];
    /// for interrupted jobs: `interrupted.app_restart`, `interrupted.app_exit`, ...).
    pub code: String,
    /// Human-readable message (never parsed by the UI).
    pub message: String,
    /// Whether retrying the same request may succeed without user action.
    pub retryable: bool,
    /// Optional structured diagnostics. For provider errors this is the serialized
    /// [`ProviderError`], keyed by its variant name (for example
    /// `{"installer_failed": {"hresult": ..., "exit_code": ..., "message": ...}}` or
    /// `{"download": {"message": ..., "url": ..., "hresult": ...}}`).
    pub details: Option<serde_json::Value>,
}

impl JobError {
    /// Converts a provider error into a job error, preserving code and retryability.
    pub fn from_provider(error: &ProviderError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
            retryable: error.is_retryable(),
            details: serde_json::to_value(error).ok(),
        }
    }

    /// Error recorded when the runtime interrupts an unfinished job.
    pub fn interrupted(reason: InterruptReason) -> Self {
        Self {
            code: reason.error_code(),
            message: format!("job was interrupted ({})", reason.as_str()),
            retryable: false,
            details: None,
        }
    }
}

impl From<&ProviderError> for JobError {
    fn from(error: &ProviderError) -> Self {
        Self::from_provider(error)
    }
}

impl From<ProviderError> for JobError {
    fn from(error: ProviderError) -> Self {
        Self::from_provider(&error)
    }
}

/// Progress of an active job, derived from [`ProgressEvent`]s of the provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobProgress {
    /// Current coarse phase, when the provider reported one.
    pub phase: Option<Phase>,
    /// Normalized progress `0.0..=1.0` of the current download/install step, when known.
    pub fraction: Option<f32>,
    /// Bytes downloaded so far (download phase only).
    pub bytes: Option<u64>,
    /// Total download size in bytes, when known.
    pub total: Option<u64>,
    /// Latest human-readable status message.
    pub message: Option<String>,
    /// When the progress was last updated.
    pub updated_at: Timestamp,
}

impl JobProgress {
    /// Empty progress stamped with `now`.
    pub fn new(now: Timestamp) -> Self {
        Self {
            phase: None,
            fraction: None,
            bytes: None,
            total: None,
            message: None,
            updated_at: now,
        }
    }

    /// Applies one raw provider progress event.
    ///
    /// * `Phase(p)` resets the per-phase numeric fields and the message;
    /// * `Download` sets bytes/total/fraction (fraction is derived from bytes/total when
    ///   the provider did not send one and total is positive);
    /// * `Install` sets the fraction and clears download byte counters;
    /// * `Message` replaces the message text.
    pub fn apply(&mut self, event: &ProgressEvent) {
        match event {
            ProgressEvent::Phase(phase) => {
                self.phase = Some(*phase);
                self.fraction = None;
                self.bytes = None;
                self.total = None;
                self.message = None;
            }
            ProgressEvent::Download {
                bytes,
                total,
                fraction,
            } => {
                self.bytes = Some(*bytes);
                self.total = *total;
                self.fraction = fraction.map(|value| value.clamp(0.0, 1.0)).or_else(|| {
                    total
                        .filter(|t| *t > 0)
                        .map(|t| (*bytes as f32 / t as f32).clamp(0.0, 1.0))
                });
            }
            ProgressEvent::Install { fraction } => {
                self.bytes = None;
                self.total = None;
                self.fraction = fraction.map(|value| value.clamp(0.0, 1.0));
            }
            ProgressEvent::Message(text) => {
                self.message = Some(text.clone());
            }
        }
        self.updated_at = Utc::now();
    }
}

impl Default for JobProgress {
    fn default() -> Self {
        Self::new(Utc::now())
    }
}

/// Full state of a job at a point in time, as carried by [`crate::AppEvent::JobUpdated`].
///
/// `revision` starts at `1` and grows by one on every change (including accepted progress
/// updates); consumers must apply only snapshots with a newer revision than they hold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobSnapshot {
    /// Job id (UUID v7).
    pub id: JobId,
    /// Batch this job belongs to (`UpgradeAll`), if any.
    pub batch_id: Option<BatchId>,
    /// Provider that executes the job.
    pub provider: ProviderId,
    /// Operation kind.
    pub action: JobAction,
    /// Package the job operates on (always present for install/uninstall/upgrade).
    pub target: Option<PackageRef>,
    /// Human-readable title (for example `Install Git.Git`).
    pub title: String,
    /// Current lifecycle state.
    pub state: JobState,
    /// Latest progress.
    pub progress: JobProgress,
    /// Execution lane: `Local` for the in-process provider, `Elevated` for machine-scope
    /// mutations executed through the helper.
    pub execution: ExecutionLane,
    /// Revision of this snapshot, starting at `1`.
    pub revision: u64,
    /// When the job was submitted.
    pub created_at: Timestamp,
    /// When the provider operation started.
    pub started_at: Option<Timestamp>,
    /// When the job reached a terminal state.
    pub finished_at: Option<Timestamp>,
    /// Error of a failed/interrupted job.
    pub error: Option<JobError>,
    /// Result of a succeeded job.
    pub outcome: Option<OpOutcome>,
}

impl JobSnapshot {
    /// `true` when the job is still active.
    pub fn is_active(&self) -> bool {
        self.state.is_active()
    }

    /// `true` when the job reached a terminal state.
    pub fn is_terminal(&self) -> bool {
        self.state.is_terminal()
    }
}

/// Kind of batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchKind {
    /// Upgrade every upgradable package of one provider.
    UpgradeAll,
}

/// Aggregate state of a batch, derived from the states of its jobs.
///
/// * while any job is active: `Running` if any job is `Running`/`Cancelling`, else `Queued`;
/// * otherwise: `CompletedWithErrors` if any job failed (or was interrupted),
///   `Cancelled` if any job was cancelled, `Completed` if all jobs succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchState {
    /// All jobs are still queued.
    Queued,
    /// At least one job started and the batch is not finished.
    Running,
    /// Every job succeeded.
    Completed,
    /// Every job finished and at least one failed or was interrupted.
    CompletedWithErrors,
    /// Every job finished, none failed, and at least one was cancelled.
    Cancelled,
}

impl BatchState {
    /// `true` for `Queued` and `Running`.
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

/// Full state of a batch at a point in time.
///
/// `revision` starts at `1` and grows on every change; `failed` includes jobs in state
/// `Failed` and `Interrupted`; `done == succeeded + failed + cancelled`; `total` is the
/// number of jobs in the batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchSnapshot {
    /// Batch id (UUID v7).
    pub id: BatchId,
    /// Kind of batch.
    pub kind: BatchKind,
    /// Provider that executes the batch jobs.
    pub provider: ProviderId,
    /// Jobs of the batch in submission order.
    pub job_ids: Vec<JobId>,
    /// Aggregate state.
    pub state: BatchState,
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
    /// When the batch was created.
    pub created_at: Timestamp,
    /// When the batch reached a terminal state.
    pub finished_at: Option<Timestamp>,
    /// Revision of this snapshot, starting at `1`.
    pub revision: u64,
}

/// Persisted representation of a job: its snapshot, the request needed for retry, and the
/// job log path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobRecord {
    /// Job snapshot.
    pub snapshot: JobSnapshot,
    /// Structured request (stored as `request_json`, replayed by `retry_job`).
    pub request: JobRequest,
    /// Path of the job log file, when known.
    pub log_path: Option<String>,
}

impl JobRecord {
    /// Creates a queued job record for a structured request.
    pub fn new(snapshot: JobSnapshot, request: JobRequest, log_path: Option<String>) -> Self {
        Self {
            snapshot,
            request,
            log_path,
        }
    }
}

/// Converts a timestamp to the fixed-precision UTC string used in SQLite (`Z` suffix,
/// millisecond precision, lexicographically sortable).
pub(crate) fn timestamp_to_db(ts: &Timestamp) -> String {
    ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Maps the reported scope of an installed package to the requested upgrade scope.
///
/// `User` stays `User`, `Machine` stays `Machine` (so the elevation routing of T4.2 can
/// send it to the helper) and `Unknown` lets the provider detect the scope (`Any`).
pub(crate) fn upgrade_scope_for(scope: wingui_core::InstallScopeInfo) -> wingui_core::InstallScope {
    match scope {
        wingui_core::InstallScopeInfo::User => wingui_core::InstallScope::User,
        wingui_core::InstallScopeInfo::Machine => wingui_core::InstallScope::Machine,
        wingui_core::InstallScopeInfo::Unknown => wingui_core::InstallScope::Any,
    }
}

/// Constructs the structured `UpgradeRequest` for one `UpgradeAll` candidate.
///
/// The scope comes from the candidate (where the package is installed), while the mode,
/// package-agreement acceptance and dependency policy come from the current
/// [`crate::InstallSettings`] snapshot taken by the queue at submit time. The target
/// version is pinned to the candidate's `available_version`.
pub(crate) fn upgrade_request_for(
    candidate: &wingui_core::UpgradeCandidate,
    settings: &crate::settings::InstallSettings,
) -> UpgradeRequest {
    UpgradeRequest {
        package: candidate.package.clone(),
        version: Some(candidate.available_version.clone()),
        scope: upgrade_scope_for(candidate.scope),
        mode: settings.default_mode,
        accept_package_agreements: settings.accept_package_agreements,
        skip_dependencies: settings.skip_dependencies,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wingui_core::{InstallMode, InstallScope, ProviderId, Version};

    #[test]
    fn job_state_helpers() {
        for state in [
            JobState::Queued,
            JobState::WaitingForElevation,
            JobState::Running,
            JobState::Cancelling,
        ] {
            assert!(state.is_active());
            assert!(!state.is_terminal());
        }
        for state in [
            JobState::Succeeded,
            JobState::Failed,
            JobState::Cancelled,
            JobState::Interrupted {
                reason: InterruptReason::AppRestart,
            },
        ] {
            assert!(state.is_terminal());
            assert!(!state.is_active());
        }
        assert_eq!(
            JobState::Interrupted {
                reason: InterruptReason::AppRestart
            }
            .as_str(),
            "interrupted"
        );
        assert_eq!(
            InterruptReason::HelperLost.error_code(),
            "interrupted.helper_lost"
        );
        assert_eq!(
            InterruptReason::parse("app_exit"),
            Some(InterruptReason::AppExit)
        );
        assert_eq!(JobAction::parse("upgrade"), Some(JobAction::Upgrade));
        assert_eq!(JobAction::RefreshSources.as_str(), "refresh_sources");
        assert_eq!(ExecutionLane::Elevated.as_str(), "elevated");
    }

    #[test]
    fn interrupted_state_serde_shape() {
        let state = JobState::Interrupted {
            reason: InterruptReason::AppExit,
        };
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"interrupted": {"reason": "app_exit"}})
        );
        let back: JobState = serde_json::from_value(json).unwrap();
        assert_eq!(back, state);
        assert_eq!(
            serde_json::to_value(JobState::Succeeded).unwrap(),
            "succeeded"
        );
    }

    #[test]
    fn progress_apply_tracks_phase_download_install_and_message() {
        let mut progress = JobProgress::new(Utc::now());
        progress.apply(&ProgressEvent::Phase(Phase::Downloading));
        assert_eq!(progress.phase, Some(Phase::Downloading));
        progress.apply(&ProgressEvent::download(50, Some(200)));
        assert_eq!(progress.bytes, Some(50));
        assert_eq!(progress.total, Some(200));
        assert_eq!(progress.fraction, Some(0.25));
        progress.apply(&ProgressEvent::Message("almost there".into()));
        assert_eq!(progress.message.as_deref(), Some("almost there"));
        progress.apply(&ProgressEvent::install(Some(0.75)));
        assert_eq!(progress.bytes, None);
        assert_eq!(progress.total, None);
        assert_eq!(progress.fraction, Some(0.75));
        assert_eq!(progress.message.as_deref(), Some("almost there"));
        progress.apply(&ProgressEvent::Phase(Phase::Finalizing));
        assert_eq!(progress.phase, Some(Phase::Finalizing));
        assert_eq!(progress.fraction, None);
        assert_eq!(progress.message, None);
    }

    #[test]
    fn job_error_maps_provider_error() {
        let error = ProviderError::InstallerFailed {
            hresult: Some(-2147024891),
            exit_code: Some(1603),
            message: "fatal".into(),
        };
        let job_error = JobError::from(&error);
        assert_eq!(job_error.code, "installer_failed");
        assert!(!job_error.retryable);
        assert!(job_error.message.contains("fatal"));
        assert_eq!(
            job_error.details.as_ref().unwrap()["installer_failed"]["exit_code"],
            1603
        );

        let retryable = JobError::from_provider(&ProviderError::timeout("install"));
        assert_eq!(retryable.code, "timeout");
        assert!(retryable.retryable);

        let download = JobError::from_provider(&ProviderError::Download {
            message: "reset".into(),
            url: None,
            hresult: Some(-2147012894),
        });
        assert_eq!(
            download.details.as_ref().unwrap()["download"]["hresult"],
            -2147012894
        );

        let interrupted = JobError::interrupted(InterruptReason::AppRestart);
        assert_eq!(interrupted.code, "interrupted.app_restart");
        assert!(!interrupted.retryable);
    }

    #[test]
    fn upgrade_request_uses_candidate_scope_and_install_settings() {
        use crate::settings::InstallSettings;
        use wingui_core::InstallScopeInfo;

        let provider = ProviderId::new("fake").unwrap();
        let package = PackageRef::new(provider.clone(), "Git.Git");
        let make_candidate = |scope: InstallScopeInfo| wingui_core::UpgradeCandidate {
            package: package.clone(),
            name: "Git".into(),
            publisher: None,
            installed_version: Version::new("1.0"),
            available_version: Version::new("2.0"),
            scope,
        };

        // Default settings: mode Default, no agreements accepted, dependencies installed;
        // Unknown scope falls back to `Any`.
        let defaults = InstallSettings::default();
        let request = upgrade_request_for(&make_candidate(InstallScopeInfo::Unknown), &defaults);
        assert_eq!(request.package, package);
        assert_eq!(request.version, Some(Version::new("2.0")));
        assert_eq!(request.scope, InstallScope::Any);
        assert_eq!(request.mode, InstallMode::Default);
        assert!(!request.accept_package_agreements);
        assert!(!request.skip_dependencies);

        // Scope is derived from the candidate, not from `default_scope`.
        let mut settings = InstallSettings {
            default_scope: InstallScope::Any,
            default_mode: InstallMode::Silent,
            accept_package_agreements: true,
            skip_dependencies: true,
            ..InstallSettings::default()
        };
        for (info, expected) in [
            (InstallScopeInfo::User, InstallScope::User),
            (InstallScopeInfo::Machine, InstallScope::Machine),
            (InstallScopeInfo::Unknown, InstallScope::Any),
        ] {
            let request = upgrade_request_for(&make_candidate(info), &settings);
            assert_eq!(request.scope, expected, "scope for {info:?}");
            assert_eq!(request.mode, InstallMode::Silent);
            assert!(request.accept_package_agreements);
            assert!(request.skip_dependencies);
            assert_eq!(request.version, Some(Version::new("2.0")));
        }
        // `default_scope` from settings must never leak into an upgrade request.
        settings.default_scope = InstallScope::Machine;
        let request = upgrade_request_for(&make_candidate(InstallScopeInfo::User), &settings);
        assert_eq!(request.scope, InstallScope::User);
        let request = upgrade_request_for(&make_candidate(InstallScopeInfo::Unknown), &settings);
        assert_eq!(request.scope, InstallScope::Any);
    }

    #[test]
    fn job_error_maps_actionable_provider_errors_with_details() {
        use wingui_core::AgreementKind;

        let package = PackageRef::new(ProviderId::new("winget").unwrap(), "Git.Git");
        let cases: Vec<(ProviderError, &str, bool)> = vec![
            (
                ProviderError::RequiresElevation {
                    package: Some(package.clone()),
                },
                "requires_elevation",
                false,
            ),
            (
                ProviderError::AgreementsRequired {
                    kind: AgreementKind::Package,
                    package: Some(package.clone()),
                    source_id: None,
                },
                "agreements_required",
                false,
            ),
            (
                ProviderError::BlockedByPolicy {
                    details: Some("policy: machine installer disabled".into()),
                },
                "blocked_by_policy",
                false,
            ),
            (
                ProviderError::NoApplicableUpgrade {
                    package: package.clone(),
                    details: Some("NoApplicableUpgrade".into()),
                },
                "no_applicable_upgrade",
                false,
            ),
            (
                ProviderError::InstallerFailed {
                    hresult: Some(-2147024891),
                    exit_code: Some(1603),
                    message: "fatal".into(),
                },
                "installer_failed",
                false,
            ),
        ];
        for (error, code, retryable) in &cases {
            let job_error = JobError::from_provider(error);
            assert_eq!(job_error.code, *code);
            assert_eq!(job_error.retryable, *retryable, "retryable for {code}");
            assert!(!job_error.message.is_empty());
            let details = job_error
                .details
                .as_ref()
                .unwrap_or_else(|| panic!("details for {code}"));
            assert!(
                !details[code].is_null(),
                "details keyed by variant for {code}"
            );
        }

        // Details survive JSON round-trip through the history store and preserve the data
        // the UI needs for the admin-retry / open-log actions.
        let elevation = JobError::from_provider(&ProviderError::RequiresElevation {
            package: Some(package.clone()),
        });
        let json = serde_json::to_value(&elevation).unwrap();
        assert_eq!(
            json["details"]["requires_elevation"]["package"]["provider"],
            "winget"
        );
        assert_eq!(
            json["details"]["requires_elevation"]["package"]["id"],
            "Git.Git"
        );
        assert!(!json["retryable"].as_bool().unwrap());

        let agreements = JobError::from_provider(&ProviderError::AgreementsRequired {
            kind: AgreementKind::Source,
            package: None,
            source_id: Some("msstore".into()),
        });
        assert_eq!(
            agreements.details.as_ref().unwrap()["agreements_required"]["kind"],
            "source"
        );
        assert_eq!(
            agreements.details.as_ref().unwrap()["agreements_required"]["source_id"],
            "msstore"
        );

        let installer = JobError::from_provider(&ProviderError::InstallerFailed {
            hresult: Some(-2147024891),
            exit_code: Some(1603),
            message: "fatal".into(),
        });
        let details = installer.details.as_ref().unwrap();
        assert_eq!(details["installer_failed"]["hresult"], -2147024891i64);
        assert_eq!(details["installer_failed"]["exit_code"], 1603);
        assert_eq!(details["installer_failed"]["message"], "fatal");
    }
}
