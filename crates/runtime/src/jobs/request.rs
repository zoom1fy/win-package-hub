//! Requests accepted by the job queue (`SubmitRequest`), the persisted per-job request
//! (`JobRequest`) and the submission result (`SubmitResult`).

use serde::{Deserialize, Serialize};
use wingui_core::{
    InstallRequest, PackageRef, ProviderError, ProviderId, UninstallRequest, UpgradeRequest,
};

use crate::error::AppError;
use crate::jobs::types::{BatchSnapshot, JobAction, JobSnapshot};

/// Request accepted by `AppService::submit` / `JobQueue::submit`.
///
/// Serialized internally tagged by `action`, for example:
/// `{"action":"install","package":{...},"version":null,...}`,
/// `{"action":"upgrade_all","provider":"fake","targets":null}`.
///
/// `RefreshSources` is intentionally not a variant in this revision: the provider
/// contract has no source API yet (T5.1 / T2.2), so there is nothing the runtime could
/// call. It will be added together with the provider contract revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SubmitRequest {
    /// Install a package.
    Install(InstallRequest),
    /// Uninstall an installed package.
    Uninstall(UninstallRequest),
    /// Upgrade an installed package.
    Upgrade(UpgradeRequest),
    /// Upgrade every available package of a provider as one batch.
    UpgradeAll {
        /// Provider whose packages are upgraded.
        provider: ProviderId,
        /// Optional subset of packages to upgrade. Targets that are not upgradable right
        /// now (no candidate) are skipped; `None` means every available upgrade.
        #[serde(default)]
        targets: Option<Vec<PackageRef>>,
    },
}

impl SubmitRequest {
    /// Returns the structured per-job request for single-job variants, or `None` for
    /// [`SubmitRequest::UpgradeAll`] (which expands into several jobs).
    pub fn to_job_request(&self) -> Option<JobRequest> {
        match self {
            Self::Install(request) => Some(JobRequest::Install(request.clone())),
            Self::Uninstall(request) => Some(JobRequest::Uninstall(request.clone())),
            Self::Upgrade(request) => Some(JobRequest::Upgrade(request.clone())),
            Self::UpgradeAll { .. } => None,
        }
    }
}

/// Persisted structured request of a single job (stored in `jobs.request_json`).
///
/// Used to execute the job and to replay it from `retry_job` without asking the UI to
/// resend anything. Serialized internally tagged by `action`, the same way as the
/// single-job [`SubmitRequest`] variants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum JobRequest {
    /// Install a package.
    Install(InstallRequest),
    /// Uninstall a package.
    Uninstall(UninstallRequest),
    /// Upgrade a package.
    Upgrade(UpgradeRequest),
}

impl JobRequest {
    /// Operation kind of this request.
    pub fn action(&self) -> JobAction {
        match self {
            Self::Install(_) => JobAction::Install,
            Self::Uninstall(_) => JobAction::Uninstall,
            Self::Upgrade(_) => JobAction::Upgrade,
        }
    }

    /// Package the request operates on.
    pub fn package(&self) -> &PackageRef {
        match self {
            Self::Install(request) => &request.package,
            Self::Uninstall(request) => &request.package,
            Self::Upgrade(request) => &request.package,
        }
    }

    /// Validates the underlying request (same rules the providers enforce).
    pub fn validate(&self) -> Result<(), ProviderError> {
        match self {
            Self::Install(request) => request.validate(),
            Self::Uninstall(request) => request.validate(),
            Self::Upgrade(request) => request.validate(),
        }
    }
}

impl From<JobRequest> for SubmitRequest {
    fn from(request: JobRequest) -> Self {
        match request {
            JobRequest::Install(request) => Self::Install(request),
            JobRequest::Uninstall(request) => Self::Uninstall(request),
            JobRequest::Upgrade(request) => Self::Upgrade(request),
        }
    }
}

impl TryFrom<SubmitRequest> for JobRequest {
    type Error = AppError;

    fn try_from(request: SubmitRequest) -> Result<Self, Self::Error> {
        match request {
            SubmitRequest::Install(request) => Ok(Self::Install(request)),
            SubmitRequest::Uninstall(request) => Ok(Self::Uninstall(request)),
            SubmitRequest::Upgrade(request) => Ok(Self::Upgrade(request)),
            SubmitRequest::UpgradeAll { .. } => Err(AppError::InvalidRequest(
                "UpgradeAll expands into several jobs and is not a single job request".into(),
            )),
        }
    }
}

/// Result of a successful submission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubmitResult {
    /// The created job, or the already-active job when `deduplicated` is `true`
    /// (for `UpgradeAll` with full deduplication: the first already-active job).
    pub job: JobSnapshot,
    /// The created batch (`UpgradeAll`), or the existing batch when the submission was
    /// fully deduplicated. Always `None` for single-job submissions.
    pub batch: Option<BatchSnapshot>,
    /// `true` when no new job was created because an equivalent job is already active.
    pub deduplicated: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> ProviderId {
        ProviderId::new("fake").unwrap()
    }

    #[test]
    fn submit_request_json_round_trip() {
        let request =
            SubmitRequest::Install(InstallRequest::new(PackageRef::new(provider(), "Git.Git")));
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(json["action"], "install");
        assert_eq!(json["package"]["id"], "Git.Git");
        let back: SubmitRequest = serde_json::from_value(json).unwrap();
        assert_eq!(back, request);

        let all = SubmitRequest::UpgradeAll {
            provider: provider(),
            targets: Some(vec![PackageRef::new(provider(), "Git.Git")]),
        };
        let json = serde_json::to_value(&all).unwrap();
        assert_eq!(json["action"], "upgrade_all");
        let back: SubmitRequest = serde_json::from_value(json).unwrap();
        assert_eq!(back, all);

        let minimal: SubmitRequest = serde_json::from_value(
            serde_json::json!({"action": "upgrade_all", "provider": "fake"}),
        )
        .unwrap();
        assert_eq!(
            minimal,
            SubmitRequest::UpgradeAll {
                provider: provider(),
                targets: None
            }
        );
    }

    #[test]
    fn invalid_install_request_is_rejected_on_deserialization() {
        let json = serde_json::json!({
            "action": "install",
            "package": {"provider": "fake", "id": "Git.Git", "source": null},
            "version": null,
            "scope": "any",
            "mode": "default",
            "install_location": null,
            "accept_package_agreements": false,
            "skip_dependencies": false,
            "unexpected": true
        });
        // Unknown fields are ignored, but invalid values (scope) are rejected.
        let mut bad = json.clone();
        bad["scope"] = serde_json::json!("galaxy");
        assert!(serde_json::from_value::<SubmitRequest>(bad).is_err());
        assert!(serde_json::from_value::<SubmitRequest>(json).is_ok());
    }

    #[test]
    fn job_request_round_trip_and_conversion() {
        let install =
            JobRequest::Install(InstallRequest::new(PackageRef::new(provider(), "Git.Git")));
        let json = serde_json::to_string(&install).unwrap();
        assert!(json.contains("\"action\":\"install\""));
        let back: JobRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, install);
        assert_eq!(back.action(), JobAction::Install);
        assert_eq!(back.package().id, "Git.Git");
        back.validate().unwrap();

        let submit: SubmitRequest = back.clone().into();
        assert_eq!(JobRequest::try_from(submit).unwrap(), install);

        let err = JobRequest::try_from(SubmitRequest::UpgradeAll {
            provider: provider(),
            targets: None,
        })
        .unwrap_err();
        assert!(matches!(err, AppError::InvalidRequest(_)));
        assert!(
            SubmitRequest::Uninstall(UninstallRequest::new(PackageRef::new(
                provider(),
                "Git.Git"
            )))
            .to_job_request()
            .is_some()
        );
    }
}
