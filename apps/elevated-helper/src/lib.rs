//! Library part of `win-package-hub-helper.exe` (T4.1).
//!
//! The elevated helper (architecture §7) is a named pipe server that performs
//! `Install`/`Uninstall`/`Upgrade` mutations through a
//! [`wingui_core::PackageProvider`] (in production [`wingui_winget::WingetProvider`],
//! in tests `FakeProvider`), streams progress and log lines back to the client
//! and honors cancellation, shutdown and disconnects.
//!
//! # Security model
//!
//! * The pipe is created with an explicit DACL limited to the client user SID
//!   (generic read/write), `SYSTEM` and `Administrators`
//!   ([`PipeServer::bind_for_sid`]). `--client-sid` is validated with
//!   `ConvertStringSidToSidW` before use; if it is omitted the helper falls
//!   back to its own process user SID with a warning (tests and manual runs).
//! * After the first frame (`Hello`) is read, the helper impersonates the
//!   client (`ImpersonateNamedPipeClient` + `RevertToSelf`) and compares the
//!   client's user SID with the expected SID. A mismatch is rejected with
//!   `Error { code: "client_rejected" }` and the connection is closed.
//! * The client process id and image path are resolved for logging; the
//!   image file name must equal `--require-client-name` (default `win-package-hub.exe`)
//!   unless `--no-client-name-check` is passed. Authenticode signature
//!   verification of the client is not implemented (T4.4/T6.1).
//! * The handshake (`Hello` → `HelloAck`) validates protocol version, nonce
//!   (constant-time) and exact app version via
//!   [`helper_proto::validate_hello_with_winget`].
//!
//! # Job protocol
//!
//! * `Install`/`Uninstall`/`Upgrade` with `job_id` starts at most one active
//!   job per connection. The `OpSpec` is converted to a validated core request
//!   ([`convert`]); invalid specs are answered with `Error(invalid_request)`
//!   without calling the provider, and a second job while one is active with
//!   `Error(busy, retryable = true)`.
//! * Accepted jobs emit `Accepted { job_id }` first, then any number of
//!   `Progress` and `LogChunk` messages (in any relative order), and end with
//!   exactly one terminal message: `Finished { job_id, outcome }` on success
//!   or `Error { job_id: Some(job_id), error }` on failure (including
//!   `cancelled`). The protocol's `Finished` frame carries only `OpOutcome`;
//!   a terminal provider error is therefore the `Error` frame with the job's
//!   id, sent after all progress/log frames.
//! * `Cancel { job_id }` cancels the matching active job (no separate ack;
//!   the provider observes the cancellation token and the job ends with a
//!   terminal message, normally `cancelled`). Unknown ids get
//!   `Error(unknown_job)`.
//! * `Ping` is answered with `Pong` at any time, including while a job runs.
//! * `Shutdown` cancels an active job, waits up to a bounded grace period for
//!   its terminal message and exits. A client disconnect while a job is active
//!   cancels the job and exits the helper (`ServerExit::ClientLost`); a clean
//!   disconnect without an active job keeps the server accepting new
//!   connections with the same nonce.
//! * `idle_timeout` bounds waiting for a client connection, for `Hello` and
//!   for each subsequent client frame. While a job is active the client is
//!   expected to send `Ping`s; silence for `idle_timeout` cancels the job and
//!   exits with `ServerExit::IdleTimeout`.
//!
//! `main.rs` is a thin wrapper around [`parse_args`], [`run_server`] and
//! [`wingui_winget::WingetProvider`]; all behaviour lives here so it can be
//! tested in-process against `wingui_platform_win::pipe::PipeClient` without
//! launching the elevated executable.

use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use helper_proto::{
    is_valid_nonce, validate_hello_with_winget, ClientMsg, FrameError, HelperError, OpSpec,
    ServerMsg, DEFAULT_IDLE_TIMEOUT_SECS, PROTOCOL_VERSION,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::{JoinError, JoinHandle};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wingui_core::{
    InstallRequest, JobId, LogSink, LogStream, LogWriter, OpCtx, PackageProvider,
    ProgressEvent as CoreProgressEvent, ProviderStatus, UninstallRequest, UpgradeRequest,
};
use wingui_platform_win::pipe::{resolve_pipe_path, PipeConnection, PipeServer};
use wingui_platform_win::security::{
    current_user_sid_string, normalize_sid_string, process_image_path, SecurityError,
};

pub mod convert;

/// Application version reported in `HelloAck.helper_version` and compared
/// against `ClientHello.app_version` (exact match).
pub const HELPER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Maximum time to wait for the mandatory first `Hello` frame after a client
/// connected (clamped by the configured idle timeout).
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// Upper bound accepted for `--idle-timeout-sec` (24 hours).
pub const MAX_IDLE_TIMEOUT_SECS: u64 = 24 * 60 * 60;

/// Bounded wait for `provider.status()` when filling `HelloAck.winget_version`.
///
/// `WingetProvider::status()` may initialize COM (up to 15 s on its own), so
/// the handshake only waits this long; on timeout or non-ready status the ack
/// carries `winget_version = None` and the handshake proceeds.
pub const HELLO_STATUS_TIMEOUT: Duration = Duration::from_secs(2);

/// Capacity of the core progress channel passed to the provider.
pub const PROGRESS_CHANNEL_CAPACITY: usize = 64;

/// How long the helper waits for an active job to finish after cancellation
/// during shutdown, disconnect or idle timeout. After this grace period the
/// job task is aborted.
pub const JOB_STOP_GRACE: Duration = Duration::from_secs(5);

/// How long the job task waits for the progress forwarder to drain after the
/// provider future completed (it ends as soon as the provider drops the
/// progress sender).
pub const PROGRESS_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the connection waits for the writer task to flush queued frames
/// before aborting it.
pub const WRITER_JOIN_TIMEOUT: Duration = Duration::from_secs(2);

/// Default client image file name enforced by `--require-client-name`.
pub const DEFAULT_CLIENT_NAME: &str = "win-package-hub.exe";

/// Command-line usage printed by `--help` and on configuration errors.
pub const USAGE: &str = "usage: win-package-hub-helper --pipe-name <name> --nonce <64 hex chars> \
                         --app-version <version> [--client-sid <SID>] [--log-file <path>] \
                         [--require-client-name <exe> | --no-client-name-check] \
                         [--idle-timeout-sec <seconds>]";

/// Stable error code: the first frame on a connection was not `Hello`.
pub const CODE_HANDSHAKE_REQUIRED: &str = "handshake_required";
/// Stable error code: a frame could not be decoded (bad JSON, oversized).
pub const CODE_INVALID_FRAME: &str = "invalid_frame";
/// Stable error code: a message that is not valid in the current state.
pub const CODE_UNEXPECTED_MESSAGE: &str = "unexpected_message";
/// Stable error code: the mutation specification failed validation/conversion.
pub const CODE_INVALID_REQUEST: &str = "invalid_request";
/// Stable error code: another job is already active on this connection.
pub const CODE_BUSY: &str = "busy";
/// Stable error code: `Cancel` referenced a job that is not active.
pub const CODE_UNKNOWN_JOB: &str = "unknown_job";
/// Stable error code: the pipe client was rejected (SID or image name check).
pub const CODE_CLIENT_REJECTED: &str = "client_rejected";
/// Stable error code: internal helper failure (for example a panicked job task).
pub const CODE_INTERNAL_ERROR: &str = "internal_error";

/// Configuration of one helper run, produced by [`parse_args`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperConfig {
    /// Pipe name, short (`win-package-hub-helper`) or full (`\\.\pipe\win-package-hub-helper`).
    pub pipe_name: String,
    /// Expected handshake nonce (64 hex characters, 256 bits of entropy).
    pub nonce: String,
    /// Application version the helper expects from the client and reports in
    /// `HelloAck.helper_version`.
    pub app_version: String,
    /// How long the helper may stay idle (waiting for a client or for the
    /// next frame) before exiting.
    pub idle_timeout: Duration,
    /// Canonical SID string of the client user allowed to connect. `None`
    /// means "fall back to the helper process user SID" (with a warning);
    /// production callers pass `--client-sid`.
    pub client_sid: Option<String>,
    /// Log file path. `None` logs to stderr only (used by tests); `parse_args`
    /// defaults to `%PROGRAMDATA%\win-package-hub\logs\helper.log`. If the file cannot
    /// be opened, the helper logs to stderr instead of failing.
    pub log_file: Option<PathBuf>,
    /// Required file name of the client executable (compared
    /// case-insensitively). `None` disables the check
    /// (`--no-client-name-check`); the CLI default is `win-package-hub.exe`.
    pub require_client_name: Option<String>,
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
    /// Two mutually exclusive arguments were both provided.
    #[error("arguments {0} and {1} cannot be used together")]
    Conflict(&'static str, &'static str),
    /// An argument name is unknown.
    #[error("unknown argument: {0}")]
    Unknown(String),
    /// A value failed validation.
    #[error("invalid value for {arg}: {reason}")]
    InvalidValue { arg: &'static str, reason: String },
}

/// Default helper log file: `%PROGRAMDATA%\win-package-hub\logs\helper.log`.
pub fn default_log_file_path() -> PathBuf {
    let base = std::env::var_os("ProgramData")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    base.join("win-package-hub").join("logs").join("helper.log")
}

/// Parses helper command-line arguments (without `argv[0]`).
///
/// Supported forms: `--flag value` and `--flag=value`. Boolean flags
/// (`--help`, `--no-client-name-check`) take no value.
pub fn parse_args<I>(args: I) -> Result<HelperConfig, ConfigError>
where
    I: IntoIterator<Item = String>,
{
    let mut pipe_name: Option<String> = None;
    let mut nonce: Option<String> = None;
    let mut app_version: Option<String> = None;
    let mut idle_secs: Option<u64> = None;
    let mut client_sid: Option<String> = None;
    let mut log_file: Option<PathBuf> = None;
    let mut require_client_name: Option<String> = None;
    let mut no_client_name_check: Option<()> = None;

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
            "--client-sid" => {
                let raw = value_for("--client-sid")?;
                let canonical =
                    normalize_sid_string(&raw).map_err(|err| ConfigError::InvalidValue {
                        arg: "--client-sid",
                        reason: err.to_string(),
                    })?;
                set_once(&mut client_sid, "--client-sid", canonical)?
            }
            "--log-file" => {
                let raw = value_for("--log-file")?;
                set_once(&mut log_file, "--log-file", PathBuf::from(raw))?
            }
            "--require-client-name" => {
                let raw = value_for("--require-client-name")?;
                if raw.len() > 255
                    || raw.chars().any(|c| c.is_control() || c == '/' || c == '\\')
                    || raw == "."
                    || raw == ".."
                {
                    return Err(ConfigError::InvalidValue {
                        arg: "--require-client-name",
                        reason: "expected a bare executable file name without path separators"
                            .to_owned(),
                    });
                }
                set_once(&mut require_client_name, "--require-client-name", raw)?
            }
            "--no-client-name-check" => {
                if inline_value.is_some() {
                    return Err(ConfigError::InvalidValue {
                        arg: "--no-client-name-check",
                        reason: "this flag does not take a value".to_owned(),
                    });
                }
                set_once(&mut no_client_name_check, "--no-client-name-check", ())?
            }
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

    let require_client_name = if no_client_name_check.is_some() {
        if require_client_name.is_some() {
            return Err(ConfigError::Conflict(
                "--require-client-name",
                "--no-client-name-check",
            ));
        }
        None
    } else {
        Some(require_client_name.unwrap_or_else(|| DEFAULT_CLIENT_NAME.to_owned()))
    };

    Ok(HelperConfig {
        pipe_name,
        nonce,
        app_version,
        idle_timeout: Duration::from_secs(idle_secs),
        client_sid,
        log_file: Some(log_file.unwrap_or_else(default_log_file_path)),
        require_client_name,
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
    /// The client disconnected while a job was active; the job was cancelled
    /// and the helper exits instead of waiting for another client.
    ClientLost,
}

/// Fatal server error. Per-connection problems (broken pipe, bad frames,
/// rejected handshakes, client security rejections) never surface here: the
/// connection is closed and the server keeps accepting clients.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    /// Binding or accepting on the named pipe failed.
    #[error("named pipe error: {0}")]
    Pipe(#[from] io::Error),
    /// Resolving the expected client SID failed.
    #[error("security error: {0}")]
    Security(#[from] SecurityError),
}

/// What ended the current client connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectionEnd {
    /// Client disconnected, sent a bad handshake or a bad frame (and no job
    /// was active); the server accepts the next client.
    Disconnected,
    /// No frame arrived within the idle timeout (any active job was
    /// cancelled); the helper exits.
    IdleTimeout,
    /// Client sent `Shutdown` (any active job was cancelled and awaited); the
    /// helper exits.
    Shutdown,
    /// The external shutdown future resolved (any active job was cancelled).
    ExternalShutdown,
    /// The client disconnected while a job was active; the job was cancelled
    /// and the helper exits.
    ClientLost,
}

// ---------------------------------------------------------------------------
// Logger
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Logger {
    inner: Arc<LoggerInner>,
}

struct LoggerInner {
    file: Mutex<Option<File>>,
}

impl Logger {
    fn open(path: Option<&Path>) -> Self {
        let file = match path {
            None => None,
            Some(path) => match open_log_file(path) {
                Ok(file) => Some(file),
                Err(err) => {
                    eprintln!(
                        "[win-package-hub-helper] warning: cannot open log file {}: {err}; logging to stderr",
                        path.display()
                    );
                    None
                }
            },
        };
        Self {
            inner: Arc::new(LoggerInner {
                file: Mutex::new(file),
            }),
        }
    }

    fn log(&self, message: &str) {
        let line = format!(
            "{} [win-package-hub-helper] {message}",
            chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ")
        );
        let mut guard = match self.inner.file.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        match guard.as_mut() {
            Some(file) => {
                if let Err(err) = writeln!(file, "{line}").and_then(|()| file.flush()) {
                    eprintln!(
                        "[win-package-hub-helper] warning: failed to write log file: {err}; {line}"
                    );
                }
            }
            None => eprintln!("{line}"),
        }
    }
}

fn open_log_file(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    OpenOptions::new().create(true).append(true).open(path)
}

// ---------------------------------------------------------------------------
// Server loop
// ---------------------------------------------------------------------------

fn log_eprintln(message: &str) {
    eprintln!("[win-package-hub-helper] {message}");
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

/// Sends a reply on the not-yet-split connection; returns `false` if the
/// connection is no longer writable.
async fn try_send(conn: &mut PipeConnection, msg: &ServerMsg) -> bool {
    match conn.send_frame(msg).await {
        Ok(()) => true,
        Err(err) => {
            log_eprintln(&format!("failed to send reply: {err}"));
            false
        }
    }
}

/// Runs the helper named pipe server until shutdown.
///
/// * Resolves and validates the expected client SID (from
///   [`HelperConfig::client_sid`] or, with a warning, the helper's own user
///   SID).
/// * Binds the pipe with [`PipeServer::bind_for_sid`] (restricted DACL).
/// * Accepts one client at a time (with `idle_timeout` and the external
///   `shutdown` future); handshake, security checks and job execution happen
///   in [`handle_connection`].
/// * A clean disconnect without an active job goes back to accepting clients
///   with the same nonce; any active job interrupted by disconnect, idle
///   timeout, `Shutdown` or external shutdown is cancelled first.
///
/// Logs go to the configured log file (default
/// `%PROGRAMDATA%\win-package-hub\logs\helper.log`) or to stderr when no file is
/// configured or the file cannot be opened.
pub async fn run_server<F>(
    config: HelperConfig,
    provider: Arc<dyn PackageProvider>,
    shutdown: F,
) -> Result<ServerExit, ServerError>
where
    F: Future<Output = ()>,
{
    let logger = Logger::open(config.log_file.as_deref());

    let expected_sid = match &config.client_sid {
        Some(sid) => normalize_sid_string(sid)?,
        None => {
            logger.log(
                "warning: --client-sid was not provided; falling back to the helper process user SID",
            );
            current_user_sid_string()?
        }
    };

    logger.log(&format!(
        "starting: pipe={} app_version={} idle_timeout={}s protocol={} client_sid={} log_file={}",
        config.pipe_name,
        config.app_version,
        config.idle_timeout.as_secs(),
        PROTOCOL_VERSION,
        expected_sid,
        config
            .log_file
            .as_deref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "<stderr>".to_owned())
    ));

    let mut server = match PipeServer::bind_for_sid(&config.pipe_name, &expected_sid) {
        Ok(server) => server,
        Err(err) => {
            logger.log(&format!("fatal: failed to bind pipe: {err}"));
            return Err(ServerError::Pipe(err));
        }
    };
    logger.log(&format!(
        "listening on {} (DACL: client SID + SYSTEM + Administrators)",
        server.path()
    ));
    tokio::pin!(shutdown);

    loop {
        let accepted = tokio::select! {
            biased;
            _ = shutdown.as_mut() => {
                logger.log("external shutdown requested while waiting for a client");
                return Ok(ServerExit::ExternalShutdown);
            }
            result = tokio::time::timeout(config.idle_timeout, server.accept()) => result,
        };

        let conn = match accepted {
            Ok(Ok(conn)) => conn,
            Ok(Err(err)) => {
                logger.log(&format!("fatal: accept failed: {err}"));
                return Err(ServerError::Pipe(err));
            }
            Err(_elapsed) => {
                logger.log(&format!(
                    "no client connected within {}s; exiting by idle timeout",
                    config.idle_timeout.as_secs()
                ));
                return Ok(ServerExit::IdleTimeout);
            }
        };

        logger.log(&format!("client connected on {}", server.path()));
        match handle_connection(
            conn,
            &config,
            &expected_sid,
            &provider,
            &logger,
            &mut shutdown,
        )
        .await
        {
            ConnectionEnd::Disconnected => {
                logger.log("connection closed; waiting for the next client");
            }
            ConnectionEnd::IdleTimeout => {
                logger.log("idle timeout expired; exiting");
                return Ok(ServerExit::IdleTimeout);
            }
            ConnectionEnd::Shutdown => {
                logger.log("shutdown requested by client; exiting");
                return Ok(ServerExit::Shutdown);
            }
            ConnectionEnd::ExternalShutdown => {
                logger.log("external shutdown requested; exiting");
                return Ok(ServerExit::ExternalShutdown);
            }
            ConnectionEnd::ClientLost => {
                logger.log("client disconnected during an active job; job cancelled, exiting");
                return Ok(ServerExit::ClientLost);
            }
        }
    }
}

async fn provider_version(provider: &Arc<dyn PackageProvider>) -> Option<String> {
    match tokio::time::timeout(HELLO_STATUS_TIMEOUT, provider.status()).await {
        Ok(ProviderStatus::Ready(info)) => info.version,
        _ => None,
    }
}

fn client_name_of(image_path: &str) -> &str {
    Path::new(image_path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
}

/// Verifies the connected pipe client: user SID via impersonation and,
/// optionally, the client image file name.
///
/// Must be called after the first frame was read from the pipe: Windows only
/// lets the server impersonate a pipe client after the client has written to
/// the pipe and the server has read from it. Synchronous on purpose — no
/// `.await` happens while the thread is impersonating the client.
fn verify_client(
    conn: &PipeConnection,
    config: &HelperConfig,
    expected_sid: &str,
    logger: &Logger,
) -> Result<(), HelperError> {
    match conn.client_sid() {
        Ok(actual) => {
            if actual != expected_sid {
                logger.log(&format!(
                    "client SID mismatch: got {actual}, expected {expected_sid}"
                ));
                return Err(HelperError::new(
                    CODE_CLIENT_REJECTED,
                    format!("client SID {actual} is not allowed to use this helper"),
                    false,
                ));
            }
        }
        Err(err) => {
            logger.log(&format!("failed to determine client SID: {err}"));
            return Err(HelperError::new(
                CODE_CLIENT_REJECTED,
                format!("failed to verify client SID: {err}"),
                false,
            ));
        }
    }

    let pid = conn.client_process_id();
    let image_path = match &pid {
        Ok(pid) => match process_image_path(*pid) {
            Ok(path) => Some(path),
            Err(err) => {
                logger.log(&format!(
                    "failed to resolve image path of client pid {pid}: {err}"
                ));
                None
            }
        },
        Err(err) => {
            logger.log(&format!("failed to determine client pid: {err}"));
            None
        }
    };
    match (&pid, &image_path) {
        (Ok(pid), Some(path)) => logger.log(&format!("client verified: pid={pid} image={path}")),
        (Ok(pid), None) => logger.log(&format!("client verified: pid={pid} image=<unknown>")),
        (Err(_), _) => logger.log("client verified: pid=<unknown> image=<unknown>"),
    }

    if let Some(required) = &config.require_client_name {
        let Some(path) = &image_path else {
            return Err(HelperError::new(
                CODE_CLIENT_REJECTED,
                format!("could not verify client image name (expected {required:?})"),
                false,
            ));
        };
        let actual = client_name_of(path);
        if !actual.eq_ignore_ascii_case(required) {
            logger.log(&format!(
                "client image name mismatch: got {actual:?}, expected {required:?}"
            ));
            return Err(HelperError::new(
                CODE_CLIENT_REJECTED,
                format!("client image {actual:?} does not match required {required:?}"),
                false,
            ));
        }
    }
    Ok(())
}

enum ReadEvent {
    Frame(Result<ClientMsg, FrameError>),
    IdleTimeout,
    JobDone(Option<Result<(), JoinError>>),
    WriterDone,
    Shutdown,
}

struct ActiveJob {
    job_id: Uuid,
    cancel: CancellationToken,
    handle: JoinHandle<()>,
}

/// Cancels the active job (if any) and waits up to `grace` for its task to
/// finish, aborting it afterwards.
async fn stop_active_job(
    active: &mut Option<ActiveJob>,
    grace: Duration,
    logger: &Logger,
    reason: &str,
) {
    let Some(job) = active.take() else {
        return;
    };
    let ActiveJob {
        job_id,
        cancel,
        mut handle,
    } = job;
    logger.log(&format!("cancelling active job {job_id} ({reason})"));
    cancel.cancel();
    match tokio::time::timeout(grace, &mut handle).await {
        Ok(Ok(())) => logger.log(&format!("job {job_id} stopped after cancellation")),
        Ok(Err(err)) => logger.log(&format!("job {job_id} task ended with error: {err}")),
        Err(_) => {
            logger.log(&format!(
                "job {job_id} did not stop within {}s; aborting task",
                grace.as_secs()
            ));
            handle.abort();
            let _ = handle.await;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OperationKind {
    Install,
    Uninstall,
    Upgrade,
}

impl OperationKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Uninstall => "uninstall",
            Self::Upgrade => "upgrade",
        }
    }
}

enum JobRequest {
    Install(InstallRequest),
    Uninstall(UninstallRequest),
    Upgrade(UpgradeRequest),
}

#[derive(Clone)]
struct JobSink {
    out: mpsc::UnboundedSender<ServerMsg>,
    logger: Logger,
}

/// Log writer that turns provider log lines into `ServerMsg::LogChunk`
/// frames. Lines are enqueued synchronously into the connection's writer
/// queue, so they are ordered with `Progress`/`Finished`/`Error` frames sent
/// through the same unbounded channel.
struct JobLogWriter {
    job_id: Uuid,
    out: mpsc::UnboundedSender<ServerMsg>,
    seq: AtomicU64,
}

impl JobLogWriter {
    fn new(job_id: Uuid, out: mpsc::UnboundedSender<ServerMsg>) -> Self {
        Self {
            job_id,
            out,
            seq: AtomicU64::new(0),
        }
    }
}

impl LogWriter for JobLogWriter {
    fn write_line(&self, stream: LogStream, line: &str) {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst);
        let text = convert::format_log_line(stream, line);
        let _ = self.out.send(ServerMsg::LogChunk {
            job_id: self.job_id,
            seq,
            lines: vec![text],
        });
    }
}

/// Validates `spec`, creates the cancellation token/progress channel/log
/// sink, enqueues `Accepted` and spawns the job task.
fn start_job(
    kind: OperationKind,
    job_id: Uuid,
    spec: OpSpec,
    active: &mut Option<ActiveJob>,
    provider: &Arc<dyn PackageProvider>,
    out_tx: &mpsc::UnboundedSender<ServerMsg>,
    logger: &Logger,
) {
    if let Some(job) = active.as_ref() {
        logger.log(&format!(
            "{} request for job {job_id} rejected: job {} is still active",
            kind.as_str(),
            job.job_id
        ));
        let _ = out_tx.send(ServerMsg::Error {
            job_id: Some(job_id),
            error: HelperError::new(
                CODE_BUSY,
                format!("another job is already active: {}", job.job_id),
                true,
            ),
        });
        return;
    }

    let converted = match kind {
        OperationKind::Install => {
            convert::to_install_request(&spec, provider.id()).map(JobRequest::Install)
        }
        OperationKind::Uninstall => {
            convert::to_uninstall_request(&spec, provider.id()).map(JobRequest::Uninstall)
        }
        OperationKind::Upgrade => {
            convert::to_upgrade_request(&spec, provider.id()).map(JobRequest::Upgrade)
        }
    };
    let request = match converted {
        Ok(request) => request,
        Err(err) => {
            logger.log(&format!(
                "{} request for job {job_id} is invalid: {}",
                kind.as_str(),
                err.message()
            ));
            let _ = out_tx.send(ServerMsg::Error {
                job_id: Some(job_id),
                error: err.into_helper_error(),
            });
            return;
        }
    };

    let cancel = CancellationToken::new();
    let (progress_tx, progress_rx) = mpsc::channel::<CoreProgressEvent>(PROGRESS_CHANNEL_CAPACITY);
    let log_writer = JobLogWriter::new(job_id, out_tx.clone());
    let ctx = OpCtx::new(
        JobId::from_uuid(job_id),
        cancel.clone(),
        progress_tx,
        LogSink::new(log_writer),
    );

    logger.log(&format!(
        "job {job_id} accepted: {} {} (provider={}, scope={:?}, mode={:?})",
        kind.as_str(),
        spec.id,
        spec.provider,
        spec.scope,
        spec.mode
    ));

    // `Accepted` is enqueued before the job task is spawned; every later
    // Progress/LogChunk/terminal frame goes through the same FIFO channel.
    let _ = out_tx.send(ServerMsg::Accepted { job_id });

    let sink = JobSink {
        out: out_tx.clone(),
        logger: logger.clone(),
    };
    let handle = tokio::spawn(run_job(
        provider.clone(),
        job_id,
        kind,
        request,
        ctx,
        progress_rx,
        sink,
    ));
    *active = Some(ActiveJob {
        job_id,
        cancel,
        handle,
    });
}

async fn run_job(
    provider: Arc<dyn PackageProvider>,
    job_id: Uuid,
    kind: OperationKind,
    request: JobRequest,
    ctx: OpCtx,
    progress_rx: mpsc::Receiver<CoreProgressEvent>,
    sink: JobSink,
) {
    let forward_out = sink.out.clone();
    let mut forwarder = tokio::spawn(async move {
        let mut rx = progress_rx;
        while let Some(event) = rx.recv().await {
            let event = convert::progress_event_to_proto(&event);
            if forward_out
                .send(ServerMsg::Progress { job_id, event })
                .is_err()
            {
                break;
            }
        }
    });

    let result = match request {
        JobRequest::Install(request) => provider.install(ctx, request).await,
        JobRequest::Uninstall(request) => provider.uninstall(ctx, request).await,
        JobRequest::Upgrade(request) => provider.upgrade(ctx, request).await,
    };

    // `ctx` (and with it the progress sender) was dropped when the provider
    // future completed; wait for the forwarder to drain remaining events.
    match tokio::time::timeout(PROGRESS_DRAIN_TIMEOUT, &mut forwarder).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => sink
            .logger
            .log(&format!("job {job_id}: progress forwarder failed: {err}")),
        Err(_) => {
            sink.logger.log(&format!(
                "job {job_id}: progress forwarder did not stop in time; aborting"
            ));
            forwarder.abort();
            let _ = forwarder.await;
        }
    }

    match result {
        Ok(outcome) => {
            sink.logger.log(&format!(
                "job {job_id} finished: {} ok (installed_version={:?}, reboot_required={}, already_satisfied={})",
                kind.as_str(),
                outcome.installed_version.as_ref().map(|v| v.as_str()),
                outcome.reboot_required,
                outcome.already_satisfied
            ));
            let _ = sink.out.send(ServerMsg::Finished {
                job_id,
                outcome: convert::outcome_to_proto(&outcome),
            });
        }
        Err(error) => {
            sink.logger.log(&format!(
                "job {job_id} finished: {} failed: {error}",
                kind.as_str()
            ));
            let helper_error: HelperError = convert::provider_error_to_helper_error(&error);
            let _ = sink.out.send(ServerMsg::Error {
                job_id: Some(job_id),
                error: helper_error,
            });
        }
    }
}

/// Serves one client connection: security checks and handshake first, then
/// concurrent reading (this task) and writing (writer task) during the
/// authenticated phase.
async fn handle_connection<F>(
    mut conn: PipeConnection,
    config: &HelperConfig,
    expected_sid: &str,
    provider: &Arc<dyn PackageProvider>,
    logger: &Logger,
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

    let first_msg = match first {
        Err(_elapsed) => {
            logger.log("client did not send Hello in time; closing connection");
            return ConnectionEnd::Disconnected;
        }
        Ok(Err(FrameError::UnexpectedEof)) => {
            logger.log("client disconnected before Hello");
            return ConnectionEnd::Disconnected;
        }
        Ok(Err(FrameError::Io(err))) => {
            logger.log(&format!("connection error before Hello: {err}"));
            return ConnectionEnd::Disconnected;
        }
        Ok(Err(err @ (FrameError::InvalidJson(_) | FrameError::TooLarge { .. }))) => {
            logger.log(&format!("invalid first frame: {err}; closing connection"));
            let _ = try_send(
                &mut conn,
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

    // The client has written and we have read, so impersonation works now.
    if let Err(error) = verify_client(&conn, config, expected_sid, logger) {
        logger.log(&format!(
            "client rejected: {} ({})",
            error.message, error.code
        ));
        let _ = try_send(
            &mut conn,
            &ServerMsg::Error {
                job_id: None,
                error,
            },
        )
        .await;
        return ConnectionEnd::Disconnected;
    }

    let client_hello = match first_msg {
        ClientMsg::Hello(hello) => hello,
        other => {
            logger.log(&format!(
                "first frame must be Hello, got {}; closing connection",
                message_kind(&other)
            ));
            let _ = try_send(
                &mut conn,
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

    let winget_version = provider_version(provider).await;
    match validate_hello_with_winget(
        &client_hello,
        &config.nonce,
        PROTOCOL_VERSION,
        &config.app_version,
        winget_version,
    ) {
        Ok(ack) => {
            logger.log(&format!(
                "handshake accepted: client app_version={} protocol={} winget_version={:?}",
                client_hello.app_version, client_hello.protocol, ack.winget_version
            ));
            if !try_send(&mut conn, &ServerMsg::HelloAck(ack)).await {
                return ConnectionEnd::Disconnected;
            }
        }
        Err(err) => {
            logger.log(&format!(
                "handshake rejected: {} ({err}); closing connection",
                err.code()
            ));
            let _ = try_send(
                &mut conn,
                &ServerMsg::Error {
                    job_id: None,
                    error: HelperError::new(err.code(), err.to_string(), false),
                },
            )
            .await;
            return ConnectionEnd::Disconnected;
        }
    }

    // ---------- Authenticated phase: split read/write ----------
    let (mut read_half, mut write_half) = conn.into_split();
    let (out_tx, out_rx) = mpsc::unbounded_channel::<ServerMsg>();
    let (writer_done_tx, mut writer_done_rx) = oneshot::channel::<()>();
    let writer_logger = logger.clone();
    let mut writer_handle = tokio::spawn(async move {
        let mut out_rx = out_rx;
        while let Some(msg) = out_rx.recv().await {
            if let Err(err) = write_half.send_frame(&msg).await {
                writer_logger.log(&format!("failed to send message to client: {err}"));
                break;
            }
        }
        drop(writer_done_tx);
    });

    let mut active: Option<ActiveJob> = None;
    let end = loop {
        let event = {
            let job_wait = async {
                match active.as_mut() {
                    Some(job) => Some((&mut job.handle).await),
                    None => std::future::pending::<Option<Result<(), JoinError>>>().await,
                }
            };
            tokio::select! {
                biased;
                _ = shutdown.as_mut() => ReadEvent::Shutdown,
                _ = &mut writer_done_rx => ReadEvent::WriterDone,
                result = job_wait => ReadEvent::JobDone(result),
                result = tokio::time::timeout(config.idle_timeout, read_half.recv_frame::<ClientMsg>()) => {
                    match result {
                        Ok(frame) => ReadEvent::Frame(frame),
                        Err(_) => ReadEvent::IdleTimeout,
                    }
                }
            }
        };

        match event {
            ReadEvent::Shutdown => {
                logger.log("external shutdown requested; closing connection");
                stop_active_job(&mut active, JOB_STOP_GRACE, logger, "external shutdown").await;
                break ConnectionEnd::ExternalShutdown;
            }
            ReadEvent::WriterDone => {
                logger.log("connection writer stopped");
                if active.is_some() {
                    stop_active_job(&mut active, JOB_STOP_GRACE, logger, "client disconnected")
                        .await;
                    break ConnectionEnd::ClientLost;
                }
                break ConnectionEnd::Disconnected;
            }
            ReadEvent::IdleTimeout => {
                if active.is_some() {
                    logger.log(&format!(
                        "client was silent for {}s with an active job; cancelling job and exiting",
                        config.idle_timeout.as_secs()
                    ));
                    stop_active_job(&mut active, JOB_STOP_GRACE, logger, "idle timeout").await;
                } else {
                    logger.log(&format!(
                        "no message within {}s; closing connection and exiting",
                        config.idle_timeout.as_secs()
                    ));
                }
                break ConnectionEnd::IdleTimeout;
            }
            ReadEvent::JobDone(result) => {
                if let Some(job) = active.take() {
                    match result {
                        Some(Ok(())) => {
                            logger.log(&format!("job {} task finished", job.job_id));
                        }
                        Some(Err(err)) => {
                            logger.log(&format!("job {} task failed: {err}", job.job_id));
                            if !err.is_cancelled() {
                                let _ = out_tx.send(ServerMsg::Error {
                                    job_id: Some(job.job_id),
                                    error: HelperError::new(
                                        CODE_INTERNAL_ERROR,
                                        format!("job task failed: {err}"),
                                        false,
                                    ),
                                });
                            }
                        }
                        None => {}
                    }
                }
            }
            ReadEvent::Frame(Ok(msg)) => match msg {
                ClientMsg::Ping => {
                    let _ = out_tx.send(ServerMsg::Pong);
                }
                ClientMsg::Shutdown => {
                    logger.log("shutdown requested by client");
                    stop_active_job(&mut active, JOB_STOP_GRACE, logger, "client shutdown").await;
                    break ConnectionEnd::Shutdown;
                }
                ClientMsg::Install { job_id, spec } => {
                    start_job(
                        OperationKind::Install,
                        job_id,
                        spec,
                        &mut active,
                        provider,
                        &out_tx,
                        logger,
                    );
                }
                ClientMsg::Uninstall { job_id, spec } => {
                    start_job(
                        OperationKind::Uninstall,
                        job_id,
                        spec,
                        &mut active,
                        provider,
                        &out_tx,
                        logger,
                    );
                }
                ClientMsg::Upgrade { job_id, spec } => {
                    start_job(
                        OperationKind::Upgrade,
                        job_id,
                        spec,
                        &mut active,
                        provider,
                        &out_tx,
                        logger,
                    );
                }
                ClientMsg::Cancel { job_id } => match active.as_ref() {
                    Some(job) if job.job_id == job_id => {
                        logger.log(&format!("cancel requested for job {job_id}"));
                        job.cancel.cancel();
                    }
                    _ => {
                        logger.log(&format!("cancel requested for unknown job {job_id}"));
                        let _ = out_tx.send(ServerMsg::Error {
                            job_id: Some(job_id),
                            error: HelperError::new(
                                CODE_UNKNOWN_JOB,
                                format!("no active job with id {job_id}"),
                                false,
                            ),
                        });
                    }
                },
                ClientMsg::Hello(_) => {
                    logger.log("unexpected second Hello on an authenticated connection");
                    let _ = out_tx.send(ServerMsg::Error {
                        job_id: None,
                        error: HelperError::new(
                            CODE_UNEXPECTED_MESSAGE,
                            "Hello was already processed on this connection",
                            false,
                        ),
                    });
                }
            },
            ReadEvent::Frame(Err(FrameError::UnexpectedEof)) => {
                logger.log("client disconnected");
                if active.is_some() {
                    stop_active_job(&mut active, JOB_STOP_GRACE, logger, "client disconnected")
                        .await;
                    break ConnectionEnd::ClientLost;
                }
                break ConnectionEnd::Disconnected;
            }
            ReadEvent::Frame(Err(FrameError::Io(err))) => {
                logger.log(&format!("connection error: {err}"));
                if active.is_some() {
                    stop_active_job(&mut active, JOB_STOP_GRACE, logger, "client disconnected")
                        .await;
                    break ConnectionEnd::ClientLost;
                }
                break ConnectionEnd::Disconnected;
            }
            ReadEvent::Frame(Err(
                err @ (FrameError::InvalidJson(_) | FrameError::TooLarge { .. }),
            )) => {
                // The stream may be desynchronized (TooLarge leaves the body
                // unread), so report and close instead of reading further.
                logger.log(&format!("invalid frame: {err}; closing connection"));
                let _ = out_tx.send(ServerMsg::Error {
                    job_id: None,
                    error: HelperError::new(CODE_INVALID_FRAME, err.to_string(), false),
                });
                if active.is_some() {
                    stop_active_job(
                        &mut active,
                        JOB_STOP_GRACE,
                        logger,
                        "invalid frame with active job",
                    )
                    .await;
                    break ConnectionEnd::ClientLost;
                }
                break ConnectionEnd::Disconnected;
            }
        }
    };

    // Let the writer drain queued frames (including a terminal Finished /
    // Error frame for a cancelled job), then close the pipe.
    drop(out_tx);
    match tokio::time::timeout(WRITER_JOIN_TIMEOUT, &mut writer_handle).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => logger.log(&format!("writer task failed: {err}")),
        Err(_) => {
            logger.log("writer task did not finish in time; aborting");
            writer_handle.abort();
            let _ = writer_handle.await;
        }
    }
    end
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
    fn parse_args_minimal_uses_defaults() {
        let config = parse_args(args(&[
            "--pipe-name",
            "win-package-hub-helper",
            "--nonce",
            &nonce(),
            "--app-version",
            "0.1.0",
        ]))
        .unwrap();
        assert_eq!(
            config,
            HelperConfig {
                pipe_name: "win-package-hub-helper".to_owned(),
                nonce: nonce(),
                app_version: "0.1.0".to_owned(),
                idle_timeout: Duration::from_secs(DEFAULT_IDLE_TIMEOUT_SECS),
                client_sid: None,
                log_file: Some(default_log_file_path()),
                require_client_name: Some(DEFAULT_CLIENT_NAME.to_owned()),
            }
        );
        assert_eq!(config.idle_timeout, Duration::from_secs(600));
        assert_eq!(
            config.require_client_name.as_deref(),
            Some("win-package-hub.exe")
        );
        assert!(config
            .log_file
            .as_ref()
            .unwrap()
            .ends_with(Path::new("win-package-hub").join("logs").join("helper.log")));
    }

    #[test]
    fn parse_args_full_and_equals_forms() {
        let config = parse_args(args(&[
            r"--pipe-name=\\.\pipe\win-package-hub-test",
            "--nonce",
            &nonce(),
            "--app-version=1.2.3",
            "--idle-timeout-sec",
            "30",
        ]))
        .unwrap();
        assert_eq!(config.pipe_name, r"\\.\pipe\win-package-hub-test");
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
        assert_eq!(config.client_sid, None);
        assert_eq!(
            config.require_client_name.as_deref(),
            Some("win-package-hub.exe")
        );
    }

    #[test]
    fn parse_args_security_and_logging_flags() {
        let config = parse_args(args(&[
            "--pipe-name",
            "p",
            "--nonce",
            &nonce(),
            "--app-version",
            "0.1.0",
            "--client-sid",
            "s-1-5-18",
            "--log-file",
            r"C:\temp\helper.log",
            "--require-client-name=my-win-package-hub.exe",
        ]))
        .unwrap();
        assert_eq!(config.client_sid.as_deref(), Some("S-1-5-18"));
        assert_eq!(config.log_file, Some(PathBuf::from(r"C:\temp\helper.log")));
        assert_eq!(
            config.require_client_name.as_deref(),
            Some("my-win-package-hub.exe")
        );

        let config = parse_args(args(&[
            "--pipe-name",
            "p",
            "--nonce",
            &nonce(),
            "--app-version",
            "0.1.0",
            "--no-client-name-check",
        ]))
        .unwrap();
        assert_eq!(config.require_client_name, None);
    }

    #[test]
    fn parse_args_rejects_bad_security_flags() {
        for bad_sid in ["not-a-sid", "S-1-5-21-x", "S-1-5-18)(A;;GA;;;WD"] {
            let result = parse_args(vec![
                "--pipe-name".to_owned(),
                "p".to_owned(),
                "--nonce".to_owned(),
                nonce(),
                "--app-version".to_owned(),
                "0.1.0".to_owned(),
                "--client-sid".to_owned(),
                bad_sid.to_owned(),
            ]);
            assert!(
                matches!(
                    result,
                    Err(ConfigError::InvalidValue {
                        arg: "--client-sid",
                        ..
                    })
                ),
                "SID {bad_sid:?} should be rejected, got {result:?}"
            );
        }

        // Mutually exclusive client-name flags.
        let result = parse_args(args(&[
            "--pipe-name",
            "p",
            "--nonce",
            &nonce(),
            "--app-version",
            "0.1.0",
            "--require-client-name",
            "win-package-hub.exe",
            "--no-client-name-check",
        ]));
        assert_eq!(
            result.unwrap_err(),
            ConfigError::Conflict("--require-client-name", "--no-client-name-check")
        );

        // Duplicate boolean flag.
        let result = parse_args(args(&[
            "--pipe-name",
            "p",
            "--nonce",
            &nonce(),
            "--app-version",
            "0.1.0",
            "--no-client-name-check",
            "--no-client-name-check",
        ]));
        assert_eq!(
            result.unwrap_err(),
            ConfigError::Duplicate("--no-client-name-check")
        );

        // Boolean flag with an inline value.
        let result = parse_args(args(&[
            "--pipe-name",
            "p",
            "--nonce",
            &nonce(),
            "--app-version",
            "0.1.0",
            "--no-client-name-check=1",
        ]));
        assert!(matches!(
            result,
            Err(ConfigError::InvalidValue {
                arg: "--no-client-name-check",
                ..
            })
        ));

        // Names with path separators are rejected.
        for bad_name in [
            r"dir\win-package-hub.exe",
            "dir/win-package-hub.exe",
            "..",
            ".",
        ] {
            let result = parse_args(vec![
                "--pipe-name".to_owned(),
                "p".to_owned(),
                "--nonce".to_owned(),
                nonce(),
                "--app-version".to_owned(),
                "0.1.0".to_owned(),
                "--require-client-name".to_owned(),
                bad_name.to_owned(),
            ]);
            assert!(
                matches!(
                    result,
                    Err(ConfigError::InvalidValue {
                        arg: "--require-client-name",
                        ..
                    })
                ),
                "name {bad_name:?} should be rejected, got {result:?}"
            );
        }

        // Missing values for the new value-taking flags.
        for flag in ["--client-sid", "--log-file", "--require-client-name"] {
            let result = parse_args(args(&[
                "--pipe-name",
                "p",
                "--nonce",
                &nonce(),
                "--app-version",
                "0.1.0",
                flag,
            ]));
            assert_eq!(
                result.unwrap_err(),
                ConfigError::MissingValue(match flag {
                    "--client-sid" => "--client-sid",
                    "--log-file" => "--log-file",
                    _ => "--require-client-name",
                })
            );
        }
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
