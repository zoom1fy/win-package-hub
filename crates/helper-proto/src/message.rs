//! Wire DTOs exchanged over the helper named pipe.
//!
//! All types are plain serde data transfer objects built from primitive
//! types, `Uuid` and `serde_json::Value`. The mapping from and to
//! `wingui-core` domain types lives in `apps/elevated-helper/src/convert.rs`
//! (helper side) and in the runtime adapter (T4.2), not here.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Package scope of a mutation. Serialized as `snake_case`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    User,
    Machine,
    Any,
    Default,
    Unknown,
}

/// Installer interaction mode. Serialized as `snake_case`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallMode {
    Default,
    Silent,
    Interactive,
}

/// Wire DTO of a mutation specification: package reference plus options.
///
/// Optional fields carry `#[serde(default)]` so that a missing key decodes as
/// `None`; the two boolean flags are mandatory so that consent
/// (`accept_package_agreements`) is always explicit on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpSpec {
    /// Provider identifier, e.g. `"winget"`.
    pub provider: String,
    /// Provider-specific package identifier.
    pub id: String,
    /// Explicit source name; architecture §7 requires it for machine mutations.
    #[serde(default)]
    pub source: Option<String>,
    /// Exact version to act on, when pinned.
    #[serde(default)]
    pub version: Option<String>,
    pub scope: Scope,
    pub mode: InstallMode,
    /// Custom install location. Accepted only for `Install`; `Uninstall` and
    /// `Upgrade` requests carrying it are rejected as `invalid_request`.
    #[serde(default)]
    pub install_location: Option<String>,
    /// The user accepted package agreements (licenses, etc.).
    pub accept_package_agreements: bool,
    /// Skip package dependencies during install/upgrade.
    pub skip_dependencies: bool,
}

/// First message a client must send: protocol version, app version and nonce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientHello {
    pub protocol: u32,
    pub app_version: String,
    pub nonce: String,
}

/// Messages sent by the client (`win-package-hub.exe` / runtime) to the helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    /// Must be the first frame of every connection.
    Hello(ClientHello),
    Install {
        job_id: Uuid,
        spec: OpSpec,
    },
    Uninstall {
        job_id: Uuid,
        spec: OpSpec,
    },
    Upgrade {
        job_id: Uuid,
        spec: OpSpec,
    },
    Cancel {
        job_id: Uuid,
    },
    Ping,
    Shutdown,
}

/// Progress update of a running job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProgressEvent {
    /// Provider entered a new coarse phase (e.g. `"download"`, `"install"`).
    Phase { phase: String },
    /// Download progress. `total` and `fraction` are optional because some
    /// providers do not report a content length.
    Download {
        bytes: u64,
        #[serde(default)]
        total: Option<u64>,
        #[serde(default)]
        fraction: Option<f64>,
    },
    /// Installation progress in `[0.0, 1.0]`.
    Install {
        #[serde(default)]
        fraction: Option<f64>,
    },
    /// Free-form status line shown to the user.
    Message { text: String },
}

/// Result of a completed (or already satisfied) mutation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpOutcome {
    /// Version installed/upgraded to, when known.
    #[serde(default)]
    pub installed_version: Option<String>,
    /// A reboot is required to finish the operation.
    pub reboot_required: bool,
    /// The requested state was already present, nothing had to be done.
    pub already_satisfied: bool,
    /// Human-readable summary.
    #[serde(default)]
    pub message: Option<String>,
}

/// Structured protocol error. `code` is a stable machine-readable string,
/// `message` is for logs/diagnostics only and must not be parsed by the UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HelperError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    #[serde(default)]
    pub details: Option<Value>,
}

impl HelperError {
    /// Creates an error without details.
    pub fn new(code: impl Into<String>, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable,
            details: None,
        }
    }

    /// Attaches structured details.
    #[must_use]
    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
}

/// Successful answer to [`ClientMsg::Hello`], produced by the handshake
/// validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloAck {
    /// Protocol version spoken by the helper.
    pub protocol: u32,
    /// Application version of the helper binary.
    pub helper_version: String,
    /// Version of the winget provider wired into the helper. `None` in the
    /// T0.4 spike, populated once the provider is integrated (T4.1).
    #[serde(default)]
    pub winget_version: Option<String>,
}

/// Messages sent by the helper to the client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    /// Successful answer to `Hello`.
    HelloAck(HelloAck),
    /// The mutation was accepted and will be executed.
    Accepted { job_id: Uuid },
    /// Progress of a running job.
    Progress { job_id: Uuid, event: ProgressEvent },
    /// A chunk of log lines of a job. `seq` starts at 0 and grows by one per
    /// chunk of the same job.
    LogChunk {
        job_id: Uuid,
        seq: u64,
        lines: Vec<String>,
    },
    /// Terminal successful outcome of a job (sent after all `Progress` and
    /// `LogChunk` frames). A failed job, including cancellation, ends with
    /// `Error { job_id: Some(job_id), error }` instead of `Finished`.
    Finished { job_id: Uuid, outcome: OpOutcome },
    /// Reply to `Ping`.
    Pong,
    /// Error reply. `job_id` is `Some` when the error belongs to a specific
    /// job (a job that never started, such as `invalid_request`/`busy`, or a
    /// job's terminal failure such as `cancelled`/`installer_failed`) and
    /// `None` for connection-level failures such as a bad handshake or
    /// `client_rejected`.
    Error {
        #[serde(default)]
        job_id: Option<Uuid>,
        error: HelperError,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_spec() -> OpSpec {
        OpSpec {
            provider: "winget".to_owned(),
            id: "7zip.7zip".to_owned(),
            source: Some("winget".to_owned()),
            version: Some("24.08".to_owned()),
            scope: Scope::Machine,
            mode: InstallMode::Silent,
            install_location: Some(r"C:\Program Files\7-Zip".to_owned()),
            accept_package_agreements: true,
            skip_dependencies: false,
        }
    }

    #[test]
    fn client_hello_serializes_flat_with_type_tag() {
        let msg = ClientMsg::Hello(ClientHello {
            protocol: 1,
            app_version: "0.1.0".to_owned(),
            nonce: "ab".repeat(32),
        });
        let value = serde_json::to_value(&msg).unwrap();
        assert_eq!(
            value,
            json!({
                "type": "hello",
                "protocol": 1,
                "app_version": "0.1.0",
                "nonce": "ab".repeat(32),
            })
        );
        assert_eq!(serde_json::from_value::<ClientMsg>(value).unwrap(), msg);
    }

    #[test]
    fn client_messages_roundtrip() {
        let job_id = Uuid::nil();
        let messages = vec![
            ClientMsg::Install {
                job_id,
                spec: sample_spec(),
            },
            ClientMsg::Uninstall {
                job_id,
                spec: OpSpec {
                    scope: Scope::User,
                    mode: InstallMode::Default,
                    ..sample_spec()
                },
            },
            ClientMsg::Upgrade {
                job_id,
                spec: sample_spec(),
            },
            ClientMsg::Cancel { job_id },
            ClientMsg::Ping,
            ClientMsg::Shutdown,
        ];
        for msg in messages {
            let json = serde_json::to_string(&msg).unwrap();
            let back: ClientMsg = serde_json::from_str(&json).unwrap();
            assert_eq!(back, msg, "json: {json}");
        }
    }

    #[test]
    fn hello_ack_serializes_flat_with_type_tag() {
        let msg = ServerMsg::HelloAck(HelloAck {
            protocol: 1,
            helper_version: "0.1.0".to_owned(),
            winget_version: None,
        });
        let value = serde_json::to_value(&msg).unwrap();
        assert_eq!(
            value,
            json!({
                "type": "hello_ack",
                "protocol": 1,
                "helper_version": "0.1.0",
                "winget_version": null,
            })
        );
        assert_eq!(serde_json::from_value::<ServerMsg>(value).unwrap(), msg);
    }

    #[test]
    fn enums_use_snake_case_wire_names() {
        let value = serde_json::to_value(ClientMsg::Install {
            job_id: Uuid::nil(),
            spec: OpSpec {
                scope: Scope::Machine,
                mode: InstallMode::Interactive,
                ..sample_spec()
            },
        })
        .unwrap();
        assert_eq!(value["type"], "install");
        assert_eq!(value["spec"]["scope"], "machine");
        assert_eq!(value["spec"]["mode"], "interactive");

        let value = serde_json::to_value(ProgressEvent::Download {
            bytes: 10,
            total: Some(20),
            fraction: Some(0.5),
        })
        .unwrap();
        assert_eq!(value["type"], "download");
        assert_eq!(value["bytes"], 10);
    }

    #[test]
    fn optional_spec_fields_default_to_none() {
        let spec: OpSpec = serde_json::from_value(json!({
            "provider": "winget",
            "id": "Git.Git",
            "scope": "any",
            "mode": "default",
            "accept_package_agreements": false,
            "skip_dependencies": true,
        }))
        .unwrap();
        assert_eq!(spec.source, None);
        assert_eq!(spec.version, None);
        assert_eq!(spec.install_location, None);
        assert_eq!(spec.scope, Scope::Any);
        assert_eq!(spec.mode, InstallMode::Default);
    }

    #[test]
    fn server_messages_roundtrip() {
        let job_id = Uuid::nil();
        let messages = vec![
            ServerMsg::HelloAck(HelloAck {
                protocol: 1,
                helper_version: "0.1.0".to_owned(),
                winget_version: Some("1.9.25200".to_owned()),
            }),
            ServerMsg::Accepted { job_id },
            ServerMsg::Progress {
                job_id,
                event: ProgressEvent::Install {
                    fraction: Some(0.25),
                },
            },
            ServerMsg::LogChunk {
                job_id,
                seq: 7,
                lines: vec!["line 1".to_owned(), "line 2".to_owned()],
            },
            ServerMsg::Finished {
                job_id,
                outcome: OpOutcome {
                    installed_version: Some("1.2.3".to_owned()),
                    reboot_required: false,
                    already_satisfied: true,
                    message: Some("already installed".to_owned()),
                },
            },
            ServerMsg::Pong,
            ServerMsg::Error {
                job_id: Some(job_id),
                error: HelperError::new("not_implemented", "mutations are wired in T4.1", false)
                    .with_details(json!({"stage": "spike"})),
            },
            ServerMsg::Error {
                job_id: None,
                error: HelperError::new("bad_nonce", "nonce mismatch", false),
            },
        ];
        for msg in messages {
            let json = serde_json::to_string(&msg).unwrap();
            let back: ServerMsg = serde_json::from_str(&json).unwrap();
            assert_eq!(back, msg, "json: {json}");
        }
    }

    #[test]
    fn error_job_id_may_be_omitted() {
        let msg: ServerMsg = serde_json::from_value(json!({
            "type": "error",
            "error": {"code": "bad_nonce", "message": "nope", "retryable": false}
        }))
        .unwrap();
        match msg {
            ServerMsg::Error { job_id, error } => {
                assert_eq!(job_id, None);
                assert_eq!(error.code, "bad_nonce");
                assert_eq!(error.details, None);
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }
}
