//! `winget.exe` CLI runner for operations that the COM API does not expose
//! (`pin add/remove`, `export`).
//!
//! The runner is intentionally small and dependency-free:
//!
//! * arguments are passed as an array ([`Command::args`], never through a shell);
//! * `stdin` is `NUL`, `stdout`/`stderr` are captured through pipes;
//! * `CREATE_NO_WINDOW` prevents a console window from flashing;
//! * the child is polled every 20 ms so cancellation ([`CancelToken`]) kills it promptly;
//! * a timeout (120 s by default) kills the child and returns [`WingetError::CliTimeout`];
//! * output bytes are decoded as UTF-8 (BOM aware, UTF-16 BOM aware) with a lossy fallback,
//!   so arbitrary console code pages never panic.
//!
//! [`WingetCli`] implements [`CliExecutor`], which is injectable into
//! [`crate::WingetProvider`] so pin/export error paths can be unit-tested without launching
//! a process.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::WingetError;
use crate::mutation::CancelToken;

/// Default timeout for a single `winget.exe` invocation.
pub(crate) const DEFAULT_CLI_TIMEOUT: Duration = Duration::from_secs(120);
/// Poll interval while waiting for the child process.
const POLL_INTERVAL: Duration = Duration::from_millis(20);
/// `CREATE_NO_WINDOW` process creation flag.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Successful `winget.exe` invocation (exit code 0).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CliOutput {
    /// Decoded standard output.
    pub stdout: String,
    /// Decoded standard error.
    pub stderr: String,
}

/// Injectable abstraction over `winget.exe` invocations (used by `pin`/`export`).
pub(crate) trait CliExecutor: Send + Sync + 'static {
    /// Runs `winget.exe` with `args`; blocks until completion, timeout or cancellation.
    fn execute(&self, args: &[String], cancel: &CancelToken) -> Result<CliOutput, WingetError>;
}

/// Builds arguments for `winget pin add`.
///
/// Verified against winget 1.30.320 (`winget pin add --help`): `--id`, `--exact`,
/// `--source`, `--version` and `--disable-interactivity` are supported. The
/// `--accept-source-agreements` flag exists in the CLI but is intentionally **not** passed:
/// pinning is a local operation and `SetPinRequest` has no agreement field.
pub(crate) fn build_pin_add_args(
    id: &str,
    source: Option<&str>,
    version: Option<&str>,
) -> Vec<String> {
    let mut args = vec![
        "pin".to_owned(),
        "add".to_owned(),
        "--id".to_owned(),
        id.to_owned(),
        "--exact".to_owned(),
    ];
    if let Some(source) = source {
        args.push("--source".to_owned());
        args.push(source.to_owned());
    }
    if let Some(version) = version {
        args.push("--version".to_owned());
        args.push(version.to_owned());
    }
    args.push("--disable-interactivity".to_owned());
    args
}

/// Builds arguments for `winget pin remove`.
pub(crate) fn build_pin_remove_args(id: &str, source: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "pin".to_owned(),
        "remove".to_owned(),
        "--id".to_owned(),
        id.to_owned(),
        "--exact".to_owned(),
    ];
    if let Some(source) = source {
        args.push("--source".to_owned());
        args.push(source.to_owned());
    }
    args.push("--disable-interactivity".to_owned());
    args
}

/// Builds arguments for `winget export -o <output> --include-versions`.
///
/// `--include-versions` is supported by winget 1.30.320 (verified with
/// `winget export --help`) and records the installed version of each package in the export
/// document. `--accept-source-agreements` is intentionally not passed silently.
pub(crate) fn build_export_args(output: &Path) -> Vec<String> {
    vec![
        "export".to_owned(),
        "-o".to_owned(),
        output.to_string_lossy().into_owned(),
        "--include-versions".to_owned(),
        "--disable-interactivity".to_owned(),
    ]
}

/// Candidate `winget.exe` paths in search order: every `PATH` directory, then the App
/// Execution Alias in `%LOCALAPPDATA%\Microsoft\WindowsApps`.
fn winget_candidates(
    path_var: Option<&OsString>,
    local_app_data: Option<&OsString>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = path_var {
        for dir in std::env::split_paths(path) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            candidates.push(dir.join("winget.exe"));
        }
    }
    if let Some(local) = local_app_data {
        candidates.push(
            PathBuf::from(local)
                .join("Microsoft")
                .join("WindowsApps")
                .join("winget.exe"),
        );
    }
    candidates
}

/// Pure lookup helper (testable without touching the file system).
fn locate_winget_with(
    path_var: Option<&OsString>,
    local_app_data: Option<&OsString>,
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    winget_candidates(path_var, local_app_data)
        .into_iter()
        .find(|candidate| is_file(candidate))
}

/// Finds `winget.exe` on `PATH` or in `%LOCALAPPDATA%\Microsoft\WindowsApps`.
///
/// Only file-system metadata is inspected; no process is started. Also used by
/// `WingetProvider::status()` for `ProviderInfo::cli_available`.
pub(crate) fn find_winget_exe() -> Option<PathBuf> {
    let path = std::env::var_os("PATH");
    let local = std::env::var_os("LOCALAPPDATA");
    locate_winget_with(path.as_ref(), local.as_ref(), Path::is_file)
}

/// Real CLI executor that spawns `winget.exe`.
pub(crate) struct WingetCli {
    /// Explicit executable path; `None` locates `winget.exe` on every invocation.
    exe: Option<PathBuf>,
    timeout: Duration,
}

impl WingetCli {
    /// Creates a runner that resolves `winget.exe` (PATH, then WindowsApps) on every call.
    pub(crate) fn detect() -> Self {
        Self {
            exe: None,
            timeout: DEFAULT_CLI_TIMEOUT,
        }
    }

    /// Creates a runner bound to an explicit executable path (tests / diagnostics).
    #[cfg(test)]
    pub(crate) fn with_exe(exe: PathBuf) -> Self {
        Self {
            exe: Some(exe),
            timeout: DEFAULT_CLI_TIMEOUT,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_exe_and_timeout(exe: PathBuf, timeout: Duration) -> Self {
        Self {
            exe: Some(exe),
            timeout,
        }
    }

    fn resolve_exe(&self) -> Result<PathBuf, WingetError> {
        if let Some(exe) = &self.exe {
            return Ok(exe.clone());
        }
        find_winget_exe().ok_or(WingetError::CliNotFound)
    }
}

enum WaitResult {
    Exited(std::process::ExitStatus),
    Cancelled,
    TimedOut,
    WaitFailed(std::io::Error),
}

impl CliExecutor for WingetCli {
    fn execute(&self, args: &[String], cancel: &CancelToken) -> Result<CliOutput, WingetError> {
        if cancel.is_cancelled() {
            return Err(WingetError::CliCancelled);
        }
        let exe = self.resolve_exe()?;
        let program = exe.display().to_string();
        let mut command = Command::new(&exe);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                WingetError::CliNotFound
            } else {
                WingetError::CliSpawn {
                    program: program.clone(),
                    message: err.to_string(),
                }
            }
        })?;

        let stdout_pipe = match child.stdout.take() {
            Some(pipe) => pipe,
            None => {
                reap(&mut child);
                return Err(WingetError::CliSpawn {
                    program,
                    message: "stdout pipe was not captured".to_owned(),
                });
            }
        };
        let stderr_pipe = match child.stderr.take() {
            Some(pipe) => pipe,
            None => {
                reap(&mut child);
                return Err(WingetError::CliSpawn {
                    program,
                    message: "stderr pipe was not captured".to_owned(),
                });
            }
        };

        let stdout_reader = match spawn_reader("winget-cli-stdout", stdout_pipe) {
            Ok(handle) => handle,
            Err(err) => {
                reap(&mut child);
                return Err(WingetError::CliSpawn {
                    program,
                    message: format!("failed to spawn stdout reader thread: {err}"),
                });
            }
        };
        let stderr_reader = match spawn_reader("winget-cli-stderr", stderr_pipe) {
            Ok(handle) => handle,
            Err(err) => {
                reap(&mut child);
                let _ = stdout_reader.join();
                return Err(WingetError::CliSpawn {
                    program,
                    message: format!("failed to spawn stderr reader thread: {err}"),
                });
            }
        };

        let deadline = Instant::now() + self.timeout;
        let wait_result = loop {
            match child.try_wait() {
                Ok(Some(status)) => break WaitResult::Exited(status),
                Ok(None) => {
                    if cancel.is_cancelled() {
                        reap(&mut child);
                        break WaitResult::Cancelled;
                    }
                    if Instant::now() >= deadline {
                        reap(&mut child);
                        break WaitResult::TimedOut;
                    }
                    thread::sleep(POLL_INTERVAL);
                }
                Err(err) => {
                    reap(&mut child);
                    break WaitResult::WaitFailed(err);
                }
            }
        };

        // The child is gone (or reaped), so the pipes reach EOF and the readers finish.
        let stdout = join_reader(stdout_reader, &program)?;
        let stderr = join_reader(stderr_reader, &program)?;
        let stdout = decode_cli_bytes(&stdout);
        let stderr = decode_cli_bytes(&stderr);

        match wait_result {
            WaitResult::Cancelled => Err(WingetError::CliCancelled),
            WaitResult::TimedOut => Err(WingetError::CliTimeout {
                timeout_secs: self.timeout.as_secs(),
            }),
            WaitResult::WaitFailed(err) => Err(WingetError::CliSpawn {
                program,
                message: format!("failed while waiting for winget CLI: {err}"),
            }),
            WaitResult::Exited(status) => {
                if status.success() {
                    Ok(CliOutput { stdout, stderr })
                } else {
                    Err(WingetError::CliFailed {
                        exit_code: status.code(),
                        stdout,
                        stderr,
                    })
                }
            }
        }
    }
}

fn reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_reader(
    name: &str,
    mut pipe: impl Read + Send + 'static,
) -> std::io::Result<thread::JoinHandle<Vec<u8>>> {
    thread::Builder::new().name(name.to_owned()).spawn(move || {
        let mut bytes = Vec::new();
        // Read errors (for example a broken pipe after kill) keep whatever was read.
        let _ = pipe.read_to_end(&mut bytes);
        bytes
    })
}

fn join_reader(handle: thread::JoinHandle<Vec<u8>>, program: &str) -> Result<Vec<u8>, WingetError> {
    handle.join().map_err(|_| WingetError::CliSpawn {
        program: program.to_owned(),
        message: "output reader thread panicked".to_owned(),
    })
}

/// Decodes captured console bytes without ever panicking.
///
/// * UTF-8 BOM (`EF BB BF`) is stripped; UTF-16 LE/BE BOMs are decoded as UTF-16.
/// * Valid UTF-8 is returned as-is; invalid sequences are replaced with `U+FFFD`.
/// * UTF-16 decoding is lossy as well (unpaired surrogates become `U+FFFD`).
pub(crate) fn decode_cli_bytes(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16_lossy(rest, false);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16_lossy(rest, true);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

pub(crate) fn decode_utf16_lossy(bytes: &[u8], big_endian: bool) -> String {
    let (pairs, remainder) = bytes.as_chunks::<2>();
    let units: Vec<u16> = pairs
        .iter()
        .map(|pair| {
            if big_endian {
                u16::from_be_bytes(*pair)
            } else {
                u16::from_le_bytes(*pair)
            }
        })
        .collect();
    let mut text = String::from_utf16_lossy(&units);
    if !remainder.is_empty() {
        text.push('\u{FFFD}');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_add_args_match_winget_1_30_syntax() {
        assert_eq!(
            build_pin_add_args("Git.Git", None, None),
            vec![
                "pin",
                "add",
                "--id",
                "Git.Git",
                "--exact",
                "--disable-interactivity"
            ]
        );
        assert_eq!(
            build_pin_add_args("Git.Git", Some("winget"), Some("2.47.1")),
            vec![
                "pin",
                "add",
                "--id",
                "Git.Git",
                "--exact",
                "--source",
                "winget",
                "--version",
                "2.47.1",
                "--disable-interactivity"
            ]
        );
        // No agreement flags are passed silently.
        assert!(!build_pin_add_args("Git.Git", None, None)
            .iter()
            .any(|arg| arg.contains("accept")));
    }

    #[test]
    fn pin_remove_args_match_winget_1_30_syntax() {
        assert_eq!(
            build_pin_remove_args("Git.Git", None),
            vec![
                "pin",
                "remove",
                "--id",
                "Git.Git",
                "--exact",
                "--disable-interactivity"
            ]
        );
        assert_eq!(
            build_pin_remove_args("Git.Git", Some("winget")),
            vec![
                "pin",
                "remove",
                "--id",
                "Git.Git",
                "--exact",
                "--source",
                "winget",
                "--disable-interactivity"
            ]
        );
    }

    #[test]
    fn export_args_include_output_versions_and_disable_interactivity() {
        let args = build_export_args(Path::new(r"C:\Temp\win-package-hub-export.json"));
        assert_eq!(
            args,
            vec![
                "export",
                "-o",
                r"C:\Temp\win-package-hub-export.json",
                "--include-versions",
                "--disable-interactivity"
            ]
        );
    }

    #[test]
    fn locate_winget_prefers_path_then_windowsapps_alias() {
        let first = PathBuf::from(r"C:\first");
        let second = PathBuf::from(r"C:\second");
        let path = std::env::join_paths([&first, &second]).unwrap();
        let local = OsString::from(r"C:\local");
        let alias = PathBuf::from(r"C:\local")
            .join("Microsoft")
            .join("WindowsApps")
            .join("winget.exe");

        let in_second = second.join("winget.exe");
        let selected =
            locate_winget_with(Some(&path), Some(&local), |p| p == in_second.as_path()).unwrap();
        assert_eq!(selected, in_second);

        let selected =
            locate_winget_with(Some(&path), Some(&local), |p| p == alias.as_path()).unwrap();
        assert_eq!(selected, alias);

        // PATH wins over the WindowsApps alias.
        let in_first = first.join("winget.exe");
        let selected = locate_winget_with(Some(&path), Some(&local), |p| {
            p == in_first.as_path() || p == alias.as_path()
        })
        .unwrap();
        assert_eq!(selected, in_first);

        assert!(locate_winget_with(Some(&path), Some(&local), |_| false).is_none());
        assert!(locate_winget_with(None, None, |_| true).is_none());
    }

    #[test]
    fn decode_handles_utf8_bom_utf16_and_invalid_bytes() {
        assert_eq!(decode_cli_bytes(b""), "");
        assert_eq!(decode_cli_bytes(b"hello"), "hello");
        assert_eq!(decode_cli_bytes(b"\xEF\xBB\xBFhello"), "hello");

        // UTF-16 LE with BOM ("Ok").
        let mut utf16le = vec![0xFF, 0xFE];
        for unit in "Ok".encode_utf16() {
            utf16le.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_cli_bytes(&utf16le), "Ok");

        // UTF-16 BE with BOM ("Ok").
        let mut utf16be = vec![0xFE, 0xFF];
        for unit in "Ok".encode_utf16() {
            utf16be.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(decode_cli_bytes(&utf16be), "Ok");

        // Invalid UTF-8 never panics and produces replacement characters.
        let lossy = decode_cli_bytes(b"bad \xFF\xFE\x00 bytes");
        assert!(lossy.contains("bad "));
        assert!(lossy.contains('\u{FFFD}'));

        // Odd trailing byte in UTF-16 becomes a replacement character.
        assert_eq!(decode_cli_bytes(&[0xFF, 0xFE, b'A', 0, 0x42]), "A\u{FFFD}");
    }

    #[test]
    fn pre_cancelled_token_is_reported_before_spawning() {
        let cli = WingetCli::with_exe(PathBuf::from(r"C:\definitely\missing\winget.exe"));
        let token = CancelToken::new();
        token.cancel();
        let err = cli.execute(&["--version".to_owned()], &token).unwrap_err();
        assert!(matches!(err, WingetError::CliCancelled));
    }

    #[test]
    fn missing_explicit_executable_maps_to_cli_not_found() {
        let cli = WingetCli::with_exe(PathBuf::from(r"C:\definitely\missing\winget.exe"));
        let err = cli
            .execute(&["--version".to_owned()], &CancelToken::new())
            .unwrap_err();
        assert!(
            matches!(err, WingetError::CliNotFound),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn timeout_configuration_is_preserved() {
        let cli =
            WingetCli::with_exe_and_timeout(PathBuf::from("winget.exe"), Duration::from_secs(5));
        assert_eq!(cli.timeout, Duration::from_secs(5));
        assert_eq!(DEFAULT_CLI_TIMEOUT, Duration::from_secs(120));
        assert_eq!(CREATE_NO_WINDOW, 0x0800_0000);
    }
}
