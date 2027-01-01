//! Production helper transport (named pipe + `ShellExecuteExW runas`) and pure helpers.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::{HelperConnection, HelperLaunchError, HelperTransport};

/// Environment variable overriding the helper executable path.
pub const HELPER_PATH_ENV: &str = "WPH_HELPER_PATH";
/// File name of the helper executable shipped next to `win-package-hub.exe`.
pub const HELPER_EXE_NAME: &str = "win-package-hub-helper.exe";

/// Resolves the helper executable path.
///
/// `WPH_HELPER_PATH` (when set and not blank) wins; otherwise
/// `<directory of current_exe>/win-package-hub-helper.exe`.
pub fn resolve_helper_path(env_override: Option<&OsStr>, current_exe_dir: &Path) -> PathBuf {
    match env_override {
        Some(value) if !value.to_string_lossy().trim().is_empty() => PathBuf::from(value),
        _ => current_exe_dir.join(HELPER_EXE_NAME),
    }
}

/// Builds the unique pipe name `win-package-hub-helper-<pid>-<16 hex chars>`.
pub fn build_pipe_name(pid: u32, random_hex: &str) -> String {
    let suffix: String = random_hex.chars().take(16).collect();
    format!("win-package-hub-helper-{pid}-{suffix}")
}

/// Builds the helper command-line arguments.
///
/// The client never passes `--no-client-name-check`: the helper keeps its default
/// `win-package-hub.exe` client image check. The helper's default idle timeout (600 s) is used.
pub fn build_helper_args(
    pipe_name: &str,
    nonce: &str,
    app_version: &str,
    client_sid: &str,
) -> Vec<String> {
    vec![
        "--pipe-name".to_owned(),
        pipe_name.to_owned(),
        "--nonce".to_owned(),
        nonce.to_owned(),
        "--app-version".to_owned(),
        app_version.to_owned(),
        "--client-sid".to_owned(),
        client_sid.to_owned(),
    ]
}

fn map_frame_error(error: helper_proto::FrameError) -> super::HelperTransportError {
    use super::HelperTransportError;
    match error {
        helper_proto::FrameError::UnexpectedEof => {
            HelperTransportError::Closed("helper pipe reached end of stream".to_owned())
        }
        helper_proto::FrameError::Io(io_error) => match io_error.kind() {
            std::io::ErrorKind::UnexpectedEof
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::NotConnected
            | std::io::ErrorKind::WriteZero => HelperTransportError::Closed(io_error.to_string()),
            _ => HelperTransportError::Io(io_error.to_string()),
        },
        helper_proto::FrameError::TooLarge { len, max } => {
            HelperTransportError::Protocol(format!("helper frame too large: {len} > {max}"))
        }
        helper_proto::FrameError::InvalidJson(message) => {
            HelperTransportError::Protocol(format!("invalid helper frame JSON: {message}"))
        }
    }
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use async_trait::async_trait;
    use helper_proto::{ClientMsg, ServerMsg};
    use wingui_platform_win::elevation::{launch_elevated, ElevatedProcess, LaunchError};
    use wingui_platform_win::pipe::{PipeClient, PipeClientReadHalf, PipeClientWriteHalf};
    use wingui_platform_win::security::current_user_sid_string;

    use crate::elevation::{
        HelperLaunchRequest, HelperProcess, HelperReader, HelperTransportError, HelperWriter,
    };

    /// Default retry interval while polling for the helper pipe after launch.
    pub const CONNECT_RETRY_INTERVAL: Duration = Duration::from_millis(200);

    /// Production transport: launches `win-package-hub-helper.exe` elevated through
    /// `ShellExecuteExW runas` and connects to its named pipe.
    #[derive(Debug, Clone)]
    pub struct PipeHelperTransport {
        /// Delay between pipe connection attempts after the process was launched.
        pub retry_interval: Duration,
        /// Explicit helper executable path; `None` resolves `WPH_HELPER_PATH` or the
        /// executable next to `win-package-hub.exe` on every launch.
        pub helper_path: Option<PathBuf>,
    }

    impl Default for PipeHelperTransport {
        fn default() -> Self {
            Self {
                retry_interval: CONNECT_RETRY_INTERVAL,
                helper_path: None,
            }
        }
    }

    impl PipeHelperTransport {
        /// Creates the transport with default settings.
        pub fn new() -> Self {
            Self::default()
        }

        /// Uses an explicit helper executable path instead of environment/next-to-exe
        /// resolution.
        pub fn with_helper_path(mut self, path: impl Into<PathBuf>) -> Self {
            self.helper_path = Some(path.into());
            self
        }

        fn resolve_path(&self) -> PathBuf {
            if let Some(path) = &self.helper_path {
                return path.clone();
            }
            let env_override = std::env::var_os(HELPER_PATH_ENV);
            let current_exe = std::env::current_exe().ok();
            let dir = current_exe
                .as_deref()
                .and_then(Path::parent)
                .unwrap_or_else(|| Path::new(""));
            resolve_helper_path(env_override.as_deref(), dir)
        }
    }

    struct PipeHelperReader {
        inner: PipeClientReadHalf,
    }

    #[async_trait]
    impl HelperReader for PipeHelperReader {
        async fn recv(&mut self) -> Result<ServerMsg, HelperTransportError> {
            self.inner
                .recv_frame::<ServerMsg>()
                .await
                .map_err(map_frame_error)
        }
    }

    struct PipeHelperWriter {
        inner: PipeClientWriteHalf,
    }

    #[async_trait]
    impl HelperWriter for PipeHelperWriter {
        async fn send(&mut self, msg: ClientMsg) -> Result<(), HelperTransportError> {
            self.inner.send_frame(&msg).await.map_err(map_frame_error)
        }
    }

    struct PipeHelperProcess {
        pid: u32,
        process: ElevatedProcess,
    }

    impl HelperProcess for PipeHelperProcess {
        fn pid(&self) -> u32 {
            self.pid
        }

        fn terminate(&self) {
            let _ = self.process.terminate(1);
        }

        fn wait(&self, timeout: Duration) -> bool {
            self.process.wait(timeout).unwrap_or(false)
        }
    }

    #[async_trait]
    impl HelperTransport for PipeHelperTransport {
        async fn launch(
            &self,
            request: HelperLaunchRequest,
        ) -> Result<HelperConnection, HelperLaunchError> {
            let helper_path = self.resolve_path();
            if !helper_path.is_file() {
                return Err(HelperLaunchError::NotFound(
                    helper_path.display().to_string(),
                ));
            }
            let args = build_helper_args(
                &request.pipe_name,
                &request.nonce,
                &request.app_version,
                &request.client_sid,
            );
            let exe = helper_path.clone();
            let launched = tokio::task::spawn_blocking(move || launch_elevated(&exe, &args))
                .await
                .map_err(|error| {
                    HelperLaunchError::LaunchFailed(format!("helper launch task failed: {error}"))
                })?;
            let process = match launched {
                Ok(process) => process,
                Err(LaunchError::Cancelled) => return Err(HelperLaunchError::Cancelled),
                Err(error) => return Err(HelperLaunchError::LaunchFailed(error.to_string())),
            };
            let pid = process.pid();
            let deadline = tokio::time::Instant::now() + request.connect_timeout;
            let retry = if self.retry_interval.is_zero() {
                Duration::from_millis(10)
            } else {
                self.retry_interval
            };
            let client = loop {
                if let Ok(true) = process.wait(Duration::ZERO) {
                    return Err(HelperLaunchError::LaunchFailed(format!(
                        "helper process (pid {pid}) exited before connecting to pipe `{}`",
                        request.pipe_name
                    )));
                }
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    let _ = process.terminate(1);
                    return Err(HelperLaunchError::ConnectTimeout(format!(
                        "timed out connecting to helper pipe `{}`",
                        request.pipe_name
                    )));
                }
                let attempt = (deadline - now).min(retry);
                match PipeClient::connect(&request.pipe_name, attempt).await {
                    Ok(client) => break client,
                    Err(error) if error.kind() == std::io::ErrorKind::TimedOut => continue,
                    Err(error) => {
                        let _ = process.terminate(1);
                        return Err(HelperLaunchError::Other(format!(
                            "failed to connect to helper pipe `{}`: {error}",
                            request.pipe_name
                        )));
                    }
                }
            };
            let (read_half, write_half) = client.into_split();
            Ok(HelperConnection {
                reader: Box::new(PipeHelperReader { inner: read_half }),
                writer: Box::new(PipeHelperWriter { inner: write_half }),
                pid: Some(pid),
                process: Some(Box::new(PipeHelperProcess { pid, process })),
            })
        }
    }

    pub(crate) fn current_sid() -> Result<String, String> {
        current_user_sid_string().map_err(|error| error.to_string())
    }
}

#[cfg(windows)]
pub(crate) use windows_impl::current_sid as current_client_sid;
#[cfg(windows)]
pub use windows_impl::PipeHelperTransport;

#[cfg(not(windows))]
pub(crate) fn current_client_sid() -> Result<String, String> {
    Err("elevated helper is only supported on Windows".to_owned())
}

#[cfg(not(windows))]
struct UnsupportedTransport;

#[cfg(not(windows))]
#[async_trait::async_trait]
impl HelperTransport for UnsupportedTransport {
    async fn launch(
        &self,
        _request: crate::elevation::HelperLaunchRequest,
    ) -> Result<HelperConnection, HelperLaunchError> {
        Err(HelperLaunchError::Other(
            "elevated helper is only supported on Windows".to_owned(),
        ))
    }
}

/// Returns the production transport (`PipeHelperTransport` on Windows).
#[cfg(windows)]
pub fn default_helper_transport() -> Arc<dyn HelperTransport> {
    Arc::new(windows_impl::PipeHelperTransport::default())
}

/// Returns the production transport (`PipeHelperTransport` on Windows).
#[cfg(not(windows))]
pub fn default_helper_transport() -> Arc<dyn HelperTransport> {
    Arc::new(UnsupportedTransport)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elevation::HelperTransportError;
    use helper_proto::FrameError;

    #[test]
    fn helper_path_prefers_env_override_and_falls_back_next_to_exe() {
        let dir = Path::new(r"C:\Program Files\win-package-hub");
        assert_eq!(
            resolve_helper_path(None, dir),
            PathBuf::from(r"C:\Program Files\win-package-hub\win-package-hub-helper.exe")
        );
        assert_eq!(
            resolve_helper_path(Some(OsStr::new("   ")), dir),
            PathBuf::from(r"C:\Program Files\win-package-hub\win-package-hub-helper.exe")
        );
        assert_eq!(
            resolve_helper_path(Some(OsStr::new(r"D:\dev\win-package-hub-helper.exe")), dir),
            PathBuf::from(r"D:\dev\win-package-hub-helper.exe")
        );
    }

    #[test]
    fn pipe_name_contains_pid_and_truncated_random_suffix() {
        let random = "0123456789abcdef".repeat(4);
        assert_eq!(
            build_pipe_name(4242, &random),
            "win-package-hub-helper-4242-0123456789abcdef"
        );
        assert_eq!(
            build_pipe_name(1, "abcdef"),
            "win-package-hub-helper-1-abcdef"
        );
    }

    #[test]
    fn helper_args_match_the_helper_cli() {
        let args = build_helper_args(
            "win-package-hub-helper-1-abc",
            &"ab".repeat(32),
            "0.1.0",
            "S-1-5-21-1-2-3-1001",
        );
        assert_eq!(
            args,
            vec![
                "--pipe-name",
                "win-package-hub-helper-1-abc",
                "--nonce",
                &"ab".repeat(32),
                "--app-version",
                "0.1.0",
                "--client-sid",
                "S-1-5-21-1-2-3-1001",
            ]
        );
        assert!(!args.iter().any(|arg| arg == "--no-client-name-check"));
        assert!(!args.iter().any(|arg| arg == "--idle-timeout-sec"));
        assert_eq!(args.len(), 8);
    }

    #[cfg(windows)]
    #[test]
    fn frame_errors_map_to_closed_protocol_or_io() {
        assert!(matches!(
            map_frame_error(FrameError::UnexpectedEof),
            HelperTransportError::Closed(_)
        ));
        assert!(matches!(
            map_frame_error(FrameError::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "gone"
            ))),
            HelperTransportError::Closed(_)
        ));
        assert!(matches!(
            map_frame_error(FrameError::Io(std::io::Error::other("boom"))),
            HelperTransportError::Io(_)
        ));
        assert!(matches!(
            map_frame_error(FrameError::TooLarge { len: 5, max: 4 }),
            HelperTransportError::Protocol(_)
        ));
        assert!(matches!(
            map_frame_error(FrameError::InvalidJson("bad".into())),
            HelperTransportError::Protocol(_)
        ));
    }
}
