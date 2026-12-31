//! Conversions between helper wire DTOs (`helper-proto`) and `wingui-core`
//! domain types.
//!
//! `helper-proto` deliberately does not depend on `wingui-core`; this module
//! is the boundary inside the elevated helper. All wire-to-domain conversion
//! goes through the core request types and their `validate()` methods, so an
//! invalid `OpSpec` is rejected with `invalid_request` before the provider is
//! ever called.
//!
//! Scope mapping:
//!
//! - `user` → [`InstallScope::User`], `machine` → [`InstallScope::Machine`],
//!   `any` and `default` → [`InstallScope::Any`] (let the provider decide);
//! - `unknown` is rejected as invalid: it is not a meaningful scope for a
//!   new mutation (the core request has no equivalent and silently treating an
//!   unknown scope as `Any` could target the wrong installation).
//!
//! Mode mapping is one-to-one (`default`, `silent`, `interactive`).
//!
//! Extra fields that the target request cannot represent are rejected rather
//! than silently ignored: `install_location` is only accepted for `install`
//! (`UninstallRequest`/`UpgradeRequest` have no location), and `version` is
//! rejected for `uninstall` (uninstall does not target a version).

use helper_proto::{
    HelperError, InstallMode as WireInstallMode, OpOutcome as WireOpOutcome, OpSpec,
    ProgressEvent as WireProgressEvent, Scope as WireScope,
};
use wingui_core::{
    InstallMode, InstallRequest, InstallScope, LogStream, OpOutcome, PackageRef, Phase,
    ProgressEvent, ProviderError, ProviderId, UninstallRequest, UpgradeRequest, Version,
};

/// Wire-to-domain conversion failure. Always mapped to the stable
/// `invalid_request` helper error (non-retryable).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ConvertError(String);

impl ConvertError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    /// Human-readable diagnostic message.
    pub fn message(&self) -> &str {
        &self.0
    }

    /// Converts into the protocol error sent with `ServerMsg::Error`.
    pub fn into_helper_error(self) -> HelperError {
        HelperError::new(crate::CODE_INVALID_REQUEST, self.0, false)
    }
}

fn package_ref(spec: &OpSpec, provider: &ProviderId) -> Result<PackageRef, ConvertError> {
    if spec.provider.is_empty() {
        return Err(ConvertError::new("provider must not be empty"));
    }
    if spec.provider != provider.as_str() {
        return Err(ConvertError::new(format!(
            "unsupported provider {:?}: this helper serves {:?}",
            spec.provider,
            provider.as_str()
        )));
    }
    let mut package = PackageRef::new(provider.clone(), spec.id.clone());
    if let Some(source) = &spec.source {
        package = package.with_source(source.clone());
    }
    Ok(package)
}

fn scope_from_wire(scope: WireScope) -> Result<InstallScope, ConvertError> {
    match scope {
        WireScope::User => Ok(InstallScope::User),
        WireScope::Machine => Ok(InstallScope::Machine),
        WireScope::Any | WireScope::Default => Ok(InstallScope::Any),
        WireScope::Unknown => Err(ConvertError::new(
            "scope \"unknown\" is not valid for a mutation request",
        )),
    }
}

fn mode_from_wire(mode: WireInstallMode) -> InstallMode {
    match mode {
        WireInstallMode::Default => InstallMode::Default,
        WireInstallMode::Silent => InstallMode::Silent,
        WireInstallMode::Interactive => InstallMode::Interactive,
    }
}

fn version_from_wire(spec: &OpSpec) -> Option<Version> {
    spec.version
        .as_ref()
        .map(|version| Version::new(version.clone()))
}

/// Converts a wire `OpSpec` into a validated [`InstallRequest`].
pub fn to_install_request(
    spec: &OpSpec,
    provider: &ProviderId,
) -> Result<InstallRequest, ConvertError> {
    let request = InstallRequest {
        package: package_ref(spec, provider)?,
        version: version_from_wire(spec),
        scope: scope_from_wire(spec.scope)?,
        mode: mode_from_wire(spec.mode),
        install_location: spec.install_location.clone(),
        accept_package_agreements: spec.accept_package_agreements,
        skip_dependencies: spec.skip_dependencies,
    };
    request
        .validate()
        .map_err(|err| ConvertError::new(err.to_string()))?;
    Ok(request)
}

/// Converts a wire `OpSpec` into a validated [`UninstallRequest`].
///
/// Rejects `version` and `install_location`, which an uninstall request cannot
/// represent.
pub fn to_uninstall_request(
    spec: &OpSpec,
    provider: &ProviderId,
) -> Result<UninstallRequest, ConvertError> {
    if spec.version.is_some() {
        return Err(ConvertError::new(
            "version is not supported for uninstall requests",
        ));
    }
    if spec.install_location.is_some() {
        return Err(ConvertError::new(
            "install_location is not supported for uninstall requests",
        ));
    }
    let request = UninstallRequest {
        package: package_ref(spec, provider)?,
        scope: scope_from_wire(spec.scope)?,
        mode: mode_from_wire(spec.mode),
    };
    request
        .validate()
        .map_err(|err| ConvertError::new(err.to_string()))?;
    Ok(request)
}

/// Converts a wire `OpSpec` into a validated [`UpgradeRequest`].
///
/// Rejects `install_location`, which an upgrade request cannot represent.
pub fn to_upgrade_request(
    spec: &OpSpec,
    provider: &ProviderId,
) -> Result<UpgradeRequest, ConvertError> {
    if spec.install_location.is_some() {
        return Err(ConvertError::new(
            "install_location is not supported for upgrade requests",
        ));
    }
    let request = UpgradeRequest {
        package: package_ref(spec, provider)?,
        version: version_from_wire(spec),
        scope: scope_from_wire(spec.scope)?,
        mode: mode_from_wire(spec.mode),
        accept_package_agreements: spec.accept_package_agreements,
        skip_dependencies: spec.skip_dependencies,
    };
    request
        .validate()
        .map_err(|err| ConvertError::new(err.to_string()))?;
    Ok(request)
}

/// Converts a core [`OpOutcome`] into the wire outcome.
pub fn outcome_to_proto(outcome: &OpOutcome) -> WireOpOutcome {
    WireOpOutcome {
        installed_version: outcome
            .installed_version
            .as_ref()
            .map(|version| version.as_str().to_owned()),
        reboot_required: outcome.reboot_required,
        already_satisfied: outcome.already_satisfied,
        message: outcome.message.clone(),
    }
}

/// Maps a core [`ProviderError`] into the wire [`HelperError`].
///
/// `code` is the stable [`ProviderError::code`], `message` is the display
/// string, `retryable` is [`ProviderError::is_retryable`] and `details` is the
/// serialized `ProviderError` (externally tagged JSON with the variant name and
/// its fields), so the runtime can inspect structured fields without parsing
/// the message.
pub fn provider_error_to_helper_error(error: &ProviderError) -> HelperError {
    let mut helper = HelperError::new(error.code(), error.to_string(), error.is_retryable());
    helper.details = serde_json::to_value(error).ok();
    helper
}

fn phase_name(phase: Phase) -> &'static str {
    match phase {
        Phase::Preparing => "preparing",
        Phase::Downloading => "downloading",
        Phase::Installing => "installing",
        Phase::Finalizing => "finalizing",
    }
}

/// Converts a core [`ProgressEvent`] into the wire progress event.
pub fn progress_event_to_proto(event: &ProgressEvent) -> WireProgressEvent {
    match event {
        ProgressEvent::Phase(phase) => WireProgressEvent::Phase {
            phase: phase_name(*phase).to_owned(),
        },
        ProgressEvent::Download {
            bytes,
            total,
            fraction,
        } => WireProgressEvent::Download {
            bytes: *bytes,
            total: *total,
            fraction: fraction.map(f64::from),
        },
        ProgressEvent::Install { fraction } => WireProgressEvent::Install {
            fraction: fraction.map(f64::from),
        },
        ProgressEvent::Message(text) => WireProgressEvent::Message { text: text.clone() },
    }
}

/// Formats one provider log line for `ServerMsg::LogChunk`:
/// `"[<stream>] <text>"`.
pub fn format_log_line(stream: LogStream, text: &str) -> String {
    format!("[{}] {text}", stream.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wingui_core::{AgreementKind, ProviderStatus};

    fn winget() -> ProviderId {
        ProviderId::new("winget").unwrap()
    }

    fn spec() -> OpSpec {
        OpSpec {
            provider: "winget".to_owned(),
            id: "7zip.7zip".to_owned(),
            source: Some("winget".to_owned()),
            version: Some("24.09".to_owned()),
            scope: WireScope::Machine,
            mode: WireInstallMode::Silent,
            install_location: Some(r"C:\Program Files\7-Zip".to_owned()),
            accept_package_agreements: true,
            skip_dependencies: true,
        }
    }

    #[test]
    fn install_spec_maps_every_field() {
        let request = to_install_request(&spec(), &winget()).unwrap();
        assert_eq!(request.package.provider, winget());
        assert_eq!(request.package.id, "7zip.7zip");
        assert_eq!(request.package.source.as_deref(), Some("winget"));
        assert_eq!(request.version, Some(Version::new("24.09")));
        assert_eq!(request.scope, InstallScope::Machine);
        assert_eq!(request.mode, InstallMode::Silent);
        assert_eq!(
            request.install_location.as_deref(),
            Some(r"C:\Program Files\7-Zip")
        );
        assert!(request.accept_package_agreements);
        assert!(request.skip_dependencies);
    }

    #[test]
    fn scopes_map_and_unknown_is_rejected() {
        let mut s = spec();
        s.scope = WireScope::User;
        assert_eq!(
            to_install_request(&s, &winget()).unwrap().scope,
            InstallScope::User
        );
        s.scope = WireScope::Machine;
        assert_eq!(
            to_install_request(&s, &winget()).unwrap().scope,
            InstallScope::Machine
        );
        s.scope = WireScope::Any;
        assert_eq!(
            to_install_request(&s, &winget()).unwrap().scope,
            InstallScope::Any
        );
        s.scope = WireScope::Default;
        assert_eq!(
            to_install_request(&s, &winget()).unwrap().scope,
            InstallScope::Any
        );
        s.scope = WireScope::Unknown;
        let err = to_install_request(&s, &winget()).unwrap_err();
        assert!(err.message().contains("unknown"), "unexpected error: {err}");
    }

    #[test]
    fn modes_map_one_to_one() {
        let mut s = spec();
        for (wire, core) in [
            (WireInstallMode::Default, InstallMode::Default),
            (WireInstallMode::Silent, InstallMode::Silent),
            (WireInstallMode::Interactive, InstallMode::Interactive),
        ] {
            s.mode = wire;
            assert_eq!(to_install_request(&s, &winget()).unwrap().mode, core);
        }
    }

    #[test]
    fn provider_must_match_helper_provider() {
        let mut s = spec();
        s.provider = "fake".to_owned();
        let err = to_install_request(&s, &winget()).unwrap_err();
        assert!(err.message().contains("unsupported provider"), "{err}");

        s.provider = String::new();
        assert!(to_install_request(&s, &winget()).is_err());

        // The rewrite helper (T4.2) passes the provider's own id.
        s.provider = "fake".to_owned();
        let fake = ProviderId::new("fake").unwrap();
        assert!(to_install_request(&s, &fake).is_ok());
    }

    #[test]
    fn empty_and_invalid_ids_and_versions_are_rejected() {
        let mut s = spec();
        s.id.clear();
        assert!(to_install_request(&s, &winget()).is_err());
        s.id = "   ".to_owned();
        assert!(to_install_request(&s, &winget()).is_err());
        // Internal spaces are valid since T2.2 (ARP-style ids); control characters are not.
        s.id = "bad\nid".to_owned();
        assert!(to_install_request(&s, &winget()).is_err());

        let mut s = spec();
        s.version = Some(String::new());
        assert!(to_install_request(&s, &winget()).is_err());
        s.version = Some("1.0\n".to_owned());
        assert!(to_install_request(&s, &winget()).is_err());

        let mut s = spec();
        s.source = Some("bad source".to_owned());
        assert!(to_install_request(&s, &winget()).is_err());
    }

    #[test]
    fn install_location_is_validated_and_only_accepted_for_install() {
        let mut s = spec();
        s.install_location = Some("relative/path".to_owned());
        assert!(to_install_request(&s, &winget()).is_err());

        // Install without location is fine.
        let mut clean = spec();
        clean.install_location = None;
        assert!(to_install_request(&clean, &winget()).is_ok());

        // Uninstall/Upgrade reject a location.
        assert!(to_uninstall_request(&s, &winget()).is_err());
        assert!(to_upgrade_request(&s, &winget()).is_err());
        let mut clean_uninstall = clean.clone();
        clean_uninstall.version = None;
        assert!(to_uninstall_request(&clean_uninstall, &winget()).is_ok());
        assert!(to_upgrade_request(&clean, &winget()).is_ok());
    }

    #[test]
    fn uninstall_maps_fields_and_rejects_version() {
        let mut s = spec();
        s.version = None;
        s.install_location = None;
        s.scope = WireScope::User;
        s.mode = WireInstallMode::Interactive;
        let request = to_uninstall_request(&s, &winget()).unwrap();
        assert_eq!(request.package.id, "7zip.7zip");
        assert_eq!(request.package.source.as_deref(), Some("winget"));
        assert_eq!(request.scope, InstallScope::User);
        assert_eq!(request.mode, InstallMode::Interactive);

        s.version = Some("1.0".to_owned());
        let err = to_uninstall_request(&s, &winget()).unwrap_err();
        assert!(err.message().contains("version"), "{err}");
    }

    #[test]
    fn upgrade_maps_fields() {
        let mut s = spec();
        s.install_location = None;
        s.scope = WireScope::User;
        s.mode = WireInstallMode::Default;
        s.accept_package_agreements = false;
        s.skip_dependencies = false;
        let request = to_upgrade_request(&s, &winget()).unwrap();
        assert_eq!(request.package.id, "7zip.7zip");
        assert_eq!(request.version, Some(Version::new("24.09")));
        assert_eq!(request.scope, InstallScope::User);
        assert_eq!(request.mode, InstallMode::Default);
        assert!(!request.accept_package_agreements);
        assert!(!request.skip_dependencies);
    }

    #[test]
    fn convert_error_becomes_invalid_request_helper_error() {
        let err = ConvertError::new("bad spec");
        assert_eq!(err.message(), "bad spec");
        let helper = err.into_helper_error();
        assert_eq!(helper.code, "invalid_request");
        assert_eq!(helper.message, "bad spec");
        assert!(!helper.retryable);
        assert_eq!(helper.details, None);
    }

    #[test]
    fn outcome_maps_all_fields() {
        let outcome = OpOutcome {
            installed_version: Some(Version::new("1.2.3")),
            reboot_required: true,
            already_satisfied: false,
            message: Some("done".to_owned()),
        };
        let wire = outcome_to_proto(&outcome);
        assert_eq!(wire.installed_version.as_deref(), Some("1.2.3"));
        assert!(wire.reboot_required);
        assert!(!wire.already_satisfied);
        assert_eq!(wire.message.as_deref(), Some("done"));

        let empty = outcome_to_proto(&OpOutcome::success());
        assert_eq!(empty.installed_version, None);
        assert!(!empty.reboot_required);
        assert!(!empty.already_satisfied);
        assert_eq!(empty.message, None);
    }

    #[test]
    fn progress_events_map_all_variants() {
        assert_eq!(
            progress_event_to_proto(&ProgressEvent::Phase(Phase::Preparing)),
            WireProgressEvent::Phase {
                phase: "preparing".to_owned()
            }
        );
        assert_eq!(
            progress_event_to_proto(&ProgressEvent::Phase(Phase::Downloading)),
            WireProgressEvent::Phase {
                phase: "downloading".to_owned()
            }
        );
        assert_eq!(
            progress_event_to_proto(&ProgressEvent::Phase(Phase::Installing)),
            WireProgressEvent::Phase {
                phase: "installing".to_owned()
            }
        );
        assert_eq!(
            progress_event_to_proto(&ProgressEvent::Phase(Phase::Finalizing)),
            WireProgressEvent::Phase {
                phase: "finalizing".to_owned()
            }
        );
        assert_eq!(
            progress_event_to_proto(&ProgressEvent::Download {
                bytes: 512,
                total: Some(1024),
                fraction: Some(0.5),
            }),
            WireProgressEvent::Download {
                bytes: 512,
                total: Some(1024),
                fraction: Some(0.5),
            }
        );
        assert_eq!(
            progress_event_to_proto(&ProgressEvent::Install {
                fraction: Some(0.75)
            }),
            WireProgressEvent::Install {
                fraction: Some(0.75)
            }
        );
        assert_eq!(
            progress_event_to_proto(&ProgressEvent::Install { fraction: None }),
            WireProgressEvent::Install { fraction: None }
        );
        assert_eq!(
            progress_event_to_proto(&ProgressEvent::Message("waiting".to_owned())),
            WireProgressEvent::Message {
                text: "waiting".to_owned()
            }
        );
    }

    #[test]
    fn provider_error_maps_to_helper_error_with_details() {
        let error = ProviderError::InstallerFailed {
            hresult: Some(-2147024891),
            exit_code: Some(1603),
            message: "fatal".to_owned(),
        };
        let helper = provider_error_to_helper_error(&error);
        assert_eq!(helper.code, "installer_failed");
        assert_eq!(helper.message, error.to_string());
        assert!(!helper.retryable);
        assert_eq!(
            helper.details,
            Some(json!({
                "installer_failed": {
                    "hresult": -2147024891i64,
                    "exit_code": 1603,
                    "message": "fatal"
                }
            }))
        );

        let download = ProviderError::Download {
            message: "reset".to_owned(),
            url: Some("https://example.invalid/a.msi".to_owned()),
            hresult: None,
        };
        let helper = provider_error_to_helper_error(&download);
        assert_eq!(helper.code, "download_failed");
        assert!(helper.retryable);
        assert_eq!(
            helper.details.as_ref().unwrap()["download"]["url"],
            "https://example.invalid/a.msi"
        );

        let cancelled = provider_error_to_helper_error(&ProviderError::Cancelled);
        assert_eq!(cancelled.code, "cancelled");
        assert!(!cancelled.retryable);
        assert_eq!(cancelled.details, Some(json!("cancelled")));

        let agreements = provider_error_to_helper_error(&ProviderError::AgreementsRequired {
            kind: AgreementKind::Package,
            package: None,
            source_id: None,
        });
        assert_eq!(agreements.code, "agreements_required");
        assert!(!agreements.retryable);
        assert!(agreements.details.is_some());
    }

    #[test]
    fn log_line_formats_with_stream_prefix() {
        assert_eq!(
            format_log_line(LogStream::Stdout, "hello"),
            "[stdout] hello"
        );
        assert_eq!(format_log_line(LogStream::Stderr, "oops"), "[stderr] oops");
        assert_eq!(format_log_line(LogStream::System, "done"), "[system] done");
    }

    #[test]
    fn provider_status_is_not_needed_for_error_mapping() {
        // Sanity check that ProviderStatus is reachable without conversion
        // helpers; the helper reads the version from Ready(info).
        let status = ProviderStatus::Ready(wingui_core::ProviderInfo {
            id: winget(),
            name: "Windows Package Manager".to_owned(),
            version: Some("1.9.25200".to_owned()),
            cli_available: Some(true),
        });
        assert!(status.is_ready());
    }
}
