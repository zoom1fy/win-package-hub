//! Elevated helper broker (T4.2).
//!
//! Machine-scope mutations (`InstallRequest`/`UninstallRequest`/`UpgradeRequest` with
//! `InstallScope::Machine`) are executed by `win-package-hub-helper.exe`, a separate elevated process
//! that talks to the runtime over a named pipe using [`helper_proto`] frames. This module
//! contains:
//!
//! * public runtime types: [`HelperState`], [`ElevationConfig`], the injectable transport
//!   traits ([`HelperTransport`], [`HelperReader`], [`HelperWriter`], [`HelperProcess`]) and
//!   [`BrokerError`];
//! * pure conversion helpers between `wingui-core` requests/progress/outcomes and the helper
//!   wire DTOs;
//! * the broker itself ([`ElevationBroker`]) and the production pipe transport
//!   ([`PipeHelperTransport`], Windows only).
//!
//! The transport is injectable so the broker can be tested without launching the elevated
//! executable (no UAC, no helper process).

mod broker;
mod transport;
pub(crate) use transport::current_client_sid;
#[cfg(windows)]
pub use transport::PipeHelperTransport;
pub use transport::{
    build_helper_args, build_pipe_name, default_helper_transport, resolve_helper_path,
    HELPER_EXE_NAME, HELPER_PATH_ENV,
};

pub use broker::ElevationBroker;

use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wingui_core::{
    InstallMode, InstallRequest, InstallScope, JobId, LogStream, OpOutcome, Phase, ProgressEvent,
    UninstallRequest, UpgradeRequest, Version,
};

use crate::jobs::{InterruptReason, JobError, JobRequest};

use helper_proto::{
    ClientMsg, HelloAck, InstallMode as WireInstallMode, OpOutcome as WireOpOutcome, OpSpec,
    ProgressEvent as WireProgressEvent, Scope as WireScope, ServerMsg,
};

/// Lifecycle of the elevated helper connection as observed by the runtime/UI.
///
/// Serialized internally tagged by `state` in `snake_case`:
/// `{"state":"inactive"}`, `{"state":"starting"}`,
/// `{"state":"active","version":"0.1.0","winget_version":null,"pid":1234}`,
/// `{"state":"unavailable","code":"helper_uac_declined","message":"..."}`.
/// Optional `active` fields are omitted when `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HelperState {
    /// No helper connection is open (initial state, after stop, or after the helper exited
    /// on its own idle timeout).
    #[default]
    Inactive,
    /// The broker is launching the helper (UAC prompt), connecting to its pipe, or
    /// performing the `Hello`/`HelloAck` handshake.
    Starting,
    /// A helper connection is established and the handshake succeeded.
    Active {
        /// Version reported by the helper in `HelloAck.helper_version`.
        version: String,
        /// Version of the winget provider wired into the helper, when reported.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        winget_version: Option<String>,
        /// Process id of the helper, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pid: Option<u32>,
    },
    /// The last launch/connect/handshake/job attempt failed at the helper level. The next
    /// elevated job will try to launch the helper again.
    Unavailable {
        /// Stable machine-readable code (`helper_not_found`, `helper_uac_declined`,
        /// `helper_launch_failed`, `helper_connect_timeout`, `helper_handshake_failed`,
        /// `helper_version_mismatch`, `helper_protocol_error`, `helper_timeout`,
        /// `helper_lost`, `helper_busy`, ...).
        code: String,
        /// Human-readable diagnostic (never parsed by the UI).
        message: String,
    },
}

impl HelperState {
    /// `true` when a helper connection is established and active.
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active { .. })
    }
}

/// Tunables of the [`ElevationBroker`].
#[derive(Debug, Clone)]
pub struct ElevationConfig {
    /// Application version sent in `ClientHello.app_version` and expected back in
    /// `HelloAck.helper_version`. Defaults to the runtime crate version.
    pub app_version: String,
    /// Deadline passed to the transport for connecting to the helper pipe after launch
    /// (default 120 s).
    pub launch_timeout: Duration,
    /// Maximum wait for `HelloAck` after `Hello` (default 10 s).
    pub handshake_timeout: Duration,
    /// Maximum wait for `Accepted` after sending a mutation request (default 60 s).
    pub accepted_timeout: Duration,
    /// Interval between `Ping` frames while a job is active (default 10 s). The helper's
    /// idle timeout (10 minutes) cancels an active job when the client goes silent.
    pub heartbeat_interval: Duration,
    /// Maximum wait for the terminal frame after sending `Cancel` (default 30 s).
    pub cancel_timeout: Duration,
    /// Graceful wait for the helper process to exit after `Shutdown` before it is
    /// terminated (default 3 s).
    pub shutdown_timeout: Duration,
}

impl Default for ElevationConfig {
    fn default() -> Self {
        Self {
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            launch_timeout: Duration::from_secs(120),
            handshake_timeout: Duration::from_secs(10),
            accepted_timeout: Duration::from_secs(60),
            heartbeat_interval: Duration::from_secs(10),
            cancel_timeout: Duration::from_secs(30),
            shutdown_timeout: Duration::from_secs(3),
        }
    }
}

/// Parameters of one elevated helper launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperLaunchRequest {
    /// Named pipe the helper must create (`win-package-hub-helper-<pid>-<random>`).
    pub pipe_name: String,
    /// 64 hex character nonce binding the pipe connection to this launch.
    pub nonce: String,
    /// Application version expected by the helper handshake.
    pub app_version: String,
    /// SID of the current user; the helper builds the pipe DACL for this SID.
    pub client_sid: String,
    /// Deadline for connecting to the helper pipe after the process was launched.
    pub connect_timeout: Duration,
}

/// A connected helper transport (not yet handshaken).
pub struct HelperConnection {
    /// Incoming frame source (`ServerMsg`).
    pub reader: Box<dyn HelperReader>,
    /// Outgoing frame sink (`ClientMsg`).
    pub writer: Box<dyn HelperWriter>,
    /// Process id of the helper, when known.
    pub pid: Option<u32>,
    /// Handle to the helper process for termination / graceful exit waiting.
    pub process: Option<Box<dyn HelperProcess>>,
}

impl fmt::Debug for HelperConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HelperConnection")
            .field("pid", &self.pid)
            .field("has_process", &self.process.is_some())
            .finish_non_exhaustive()
    }
}

/// Reads helper frames. EOF and transport failures are reported as
/// [`HelperTransportError::Closed`].
#[async_trait]
pub trait HelperReader: Send {
    /// Receives the next helper frame.
    async fn recv(&mut self) -> Result<ServerMsg, HelperTransportError>;
}

/// Writes helper frames.
#[async_trait]
pub trait HelperWriter: Send {
    /// Sends one client frame.
    async fn send(&mut self, msg: ClientMsg) -> Result<(), HelperTransportError>;
}

/// Handle to the launched helper process.
pub trait HelperProcess: Send + Sync {
    /// Process id.
    fn pid(&self) -> u32;
    /// Terminates the process (`TerminateProcess` on Windows).
    fn terminate(&self);
    /// Waits up to `timeout` for the process to exit; returns `true` if it exited.
    fn wait(&self, timeout: Duration) -> bool;
}

/// Factory of helper connections. Injected into [`ElevationBroker`] so tests can use a fake
/// transport without launching `win-package-hub-helper.exe`.
#[async_trait]
pub trait HelperTransport: Send + Sync {
    /// Launches the helper and connects to its pipe. The returned connection is **not**
    /// handshaken yet; the broker performs `Hello`/`HelloAck`.
    async fn launch(
        &self,
        request: HelperLaunchRequest,
    ) -> Result<HelperConnection, HelperLaunchError>;
}

/// Launch/connect failures reported by a [`HelperTransport`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HelperLaunchError {
    /// The user declined the UAC prompt (`ERROR_CANCELLED`).
    #[error("elevation was declined by the user (UAC)")]
    Cancelled,
    /// The helper executable does not exist.
    #[error("helper executable not found: {0}")]
    NotFound(String),
    /// The helper process could not be started, exited before connecting, or the pipe
    /// could not be opened for a non-timeout reason.
    #[error("failed to launch the helper: {0}")]
    LaunchFailed(String),
    /// No connection to the helper pipe was established within the deadline.
    #[error("timed out connecting to the helper: {0}")]
    ConnectTimeout(String),
    /// Any other launch failure (for example the current user SID could not be resolved).
    #[error("helper launch error: {0}")]
    Other(String),
}

/// Frame-level transport failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HelperTransportError {
    /// The pipe reached EOF or was closed/broken; the helper is gone.
    #[error("helper connection closed: {0}")]
    Closed(String),
    /// Underlying I/O failure.
    #[error("helper transport I/O error: {0}")]
    Io(String),
    /// The helper sent a malformed/oversized frame.
    #[error("helper protocol error: {0}")]
    Protocol(String),
}

/// Mutation sent to the helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ElevatedAction {
    /// Install a package.
    Install,
    /// Uninstall a package.
    Uninstall,
    /// Upgrade a package.
    Upgrade,
}

impl ElevatedAction {
    /// Stable lowercase name used in logs/tests.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Uninstall => "uninstall",
            Self::Upgrade => "upgrade",
        }
    }

    /// Builds the request frame for this action.
    pub fn request_message(self, job_id: JobId, spec: OpSpec) -> ClientMsg {
        let job_id = job_id.as_uuid();
        match self {
            Self::Install => ClientMsg::Install { job_id, spec },
            Self::Uninstall => ClientMsg::Uninstall { job_id, spec },
            Self::Upgrade => ClientMsg::Upgrade { job_id, spec },
        }
    }
}

/// Helper-level failure of an elevated job.
#[derive(Debug, Clone, PartialEq)]
pub enum BrokerError {
    /// The job was cancelled (by the user or because its cancellation token fired during
    /// launch/handshake). The helper connection, if established, remains usable.
    Cancelled,
    /// The helper connection was lost while the job was running (EOF, broken pipe, or the
    /// helper process died). The installer may have continued; the job is interrupted.
    HelperLost,
    /// Launching or connecting to the helper failed.
    Launch(HelperLaunchError),
    /// The `Hello`/`HelloAck` handshake failed or returned a mismatched version/protocol.
    Handshake {
        /// Stable state/error code (`helper_version_mismatch`, `helper_protocol_error`,
        /// `helper_handshake_failed`).
        code: String,
        /// Human-readable diagnostic.
        message: String,
    },
    /// A broker-level timeout (`"handshake"`, `"accepted"`, ...).
    Timeout(String),
    /// The helper violated the protocol (unexpected frame, `unknown_job`, connection-level
    /// error after the handshake).
    Protocol(String),
    /// Terminal error reported by the helper for this job (provider error codes such as
    /// `installer_failed`, `requires_elevation`, `blocked_by_policy`, ...).
    Helper {
        /// Stable machine-readable code.
        code: String,
        /// Human-readable diagnostic.
        message: String,
        /// Whether retrying may succeed.
        retryable: bool,
        /// Structured diagnostics from the helper (serialized provider error).
        details: Option<Value>,
    },
    /// The helper reported `busy` (another job is active on the connection).
    Busy,
    /// The helper rejected the request as invalid before accepting it.
    InvalidRequest(String),
}

impl BrokerError {
    /// Stable helper-state code for failures that leave the connection unusable.
    pub fn state_code(&self) -> Option<&'static str> {
        match self {
            Self::Cancelled => Some("inactive"),
            Self::HelperLost => Some("helper_lost"),
            Self::Launch(error) => Some(launch_error_code(error)),
            Self::Handshake { code, .. } => match code.as_str() {
                "helper_version_mismatch" => Some("helper_version_mismatch"),
                "helper_protocol_error" => Some("helper_protocol_error"),
                _ => Some("helper_handshake_failed"),
            },
            Self::Timeout(_) => Some("helper_timeout"),
            Self::Protocol(_) => Some("helper_protocol_error"),
            Self::Busy => Some("helper_busy"),
            Self::Helper { .. } | Self::InvalidRequest(_) => None,
        }
    }

    /// `HelperState` to publish when this error breaks the current connection (or when a
    /// launch failed). Returns `None` for job-level errors that keep the connection active.
    pub fn failure_state(&self) -> Option<HelperState> {
        match self {
            Self::Helper { .. } | Self::InvalidRequest(_) => None,
            Self::Cancelled => Some(HelperState::Inactive),
            other => Some(HelperState::Unavailable {
                code: other.state_code().unwrap_or("helper_error").to_owned(),
                message: other.to_string(),
            }),
        }
    }

    /// Maps a non-connection error to the [`JobError`] stored in the job snapshot.
    ///
    /// `Cancelled` maps to `cancelled` and `HelperLost` to `interrupted.helper_lost`; the
    /// job queue treats those two as `Cancelled` and `Interrupted { HelperLost }`
    /// respectively and only uses this method for the remaining variants.
    pub fn to_job_error(&self) -> JobError {
        match self {
            Self::Cancelled => JobError {
                code: "cancelled".to_owned(),
                message: "job was cancelled".to_owned(),
                retryable: false,
                details: None,
            },
            Self::HelperLost => JobError::interrupted(InterruptReason::HelperLost),
            Self::Launch(error) => JobError {
                code: launch_error_code(error).to_owned(),
                message: error.to_string(),
                retryable: launch_error_retryable(error),
                details: None,
            },
            Self::Handshake { code, message } => JobError {
                code: code.clone(),
                message: message.clone(),
                retryable: false,
                details: None,
            },
            Self::Timeout(stage) => JobError {
                code: "helper_timeout".to_owned(),
                message: format!("timed out waiting for the helper ({stage})"),
                retryable: true,
                details: None,
            },
            Self::Protocol(message) => JobError {
                code: "helper_protocol_error".to_owned(),
                message: message.clone(),
                retryable: false,
                details: None,
            },
            Self::Helper {
                code,
                message,
                retryable,
                details,
            } => JobError {
                code: code.clone(),
                message: message.clone(),
                retryable: *retryable,
                details: details.clone(),
            },
            Self::Busy => JobError {
                code: "helper_busy".to_owned(),
                message: "the helper is busy with another job".to_owned(),
                retryable: true,
                details: None,
            },
            Self::InvalidRequest(message) => JobError {
                code: "invalid_request".to_owned(),
                message: message.clone(),
                retryable: false,
                details: None,
            },
        }
    }
}

impl fmt::Display for BrokerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("job was cancelled"),
            Self::HelperLost => f.write_str("the elevated helper connection was lost"),
            Self::Launch(error) => write!(f, "{error}"),
            Self::Handshake { code, message } => write!(f, "{code}: {message}"),
            Self::Timeout(stage) => write!(f, "timed out waiting for the helper ({stage})"),
            Self::Protocol(message) => write!(f, "helper protocol error: {message}"),
            Self::Helper { code, message, .. } => write!(f, "helper error [{code}]: {message}"),
            Self::Busy => f.write_str("the helper is busy with another job"),
            Self::InvalidRequest(message) => write!(f, "invalid helper request: {message}"),
        }
    }
}

impl std::error::Error for BrokerError {}

/// Stable job/state error code for a launch failure.
pub fn launch_error_code(error: &HelperLaunchError) -> &'static str {
    match error {
        HelperLaunchError::Cancelled => "helper_uac_declined",
        HelperLaunchError::NotFound(_) => "helper_not_found",
        HelperLaunchError::ConnectTimeout(_) => "helper_connect_timeout",
        HelperLaunchError::LaunchFailed(_) | HelperLaunchError::Other(_) => "helper_launch_failed",
    }
}

/// Whether retrying the job after a launch failure may succeed without user action.
pub fn launch_error_retryable(error: &HelperLaunchError) -> bool {
    matches!(
        error,
        HelperLaunchError::ConnectTimeout(_)
            | HelperLaunchError::LaunchFailed(_)
            | HelperLaunchError::Other(_)
    )
}

fn wire_scope(scope: InstallScope) -> WireScope {
    match scope {
        InstallScope::User => WireScope::User,
        InstallScope::Machine => WireScope::Machine,
        InstallScope::Any => WireScope::Any,
    }
}

fn wire_mode(mode: InstallMode) -> WireInstallMode {
    match mode {
        InstallMode::Default => WireInstallMode::Default,
        InstallMode::Silent => WireInstallMode::Silent,
        InstallMode::Interactive => WireInstallMode::Interactive,
    }
}

/// Converts a validated core [`InstallRequest`] into the helper wire [`OpSpec`].
pub fn install_op_spec(request: &InstallRequest) -> OpSpec {
    OpSpec {
        provider: request.package.provider.as_str().to_owned(),
        id: request.package.id.clone(),
        source: request.package.source.clone(),
        version: request.version.as_ref().map(|v| v.as_str().to_owned()),
        scope: wire_scope(request.scope),
        mode: wire_mode(request.mode),
        install_location: request.install_location.clone(),
        accept_package_agreements: request.accept_package_agreements,
        skip_dependencies: request.skip_dependencies,
    }
}

/// Converts a validated core [`UninstallRequest`] into the helper wire [`OpSpec`].
///
/// Uninstall requests carry no version, install location, agreements flag or dependency
/// flag; those wire fields are left empty/`false` (the helper rejects non-empty ones).
pub fn uninstall_op_spec(request: &UninstallRequest) -> OpSpec {
    OpSpec {
        provider: request.package.provider.as_str().to_owned(),
        id: request.package.id.clone(),
        source: request.package.source.clone(),
        version: None,
        scope: wire_scope(request.scope),
        mode: wire_mode(request.mode),
        install_location: None,
        accept_package_agreements: false,
        skip_dependencies: false,
    }
}

/// Converts a validated core [`UpgradeRequest`] into the helper wire [`OpSpec`].
///
/// Upgrade requests carry no install location; that wire field is left empty (the helper
/// rejects a non-empty one).
pub fn upgrade_op_spec(request: &UpgradeRequest) -> OpSpec {
    OpSpec {
        provider: request.package.provider.as_str().to_owned(),
        id: request.package.id.clone(),
        source: request.package.source.clone(),
        version: request.version.as_ref().map(|v| v.as_str().to_owned()),
        scope: wire_scope(request.scope),
        mode: wire_mode(request.mode),
        install_location: None,
        accept_package_agreements: request.accept_package_agreements,
        skip_dependencies: request.skip_dependencies,
    }
}

/// Returns the helper action and wire [`OpSpec`] for a stored job request.
pub fn op_spec_for_request(request: &JobRequest) -> (ElevatedAction, OpSpec) {
    match request {
        JobRequest::Install(request) => (ElevatedAction::Install, install_op_spec(request)),
        JobRequest::Uninstall(request) => (ElevatedAction::Uninstall, uninstall_op_spec(request)),
        JobRequest::Upgrade(request) => (ElevatedAction::Upgrade, upgrade_op_spec(request)),
    }
}

/// Converts a helper wire progress event into the core progress event.
///
/// Unknown phase names are ignored (`None`).
pub fn map_progress_event(event: WireProgressEvent) -> Option<ProgressEvent> {
    match event {
        WireProgressEvent::Phase { phase } => match phase.as_str() {
            "preparing" => Some(ProgressEvent::Phase(Phase::Preparing)),
            "downloading" => Some(ProgressEvent::Phase(Phase::Downloading)),
            "installing" => Some(ProgressEvent::Phase(Phase::Installing)),
            "finalizing" => Some(ProgressEvent::Phase(Phase::Finalizing)),
            _ => None,
        },
        WireProgressEvent::Download {
            bytes,
            total,
            fraction,
        } => Some(ProgressEvent::Download {
            bytes,
            total,
            fraction: fraction.map(|value| value as f32),
        }),
        WireProgressEvent::Install { fraction } => Some(ProgressEvent::Install {
            fraction: fraction.map(|value| value as f32),
        }),
        WireProgressEvent::Message { text } => Some(ProgressEvent::Message(text)),
    }
}

/// Converts a helper wire outcome into the core [`OpOutcome`].
pub fn map_outcome(outcome: WireOpOutcome) -> OpOutcome {
    OpOutcome {
        installed_version: outcome.installed_version.map(Version::new),
        reboot_required: outcome.reboot_required,
        already_satisfied: outcome.already_satisfied,
        message: outcome.message,
    }
}

/// Splits one helper log line (`"[<stream>] <text>"`, produced by the helper's
/// `format_log_line`) into the core stream and the text without the prefix.
///
/// Unknown prefixes are kept verbatim and attributed to [`LogStream::System`].
pub fn parse_helper_log_line(line: &str) -> (LogStream, &str) {
    if let Some(rest) = line.strip_prefix("[stdout] ") {
        (LogStream::Stdout, rest)
    } else if let Some(rest) = line.strip_prefix("[stderr] ") {
        (LogStream::Stderr, rest)
    } else if let Some(rest) = line.strip_prefix("[system] ") {
        (LogStream::System, rest)
    } else {
        (LogStream::System, line)
    }
}

/// Disposes a connection that was never handed to the connection tasks (for example a late
/// launch result after the job was cancelled). Terminates the helper process when asked
/// and closes both pipe halves.
pub fn dispose_helper_connection(connection: HelperConnection, terminate: bool) {
    if terminate {
        if let Some(process) = &connection.process {
            process.terminate();
        }
    }
    drop(connection);
}

/// Returns the `HelloAck` protocol/version check result without side effects.
///
/// Used by the broker right after receiving `HelloAck`; exposed for tests.
pub fn validate_hello_ack(
    ack: &HelloAck,
    expected_protocol: u32,
    expected_app_version: &str,
) -> Result<(), BrokerError> {
    if ack.protocol != expected_protocol {
        return Err(BrokerError::Handshake {
            code: "helper_protocol_error".to_owned(),
            message: format!(
                "helper speaks protocol {} but the runtime expects {expected_protocol}",
                ack.protocol
            ),
        });
    }
    if ack.helper_version != expected_app_version {
        return Err(BrokerError::Handshake {
            code: "helper_version_mismatch".to_owned(),
            message: format!(
                "helper version `{}` does not match application version `{expected_app_version}`",
                ack.helper_version
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wingui_core::{PackageRef, ProviderId};

    fn package() -> PackageRef {
        PackageRef::new(ProviderId::new("winget").unwrap(), "7zip.7zip").with_source("winget")
    }

    #[test]
    fn helper_state_json_shapes_and_round_trip() {
        let inactive = serde_json::to_value(HelperState::Inactive).unwrap();
        assert_eq!(inactive, json!({"state": "inactive"}));
        assert_eq!(
            serde_json::from_value::<HelperState>(inactive).unwrap(),
            HelperState::Inactive
        );
        assert_eq!(
            serde_json::to_value(HelperState::Starting).unwrap(),
            json!({"state": "starting"})
        );
        let active = HelperState::Active {
            version: "0.1.0".into(),
            winget_version: Some("1.9.25200".into()),
            pid: Some(4242),
        };
        let json = serde_json::to_value(&active).unwrap();
        assert_eq!(
            json,
            json!({"state": "active", "version": "0.1.0", "winget_version": "1.9.25200", "pid": 4242})
        );
        assert_eq!(serde_json::from_value::<HelperState>(json).unwrap(), active);
        let minimal = HelperState::Active {
            version: "0.1.0".into(),
            winget_version: None,
            pid: None,
        };
        assert_eq!(
            serde_json::to_value(&minimal).unwrap(),
            json!({"state": "active", "version": "0.1.0"})
        );
        let unavailable = HelperState::Unavailable {
            code: "helper_uac_declined".into(),
            message: "declined".into(),
        };
        let json = serde_json::to_value(&unavailable).unwrap();
        assert_eq!(
            json,
            json!({"state": "unavailable", "code": "helper_uac_declined", "message": "declined"})
        );
        assert_eq!(
            serde_json::from_value::<HelperState>(json).unwrap(),
            unavailable
        );
    }

    #[test]
    fn install_op_spec_maps_all_fields() {
        let request = InstallRequest {
            package: package(),
            version: Some(Version::new("24.09")),
            scope: InstallScope::Machine,
            mode: InstallMode::Silent,
            install_location: Some(r"C:\Program Files\7-Zip".into()),
            accept_package_agreements: true,
            skip_dependencies: true,
        };
        let spec = install_op_spec(&request);
        assert_eq!(
            spec,
            OpSpec {
                provider: "winget".into(),
                id: "7zip.7zip".into(),
                source: Some("winget".into()),
                version: Some("24.09".into()),
                scope: WireScope::Machine,
                mode: WireInstallMode::Silent,
                install_location: Some(r"C:\Program Files\7-Zip".into()),
                accept_package_agreements: true,
                skip_dependencies: true,
            }
        );
        for (scope, expected) in [
            (InstallScope::User, WireScope::User),
            (InstallScope::Machine, WireScope::Machine),
            (InstallScope::Any, WireScope::Any),
        ] {
            let mut request = request.clone();
            request.scope = scope;
            assert_eq!(install_op_spec(&request).scope, expected);
        }
        for (mode, expected) in [
            (InstallMode::Default, WireInstallMode::Default),
            (InstallMode::Silent, WireInstallMode::Silent),
            (InstallMode::Interactive, WireInstallMode::Interactive),
        ] {
            let mut request = request.clone();
            request.mode = mode;
            assert_eq!(install_op_spec(&request).mode, expected);
        }
    }

    #[test]
    fn uninstall_and_upgrade_op_specs_map_fields_and_drop_unsupported_ones() {
        let uninstall = UninstallRequest {
            package: package(),
            scope: InstallScope::Machine,
            mode: InstallMode::Interactive,
        };
        let spec = uninstall_op_spec(&uninstall);
        assert_eq!(
            spec,
            OpSpec {
                provider: "winget".into(),
                id: "7zip.7zip".into(),
                source: Some("winget".into()),
                version: None,
                scope: WireScope::Machine,
                mode: WireInstallMode::Interactive,
                install_location: None,
                accept_package_agreements: false,
                skip_dependencies: false,
            }
        );

        let upgrade = UpgradeRequest {
            package: package(),
            version: Some(Version::new("2.0")),
            scope: InstallScope::Machine,
            mode: InstallMode::Silent,
            accept_package_agreements: true,
            skip_dependencies: true,
        };
        let spec = upgrade_op_spec(&upgrade);
        assert_eq!(
            spec,
            OpSpec {
                provider: "winget".into(),
                id: "7zip.7zip".into(),
                source: Some("winget".into()),
                version: Some("2.0".into()),
                scope: WireScope::Machine,
                mode: WireInstallMode::Silent,
                install_location: None,
                accept_package_agreements: true,
                skip_dependencies: true,
            }
        );

        let (action, spec) = op_spec_for_request(&JobRequest::Upgrade(upgrade));
        assert_eq!(action, ElevatedAction::Upgrade);
        assert_eq!(spec.version.as_deref(), Some("2.0"));
        let (action, _) = op_spec_for_request(&JobRequest::Uninstall(uninstall));
        assert_eq!(action, ElevatedAction::Uninstall);
        let (action, _) = op_spec_for_request(&JobRequest::Install(InstallRequest::new(package())));
        assert_eq!(action, ElevatedAction::Install);
    }

    #[test]
    fn helper_log_line_prefixes_are_stripped_once() {
        assert_eq!(
            parse_helper_log_line("[stdout] hello"),
            (LogStream::Stdout, "hello")
        );
        assert_eq!(
            parse_helper_log_line("[stderr] oops: [stdout] inner"),
            (LogStream::Stderr, "oops: [stdout] inner")
        );
        assert_eq!(
            parse_helper_log_line("[system] done"),
            (LogStream::System, "done")
        );
        assert_eq!(
            parse_helper_log_line("plain line"),
            (LogStream::System, "plain line")
        );
        assert_eq!(
            parse_helper_log_line("[unknown] line"),
            (LogStream::System, "[unknown] line")
        );
    }

    #[test]
    fn progress_events_and_outcome_map_to_core() {
        assert_eq!(
            map_progress_event(WireProgressEvent::Phase {
                phase: "downloading".into()
            }),
            Some(ProgressEvent::Phase(Phase::Downloading))
        );
        assert_eq!(
            map_progress_event(WireProgressEvent::Phase {
                phase: "mystery".into()
            }),
            None
        );
        assert_eq!(
            map_progress_event(WireProgressEvent::Download {
                bytes: 50,
                total: Some(100),
                fraction: Some(0.5)
            }),
            Some(ProgressEvent::Download {
                bytes: 50,
                total: Some(100),
                fraction: Some(0.5)
            })
        );
        assert_eq!(
            map_progress_event(WireProgressEvent::Install {
                fraction: Some(0.75)
            }),
            Some(ProgressEvent::Install {
                fraction: Some(0.75)
            })
        );
        assert_eq!(
            map_progress_event(WireProgressEvent::Message {
                text: "hold on".into()
            }),
            Some(ProgressEvent::Message("hold on".into()))
        );

        let outcome = map_outcome(WireOpOutcome {
            installed_version: Some("24.09".into()),
            reboot_required: true,
            already_satisfied: false,
            message: Some("done".into()),
        });
        assert_eq!(outcome.installed_version, Some(Version::new("24.09")));
        assert!(outcome.reboot_required);
        assert!(!outcome.already_satisfied);
        assert_eq!(outcome.message.as_deref(), Some("done"));
    }

    #[test]
    fn broker_errors_map_to_job_errors() {
        let cases: Vec<(BrokerError, &str, bool)> = vec![
            (
                BrokerError::Launch(HelperLaunchError::Cancelled),
                "helper_uac_declined",
                false,
            ),
            (
                BrokerError::Launch(HelperLaunchError::NotFound("x".into())),
                "helper_not_found",
                false,
            ),
            (
                BrokerError::Launch(HelperLaunchError::LaunchFailed("x".into())),
                "helper_launch_failed",
                true,
            ),
            (
                BrokerError::Launch(HelperLaunchError::ConnectTimeout("x".into())),
                "helper_connect_timeout",
                true,
            ),
            (
                BrokerError::Launch(HelperLaunchError::Other("x".into())),
                "helper_launch_failed",
                true,
            ),
            (
                BrokerError::Handshake {
                    code: "helper_version_mismatch".into(),
                    message: "v".into(),
                },
                "helper_version_mismatch",
                false,
            ),
            (
                BrokerError::Handshake {
                    code: "helper_protocol_error".into(),
                    message: "p".into(),
                },
                "helper_protocol_error",
                false,
            ),
            (
                BrokerError::Timeout("accepted".into()),
                "helper_timeout",
                true,
            ),
            (
                BrokerError::Protocol("bad".into()),
                "helper_protocol_error",
                false,
            ),
            (
                BrokerError::Helper {
                    code: "installer_failed".into(),
                    message: "msi failed".into(),
                    retryable: false,
                    details: Some(json!({"installer_failed": {"exit_code": 1603}})),
                },
                "installer_failed",
                false,
            ),
            (BrokerError::Busy, "helper_busy", true),
            (
                BrokerError::InvalidRequest("bad spec".into()),
                "invalid_request",
                false,
            ),
        ];
        for (error, code, retryable) in cases {
            let job_error = error.to_job_error();
            assert_eq!(job_error.code, code, "error: {error:?}");
            assert_eq!(job_error.retryable, retryable, "error: {error:?}");
        }
        let helper = BrokerError::Helper {
            code: "installer_failed".into(),
            message: "msi failed".into(),
            retryable: false,
            details: Some(json!({"installer_failed": {"exit_code": 1603}})),
        }
        .to_job_error();
        assert_eq!(
            helper.details.unwrap()["installer_failed"]["exit_code"],
            1603
        );
        assert_eq!(
            BrokerError::HelperLost.to_job_error().code,
            "interrupted.helper_lost"
        );
        assert_eq!(BrokerError::Cancelled.to_job_error().code, "cancelled");
        assert!(!BrokerError::HelperLost.to_job_error().retryable);

        // Failure states of connection-breaking errors.
        assert_eq!(
            BrokerError::HelperLost.failure_state(),
            Some(HelperState::Unavailable {
                code: "helper_lost".into(),
                message: BrokerError::HelperLost.to_string(),
            })
        );
        assert!(BrokerError::Helper {
            code: "installer_failed".into(),
            message: "x".into(),
            retryable: false,
            details: None,
        }
        .failure_state()
        .is_none());
        assert!(BrokerError::InvalidRequest("x".into())
            .failure_state()
            .is_none());
    }

    #[test]
    fn validate_hello_ack_checks_protocol_and_version() {
        let ack = HelloAck {
            protocol: helper_proto::PROTOCOL_VERSION,
            helper_version: "0.1.0".into(),
            winget_version: None,
        };
        assert!(validate_hello_ack(&ack, helper_proto::PROTOCOL_VERSION, "0.1.0").is_ok());

        let wrong_protocol = HelloAck {
            protocol: helper_proto::PROTOCOL_VERSION + 1,
            ..ack.clone()
        };
        let error = validate_hello_ack(&wrong_protocol, helper_proto::PROTOCOL_VERSION, "0.1.0")
            .unwrap_err();
        assert_eq!(error.state_code(), Some("helper_protocol_error"));

        let wrong_version = HelloAck {
            helper_version: "9.9.9".into(),
            ..ack
        };
        let error = validate_hello_ack(&wrong_version, helper_proto::PROTOCOL_VERSION, "0.1.0")
            .unwrap_err();
        assert_eq!(error.state_code(), Some("helper_version_mismatch"));
    }
}
