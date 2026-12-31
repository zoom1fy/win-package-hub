//! Library part of `wingui-helper.exe` (T0.4 spike).
//!
//! This crate is the protocol/transport spike of the elevated helper
//! (architecture §7): argument parsing plus a minimal named pipe server that
//! performs the `Hello`/`HelloAck` handshake, answers `Ping`, exits on
//! `Shutdown` and rejects mutation requests with a structured
//! `not_implemented` error. Real winget mutations are wired in T4.1/T4.2.
//!
//! `main.rs` is a thin wrapper around [`parse_args`] and [`run_server`]; all
//! behaviour lives here so it can be tested in-process against
//! `wingui_platform_win::pipe::PipeClient` without launching the elevated
//! executable.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::time::Duration;

use helper_proto::{
    is_valid_nonce, validate_hello_with_winget, ClientMsg, FrameError, HelperError, ServerMsg,
    DEFAULT_IDLE_TIMEOUT_SECS, PROTOCOL_VERSION,
};
use wingui_platform_win::pipe::{resolve_pipe_path, PipeConnection, PipeServer};

/// Application version reported in `HelloAck.helper_version` and compared
/// against `ClientHello.app_version` (exact match).
pub const HELPER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Maximum time to wait for the mandatory first `Hello` frame after a client
/// connected (clamped by the configured idle timeout).
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// Upper bound accepted for `--idle-timeout-sec` (24 hours).
pub const MAX_IDLE_TIMEOUT_SECS: u64 = 24 * 60 * 60;

/// Command-line usage printed by `--help` and on configuration errors.
pub const USAGE: &str = "usage: wingui-helper --pipe-name <name> --nonce <64 hex chars> \
                         --app-version <version> [--idle-timeout-sec <seconds>]";

/// Stable error code: the first frame on a connection was not `Hello`.
pub const CODE_HANDSHAKE_REQUIRED: &str = "handshake_required";
/// Stable error code: a frame could not be decoded (bad JSON, oversized).
pub const CODE_INVALID_FRAME: &str = "invalid_frame";
/// Stable error code: a message that is not valid in the current state.
pub const CODE_UNEXPECTED_MESSAGE: &str = "unexpected_message";
/// Stable error code: the message is valid but not implemented in the spike
/// (all mutations and `Cancel`).
pub const CODE_NOT_IMPLEMENTED: &str = "not_implemented";
/// Message sent with [`CODE_NOT_IMPLEMENTED`].
pub const NOT_IMPLEMENTED_MESSAGE: &str = "mutations are wired in T4.1";

/// Configuration of one helper run, produced by [`parse_args`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperConfig {
    /// Pipe name, short (`wingui-helper`) or full (`\\.\pipe\wingui-helper`).
    pub pipe_name: String,
    /// Expected handshake nonce (64 hex characters, 256 bits of entropy).
    pub nonce: String,
    /// Application version the helper expects from the client and reports in
    /// `HelloAck.helper_version`.
    pub app_version: String,
    /// How long the helper may stay idle (waiting for a client or for the
    /// next frame) before exiting.
    pub idle_timeout: Duration,
    /// Value reported in `HelloAck.winget_version`. `None` in the T0.4 spike
    /// because the winget provider is not linked yet (T4.1).
    pub winget_version: Option<String>,
}

/// Errors of [`parse_args`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// `--help` / `-h` was requested.
    #[error("help requested")]
    HelpRequested,
    /// A required argument was not provided.
    #[error("missing required argument {0}")]
    Missing(&'static str),
    /// An argument that takes a value was given without one.
    #[error("argument {0} requires a non-empty value")]
    MissingValue(&'static str),
    /// An argument was given more than once.
    #[error("argument {0} was provided more than once")]
    Duplicate(&'static str),
    /// An argument name is unknown.
    #[error("unknown argument: {0}")]
    Unknown(String),
    /// A value failed validation.
    #[error("invalid value for {arg}: {reason}")]
    InvalidValue { arg: &'static str, reason: String },
}

/// Parses helper command-line arguments (without `argv[0]`).
///
/// Supported forms: `--flag value` and `--flag=value`.
pub fn parse_args<I>(args: I) -> Result<HelperConfig, ConfigError>
where
    I: IntoIterator<Item = String>,
{
    let mut pipe_name: Option<String> = None;
    let mut nonce: Option<String> = None;
    let mut app_version: Option<String> = None;
    let mut idle_secs: Option<u64> = None;

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let (flag, inline_value) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_owned(), Some(value.to_owned()))
            }
            _ => (arg.clone(), None),
        };

        // Fetches the value of an option from `--flag=value` or the next token.
        let mut value_for = |flag: &'static str| -> Result<String, ConfigError> {
            match inline_value.clone() {
                Some(value) if !value.is_empty() => Ok(value),
                Some(_) => Err(ConfigError::MissingValue(flag)),
                None => match iter.next() {
                    Some(value) if !value.is_empty() => Ok(value),
                    Some(_) => Err(ConfigError::MissingValue(flag)),
                    None => Err(ConfigError::MissingValue(flag)),
                },
            }
        };

        match flag.as_str() {
            "--help" | "-h" => return Err(ConfigError::HelpRequested),
            "--pipe-name" => set_once(&mut pipe_name, "--pipe-name", value_for("--pipe-name")?)?,
            "--nonce" => set_once(&mut nonce, "--nonce", value_for("--nonce")?)?,
            "--app-version" => set_once(
                &mut app_version,
                "--app-version",
                value_for("--app-version")?,
            )?,
            "--idle-timeout-sec" => {
                let raw = value_for("--idle-timeout-sec")?;
                let parsed = raw.parse::<u64>().map_err(|_| ConfigError::InvalidValue {
                    arg: "--idle-timeout-sec",
                    reason: format!("expected an integer number of seconds, got {raw:?}"),
                })?;
                set_once(&mut idle_secs, "--idle-timeout-sec", parsed)?
            }
            other => return Err(ConfigError::Unknown(other.to_owned())),
        }
    }

    let pipe_name = pipe_name.ok_or(ConfigError::Missing("--pipe-name"))?;
    let nonce = nonce.ok_or(ConfigError::Missing("--nonce"))?;
    let app_version = app_version.ok_or(ConfigError::Missing("--app-version"))?;

    if let Err(err) = resolve_pipe_path(&pipe_name) {
        return Err(ConfigError::InvalidValue {
            arg: "--pipe-name",
            reason: err.to_string(),
        });
    }
    if !is_valid_nonce(&nonce) {
        return Err(ConfigError::InvalidValue {
            arg: "--nonce",
            reason: "expected 64 hex characters (32 random bytes)".to_owned(),
        });
    }

    let idle_secs = idle_secs.unwrap_or(DEFAULT_IDLE_TIMEOUT_SECS);
    if idle_secs == 0 || idle_secs > MAX_IDLE_TIMEOUT_SECS {
        return Err(ConfigError::InvalidValue {
            arg: "--idle-timeout-sec",
            reason: format!("expected 1..={MAX_IDLE_TIMEOUT_SECS}, got {idle_secs}"),
        });
    }

    Ok(HelperConfig {
        pipe_name,
        nonce,
        app_version,
        idle_timeout: Duration::from_secs(idle_secs),
        winget_version: None,
    })
}

fn set_once<T>(slot: &mut Option<T>, flag: &'static str, value: T) -> Result<(), ConfigError> {
    if slot.is_some() {
        return Err(ConfigError::Duplicate(flag));
    }
    *slot = Some(value);
    Ok(())
}

/// Why [`run_server`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerExit {
    /// A client sent `ClientMsg::Shutdown`.
    Shutdown,
    /// No client connected, or the connected client sent nothing, within the
    /// idle timeout.
    IdleTimeout,
    /// The external `shutdown` future resolved (Ctrl+C in `main.rs`, a test
    /// signal in tests).
    ExternalShutdown,
}

/// Fatal server error. Per-connection problems (broken pipe, bad frames,
/// rejected handshakes) never surface here: the connection is closed and the
/// server keeps accepting clients.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    /// Binding or accepting on the named pipe failed.
    #[error("named pipe error: {0}")]
    Pipe(#[from] io::Error),
}

/// What ended the current client connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectionEnd {
    /// Client disconnected, sent a bad handshake or a bad frame; the server
    /// should accept the next client.
    Disconnected,
    /// No frame arrived within the idle timeout; the helper should exit.
    IdleTimeout,
    /// Client sent `Shutdown`; the helper should exit cleanly.
    Shutdown,
    /// The external shutdown future resolved.
    ExternalShutdown,
}

fn log(message: &str) {
    eprintln!("[wingui-helper] {message}");
}

fn not_implemented_error() -> HelperError {
    HelperError::new(CODE_NOT_IMPLEMENTED, NOT_IMPLEMENTED_MESSAGE, false)
}

fn message_kind(msg: &ClientMsg) -> &'static str {
    match msg {
        ClientMsg::Hello(_) => "hello",
        ClientMsg::Install { .. } => "install",
        ClientMsg::Uninstall { .. } => "uninstall",
        ClientMsg::Upgrade { .. } => "upgrade",
        ClientMsg::Cancel { .. } => "cancel",
        ClientMsg::Ping => "ping",
        ClientMsg::Shutdown => "shutdown",
    }
}

/// Sends a reply; returns `false` if the connection is no longer writable.
async fn try_send(conn: &mut PipeConnection, msg: &ServerMsg) -> bool {
    match conn.send_frame(msg).await {
        Ok(()) => true,
        Err(err) => {
            log(&format!("failed to send reply: {err}"));
            false
        }
    }
}

/// Runs the helper named pipe server until shutdown.
///
/// Loop:
/// 1. bind the first pipe instance (`PipeServer::bind`);
/// 2. `accept()` with the idle timeout and the external `shutdown` future;
/// 3. require `Hello` as the first frame and validate it with
///    [`helper_proto::validate_hello_with_winget`] — on failure reply with
///    `ServerMsg::Error` and close the connection;
/// 4. on success reply `HelloAck`, then serve frames: `Ping` → `Pong`,
///    `Shutdown` → exit, `Install`/`Uninstall`/`Upgrade`/`Cancel` →
///    `Error(not_implemented)` with the request's `job_id`, a second `Hello` →
///    `Error(unexpected_message)`;
/// 5. when the client disconnects (or its handshake fails) go back to step 2;
///    when the idle timeout elapses exit.
///
/// Logs go to stderr with a `[wingui-helper]` prefix.
pub async fn run_server<F>(config: HelperConfig, shutdown: F) -> Result<ServerExit, ServerError>
where
    F: Future<Output = ()>,
{
    log(&format!(
        "starting: pipe={} app_version={} idle_timeout={}s protocol={}",
        config.pipe_name,
        config.app_version,
        config.idle_timeout.as_secs(),
        PROTOCOL_VERSION
    ));

    let mut server = PipeServer::bind(&config.pipe_name)?;
    tokio::pin!(shutdown);

    loop {
        let accepted = tokio::select! {
            biased;
            _ = shutdown.as_mut() => {
                log("external shutdown requested while waiting for a client");
                return Ok(ServerExit::ExternalShutdown);
            }
            result = tokio::time::timeout(config.idle_timeout, server.accept()) => result,
        };

        let mut conn = match accepted {
            Ok(Ok(conn)) => conn,
            Ok(Err(err)) => return Err(ServerError::Pipe(err)),
            Err(_elapsed) => {
                log(&format!(
                    "no client connected within {}s; exiting by idle timeout",
                    config.idle_timeout.as_secs()
                ));
                return Ok(ServerExit::IdleTimeout);
            }
        };

        log(&format!("client connected on {}", server.path()));
        match handle_connection(&mut conn, &config, &mut shutdown).await {
            ConnectionEnd::Disconnected => {
                log("connection closed; waiting for the next client");
            }
            ConnectionEnd::IdleTimeout => {
                log("idle timeout expired; exiting");
                return Ok(ServerExit::IdleTimeout);
            }
            ConnectionEnd::Shutdown => {
                log("shutdown requested by client; exiting");
                return Ok(ServerExit::Shutdown);
            }
            ConnectionEnd::ExternalShutdown => {
                log("external shutdown requested; exiting");
                return Ok(ServerExit::ExternalShutdown);
            }
        }
    }
}

/// Serves one client connection: handshake first, then the message loop.
async fn handle_connection<F>(
    conn: &mut PipeConnection,
    config: &HelperConfig,
    shutdown: &mut Pin<&mut F>,
) -> ConnectionEnd
where
    F: Future<Output = ()>,
{
    // ---------- Handshake: the first frame must be Hello ----------
    let hello_timeout = config.idle_timeout.min(HELLO_TIMEOUT);
    let first = tokio::select! {
        biased;
        _ = shutdown.as_mut() => return ConnectionEnd::ExternalShutdown,
        result = tokio::time::timeout(hello_timeout, conn.recv_frame::<ClientMsg>()) => result,
    };

    let client_hello = match first {
        Err(_elapsed) => {
            log("client did not send Hello in time; closing connection");
            return ConnectionEnd::Disconnected;
        }
        Ok(Err(FrameError::UnexpectedEof)) => {
            log("client disconnected before Hello");
            return ConnectionEnd::Disconnected;
        }
        Ok(Err(FrameError::Io(err))) => {
            log(&format!("connection error before Hello: {err}"));
            return ConnectionEnd::Disconnected;
        }
        Ok(Err(err @ (FrameError::InvalidJson(_) | FrameError::TooLarge { .. }))) => {
            log(&format!("invalid first frame: {err}; closing connection"));
            let _ = try_send(
                conn,
                &ServerMsg::Error {
                    job_id: None,
                    error: HelperError::new(CODE_INVALID_FRAME, err.to_string(), false),
                },
            )
            .await;
            return ConnectionEnd::Disconnected;
        }
        Ok(Ok(ClientMsg::Hello(hello))) => hello,
        Ok(Ok(other)) => {
            log(&format!(
                "first frame must be Hello, got {}; closing connection",
                message_kind(&other)
            ));
            let _ = try_send(
                conn,
                &ServerMsg::Error {
                    job_id: None,
                    error: HelperError::new(
                        CODE_HANDSHAKE_REQUIRED,
                        "the first frame on a connection must be Hello",
                        false,
                    ),
                },
            )
            .await;
            return ConnectionEnd::Disconnected;
        }
    };

    match validate_hello_with_winget(
        &client_hello,
        &config.nonce,
        PROTOCOL_VERSION,
        &config.app_version,
        config.winget_version.clone(),
    ) {
        Ok(ack) => {
            log(&format!(
                "handshake accepted: client app_version={} protocol={}",
                client_hello.app_version, client_hello.protocol
            ));
            if !try_send(conn, &ServerMsg::HelloAck(ack)).await {
                return ConnectionEnd::Disconnected;
            }
        }
        Err(err) => {
            log(&format!(
                "handshake rejected: {} ({err}); closing connection",
                err.code()
            ));
            let _ = try_send(
                conn,
                &ServerMsg::Error {
                    job_id: None,
                    error: HelperError::new(err.code(), err.to_string(), false),
                },
            )
            .await;
            return ConnectionEnd::Disconnected;
        }
    }

    // ---------- Authenticated phase ----------
    loop {
        let incoming = tokio::select! {
            biased;
            _ = shutdown.as_mut() => return ConnectionEnd::ExternalShutdown,
            result = tokio::time::timeout(config.idle_timeout, conn.recv_frame::<ClientMsg>()) => result,
        };

        let msg = match incoming {
            Err(_elapsed) => {
                log(&format!(
                    "no message within {}s; closing connection and exiting",
                    config.idle_timeout.as_secs()
                ));
                return ConnectionEnd::IdleTimeout;
            }
            Ok(Err(FrameError::UnexpectedEof)) => {
                log("client disconnected");
                return ConnectionEnd::Disconnected;
            }
            Ok(Err(FrameError::Io(err))) => {
                log(&format!("connection error: {err}"));
                return ConnectionEnd::Disconnected;
            }
            Ok(Err(err @ (FrameError::InvalidJson(_) | FrameError::TooLarge { .. }))) => {
                // The stream may be desynchronized (TooLarge leaves the body
                // unread), so report and close instead of reading further.
                log(&format!("invalid frame: {err}; closing connection"));
                let _ = try_send(
                    conn,
                    &ServerMsg::Error {
                        job_id: None,
                        error: HelperError::new(CODE_INVALID_FRAME, err.to_string(), false),
                    },
                )
                .await;
                return ConnectionEnd::Disconnected;
            }
            Ok(Ok(msg)) => msg,
        };

        match &msg {
            ClientMsg::Ping => {
                if !try_send(conn, &ServerMsg::Pong).await {
                    return ConnectionEnd::Disconnected;
                }
            }
            ClientMsg::Shutdown => {
                return ConnectionEnd::Shutdown;
            }
            ClientMsg::Install { job_id, spec }
            | ClientMsg::Uninstall { job_id, spec }
            | ClientMsg::Upgrade { job_id, spec } => {
                log(&format!(
                    "{} request for job {job_id} ({} / {:?}): {}",
                    message_kind(&msg),
                    spec.id,
                    spec.scope,
                    CODE_NOT_IMPLEMENTED
                ));
                if !try_send(
                    conn,
                    &ServerMsg::Error {
                        job_id: Some(*job_id),
                        error: not_implemented_error(),
                    },
                )
                .await
                {
                    return ConnectionEnd::Disconnected;
                }
            }
            ClientMsg::Cancel { job_id } => {
                log(&format!(
                    "cancel request for job {job_id}: {CODE_NOT_IMPLEMENTED}"
                ));
                if !try_send(
                    conn,
                    &ServerMsg::Error {
                        job_id: Some(*job_id),
                        error: not_implemented_error(),
                    },
                )
                .await
                {
                    return ConnectionEnd::Disconnected;
                }
            }
            ClientMsg::Hello(_) => {
                log("unexpected second Hello on an authenticated connection");
                if !try_send(
                    conn,
                    &ServerMsg::Error {
                        job_id: None,
                        error: HelperError::new(
                            CODE_UNEXPECTED_MESSAGE,
                            "Hello was already processed on this connection",
                            false,
                        ),
                    },
                )
                .await
                {
                    return ConnectionEnd::Disconnected;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use helper_proto::generate_nonce;

    fn nonce() -> String {
        "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff".to_owned()
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parse_args_minimal_uses_default_idle_timeout() {
        let config = parse_args(args(&[
            "--pipe-name",
            "wingui-helper",
            "--nonce",
            &nonce(),
            "--app-version",
            "0.1.0",
        ]))
        .unwrap();
        assert_eq!(
            config,
            HelperConfig {
                pipe_name: "wingui-helper".to_owned(),
                nonce: nonce(),
                app_version: "0.1.0".to_owned(),
                idle_timeout: Duration::from_secs(DEFAULT_IDLE_TIMEOUT_SECS),
                winget_version: None,
            }
        );
        assert_eq!(config.idle_timeout, Duration::from_secs(600));
    }

    #[test]
    fn parse_args_full_and_equals_forms() {
        let config = parse_args(args(&[
            r"--pipe-name=\\.\pipe\wingui-test",
            "--nonce",
            &nonce(),
            "--app-version=1.2.3",
            "--idle-timeout-sec",
            "30",
        ]))
        .unwrap();
        assert_eq!(config.pipe_name, r"\\.\pipe\wingui-test");
        assert_eq!(config.app_version, "1.2.3");
        assert_eq!(config.idle_timeout, Duration::from_secs(30));

        let config = parse_args(args(&[
            "--pipe-name",
            "p",
            "--nonce",
            &generate_nonce(),
            "--app-version",
            "0.1.0",
            "--idle-timeout-sec=1",
        ]))
        .unwrap();
        assert_eq!(config.idle_timeout, Duration::from_secs(1));
    }

    #[test]
    fn parse_args_help() {
        assert_eq!(
            parse_args(args(&["--help"])).unwrap_err(),
            ConfigError::HelpRequested
        );
        assert_eq!(
            parse_args(args(&["-h"])).unwrap_err(),
            ConfigError::HelpRequested
        );
    }

    #[test]
    fn parse_args_reports_missing_arguments() {
        assert_eq!(
            parse_args(args(&["--nonce", &nonce(), "--app-version", "0.1.0"])).unwrap_err(),
            ConfigError::Missing("--pipe-name")
        );
        assert_eq!(
            parse_args(args(&["--pipe-name", "p", "--app-version", "0.1.0"])).unwrap_err(),
            ConfigError::Missing("--nonce")
        );
        assert_eq!(
            parse_args(args(&["--pipe-name", "p", "--nonce", &nonce()])).unwrap_err(),
            ConfigError::Missing("--app-version")
        );
        assert_eq!(
            parse_args(args(&[])).unwrap_err(),
            ConfigError::Missing("--pipe-name")
        );
    }

    #[test]
    fn parse_args_reports_bad_values() {
        assert_eq!(
            parse_args(args(&["--pipe-name", "p", "--nonce"])).unwrap_err(),
            ConfigError::MissingValue("--nonce")
        );
        assert_eq!(
            parse_args(args(&[
                "--pipe-name=",
                "--nonce",
                &nonce(),
                "--app-version",
                "1"
            ]))
            .unwrap_err(),
            ConfigError::MissingValue("--pipe-name")
        );
        assert_eq!(
            parse_args(args(&["--bogus", "x"])).unwrap_err(),
            ConfigError::Unknown("--bogus".to_owned())
        );
        assert_eq!(
            parse_args(args(&[
                "--pipe-name",
                "p",
                "--pipe-name",
                "q",
                "--nonce",
                &nonce(),
                "--app-version",
                "1"
            ]))
            .unwrap_err(),
            ConfigError::Duplicate("--pipe-name")
        );
    }

    #[test]
    fn parse_args_validates_nonce_pipe_and_idle_timeout() {
        for bad_nonce in [
            "",
            "abc",
            &"zz".repeat(32),
            &"a".repeat(63),
            &"a".repeat(65),
        ] {
            let result = parse_args(vec![
                "--pipe-name".to_owned(),
                "p".to_owned(),
                "--nonce".to_owned(),
                bad_nonce.to_owned(),
                "--app-version".to_owned(),
                "1".to_owned(),
            ]);
            if bad_nonce.is_empty() {
                // An empty token is a missing value, which is also rejected.
                assert_eq!(result.unwrap_err(), ConfigError::MissingValue("--nonce"));
            } else {
                assert!(
                    matches!(
                        result,
                        Err(ConfigError::InvalidValue { arg: "--nonce", .. })
                    ),
                    "nonce {bad_nonce:?} should be rejected, got {result:?}"
                );
            }
        }

        let result = parse_args(args(&[
            "--pipe-name",
            "bad/name",
            "--nonce",
            &nonce(),
            "--app-version",
            "1",
        ]));
        assert!(matches!(
            result,
            Err(ConfigError::InvalidValue {
                arg: "--pipe-name",
                ..
            })
        ));

        for bad_idle in ["0", "86401", "abc", "-5", "1.5"] {
            let result = parse_args(vec![
                "--pipe-name".to_owned(),
                "p".to_owned(),
                "--nonce".to_owned(),
                nonce(),
                "--app-version".to_owned(),
                "1".to_owned(),
                "--idle-timeout-sec".to_owned(),
                bad_idle.to_owned(),
            ]);
            assert!(
                matches!(
                    result,
                    Err(ConfigError::InvalidValue {
                        arg: "--idle-timeout-sec",
                        ..
                    })
                ),
                "idle timeout {bad_idle:?} should be rejected, got {result:?}"
            );
        }
    }
}
