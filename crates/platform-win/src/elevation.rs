//! Launching an elevated helper via `ShellExecuteExW` with the `runas` verb
//! and Windows command-line argument quoting.
//!
//! `launch_elevated` never runs a process in-process: it asks the shell to
//! start `exe` elevated, which makes Windows show the UAC consent prompt.
//! `ERROR_CANCELLED` (1223, the user declined UAC) is mapped to
//! [`LaunchError::Cancelled`] so the runtime can report
//! `helper.uac_declined` (architecture §7).
//!
//! Tests cover only pure functions (argument quoting, error classification,
//! input validation). A real `runas` launch requires a human at the UAC
//! prompt and is documented as a manual step in `docs/poc-helper.md`.

use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::Path;
use std::time::Duration;

use windows::core::{Error as WinError, PCWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{GetProcessId, TerminateProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// Errors returned by [`launch_elevated`].
#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    /// The user declined the UAC prompt (`ERROR_CANCELLED`, 1223).
    #[error("elevation was cancelled by the user")]
    Cancelled,
    /// `ShellExecuteExW` failed with a Win32 error code.
    #[error("ShellExecuteExW failed with Win32 error {code}: {message}")]
    Win32 { code: u32, message: String },
    /// `ShellExecuteExW` failed with a non-Win32 HRESULT.
    #[error("ShellExecuteExW failed: {0}")]
    ShellExecute(#[source] WinError),
    /// Arguments could not be represented as a NUL-terminated command line.
    #[error("invalid elevated launch input: {0}")]
    InvalidInput(&'static str),
    /// `ShellExecuteExW` succeeded but returned no process handle.
    #[error("ShellExecuteExW did not return a process handle")]
    NoProcessHandle,
}

/// A process started through `ShellExecuteExW` with `runas`.
///
/// Owns the process handle returned via `SEE_MASK_NOCLOSEPROCESS`: the handle
/// is closed on drop (the process itself keeps running). The wrapper can be
/// passed to [`crate::job_object::JobObject::assign_process`] because it
/// implements [`AsRawHandle`].
#[derive(Debug)]
pub struct ElevatedProcess {
    handle: OwnedHandle,
}

impl ElevatedProcess {
    /// Process identifier (PID) of the elevated process.
    pub fn pid(&self) -> u32 {
        // SAFETY: `self.handle` is a live process handle owned by `self`;
        // GetProcessId only reads it and returns 0 on failure.
        unsafe { GetProcessId(self.raw_handle()) }
    }

    /// Terminates the process with `exit_code`.
    pub fn terminate(&self, exit_code: u32) -> Result<(), WinError> {
        // SAFETY: `self.handle` is a live process handle with
        // PROCESS_TERMINATE access (ShellExecuteExW grants full access).
        unsafe { TerminateProcess(self.raw_handle(), exit_code) }
    }

    /// Waits up to `timeout` for the process to exit.
    ///
    /// Returns `Ok(true)` if the process has exited, `Ok(false)` on timeout.
    /// A zero timeout polls without blocking.
    pub fn wait(&self, timeout: Duration) -> Result<bool, WinError> {
        let millis = if timeout.as_millis() >= u128::from(u32::MAX) {
            u32::MAX - 1
        } else {
            timeout.as_millis() as u32
        };
        // SAFETY: `self.handle` is a live process handle owned by `self`.
        let result = unsafe { WaitForSingleObject(self.raw_handle(), millis) };
        if result == WAIT_OBJECT_0 {
            Ok(true)
        } else if result == WAIT_TIMEOUT {
            Ok(false)
        } else {
            // WAIT_FAILED (or any unexpected wait result): surface LastError.
            Err(WinError::from_win32())
        }
    }

    fn raw_handle(&self) -> HANDLE {
        HANDLE(self.handle.as_raw_handle())
    }
}

impl AsRawHandle for ElevatedProcess {
    fn as_raw_handle(&self) -> RawHandle {
        self.handle.as_raw_handle()
    }
}

/// Quotes one argument list into a single Windows command-line string.
///
/// The rules follow `CommandLineToArgvW` / MSVC CRT parsing used by
/// `CreateProcessW`:
///
/// - arguments without spaces, tabs, newlines or quotes are emitted as-is;
/// - empty arguments become `""`;
/// - otherwise the argument is wrapped in double quotes, every `"` is escaped
///   as `\"`, and every run of `n` backslashes before a `"` is doubled
///   (`2n` backslashes plus `\"`), as are trailing backslashes before the
///   closing quote (`2n`).
///
/// Arguments are joined with a single space. Embedded NUL characters cannot
/// be represented; [`launch_elevated`] rejects them before quoting.
#[must_use]
pub fn quote_args(args: &[String]) -> String {
    let mut out = String::new();
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        append_quoted_arg(&mut out, arg);
    }
    out
}

fn append_quoted_arg(out: &mut String, arg: &str) {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{0b}' | '"'));
    if !needs_quotes {
        out.push_str(arg);
        return;
    }

    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                // 2n backslashes before the quote, then an escaped quote.
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            other => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
                out.push(other);
            }
        }
    }
    // Trailing backslashes must be doubled so they do not escape the final quote.
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn contains_nul(s: &str) -> bool {
    s.contains('\0')
}

fn path_to_wide_null(path: &Path) -> Result<Vec<u16>, LaunchError> {
    if path.as_os_str().is_empty() {
        return Err(LaunchError::InvalidInput("executable path is empty"));
    }
    if path.as_os_str().encode_wide().any(|unit| unit == 0) {
        return Err(LaunchError::InvalidInput(
            "executable path contains a NUL character",
        ));
    }
    Ok(path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect())
}

/// Extracts the Win32 error code from an HRESULT produced by
/// `Error::from_win32()` (`HRESULT_FROM_WIN32`, facility 7).
fn win32_error_code(err: &WinError) -> Option<u32> {
    let hr = err.code().0 as u32;
    if hr & 0xFFFF_0000 == 0x8007_0000 {
        Some(hr & 0xFFFF)
    } else {
        None
    }
}

fn classify_shell_execute_error(err: WinError) -> LaunchError {
    match win32_error_code(&err) {
        Some(code) if code == ERROR_CANCELLED.0 => LaunchError::Cancelled,
        Some(code) => LaunchError::Win32 {
            code,
            message: err.message(),
        },
        None => LaunchError::ShellExecute(err),
    }
}

/// Starts `exe` elevated (UAC `runas` verb) with `args` and returns a handle
/// to the new process.
///
/// `ShellExecuteExW` is called with `SEE_MASK_NOCLOSEPROCESS` and `SW_HIDE`
/// (the helper is headless). The working directory is inherited from the
/// caller; the caller is expected to pass absolute paths. This function
/// blocks while the UAC prompt is shown and returns
/// [`LaunchError::Cancelled`] if the user declines it. No COM initialization
/// is required for `ShellExecuteExW` with the `runas` verb.
pub fn launch_elevated(exe: &Path, args: &[String]) -> Result<ElevatedProcess, LaunchError> {
    let file = path_to_wide_null(exe)?;
    if args.iter().any(|arg| contains_nul(arg)) {
        return Err(LaunchError::InvalidInput(
            "argument contains a NUL character",
        ));
    }

    let verb = wide_null("runas");
    let parameters = quote_args(args);
    let parameters_wide = if parameters.is_empty() {
        None
    } else {
        Some(wide_null(&parameters))
    };

    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: match &parameters_wide {
            Some(wide) => PCWSTR(wide.as_ptr()),
            None => PCWSTR::null(),
        },
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    // SAFETY: `info` is a fully initialized SHELLEXECUTEINFOW; the wide
    // strings it points to outlive the call. On success with
    // SEE_MASK_NOCLOSEPROCESS the shell transfers ownership of `hProcess` to
    // the caller, which is immediately wrapped in an `OwnedHandle`.
    if let Err(err) = unsafe { ShellExecuteExW(&mut info) } {
        return Err(classify_shell_execute_error(err));
    }

    if info.hProcess.is_invalid() || info.hProcess.0.is_null() {
        return Err(LaunchError::NoProcessHandle);
    }
    // SAFETY: `hProcess` is a valid, owned process handle returned by
    // ShellExecuteExW and is not wrapped anywhere else.
    let handle = unsafe { OwnedHandle::from_raw_handle(info.hProcess.0 as RawHandle) };
    Ok(ElevatedProcess { handle })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::HRESULT;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::UI::Shell::CommandLineToArgvW;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| (*s).to_owned()).collect()
    }

    /// Parses `win-package-hub-helper.exe <quoted args>` with the real Win32
    /// `CommandLineToArgvW` and returns the argument list (without argv[0]).
    fn parse_with_windows(args: &[String]) -> Vec<String> {
        let command_line = format!("win-package-hub-helper.exe {}", quote_args(args));
        let wide: Vec<u16> = command_line
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut argc = 0i32;
        // SAFETY: `wide` is a valid NUL-terminated UTF-16 string that lives
        // for the whole test; the returned block is freed with LocalFree.
        let argv = unsafe { CommandLineToArgvW(PCWSTR(wide.as_ptr()), &mut argc) };
        assert!(
            !argv.is_null(),
            "CommandLineToArgvW failed: {}",
            std::io::Error::last_os_error()
        );
        assert!(argc >= 1);
        // SAFETY: CommandLineToArgvW returned `argc` valid PWSTR entries.
        let parsed: Vec<String> = unsafe { std::slice::from_raw_parts(argv, argc as usize) }
            .iter()
            .map(|entry| unsafe { entry.to_string() }.expect("valid UTF-16 argument"))
            .collect();
        // SAFETY: `argv` was allocated by CommandLineToArgvW's LocalAlloc.
        unsafe {
            LocalFree(Some(HLOCAL(argv.cast())));
        }
        assert_eq!(parsed[0], "win-package-hub-helper.exe");
        parsed[1..].to_vec()
    }

    #[test]
    fn quote_args_simple_cases() {
        assert_eq!(quote_args(&[]), "");
        assert_eq!(quote_args(&strings(&["a", "b"])), "a b");
        assert_eq!(
            quote_args(&strings(&["install", "--id", "Git.Git"])),
            "install --id Git.Git"
        );
        assert_eq!(quote_args(&strings(&["a b", "c"])), "\"a b\" c");
        assert_eq!(quote_args(&strings(&[""])), "\"\"");
        assert_eq!(quote_args(&strings(&["a\tb"])), "\"a\tb\"");
        assert_eq!(quote_args(&strings(&["a\"b"])), "\"a\\\"b\"");
        assert_eq!(
            quote_args(&strings(&[r"C:\dir with space\"])),
            "\"C:\\dir with space\\\\\""
        );
    }

    #[test]
    fn quote_args_roundtrips_through_windows_parser() {
        let cases: Vec<Vec<&str>> = vec![
            vec![],
            vec!["a", "b"],
            vec!["a b", "c\td"],
            vec![""],
            vec!["", "", "x"],
            vec!["say \"hi\""],
            vec![r#"a"b"c"#],
            vec![r#"\"#],
            vec![r#"\\"#],
            vec![r#"a\\\"b"#],
            vec![r#"trailing\\\\"#],
            vec![r#"C:\Program Files\win-package-hub\win-package-hub-helper.exe"#],
            vec![r#"C:\dir with space\"#],
            vec![r#"\\server\share\file name"#],
            vec![
                "--pipe-name",
                "win-package-hub-helper",
                "--nonce",
                "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
                "--app-version",
                "0.1.0",
                "--idle-timeout-sec",
                "600",
            ],
            vec!["--arg=\"quoted value\"", "path with spaces/and\\slashes\\"],
            vec!["mixed \\\" quote \\\\ and space"],
        ];
        for case in cases {
            let args = strings(&case);
            let parsed = parse_with_windows(&args);
            assert_eq!(
                parsed,
                args,
                "args {args:?} quoted as {:?}",
                quote_args(&args)
            );
        }
    }

    #[test]
    fn error_classification_maps_cancelled_and_win32_codes() {
        let cancelled = WinError::from_hresult(HRESULT(0x8007_04C7u32 as i32));
        assert!(matches!(
            classify_shell_execute_error(cancelled),
            LaunchError::Cancelled
        ));

        let access_denied = WinError::from_hresult(HRESULT(0x8007_0005u32 as i32));
        match classify_shell_execute_error(access_denied) {
            LaunchError::Win32 { code, .. } => assert_eq!(code, 5),
            other => panic!("unexpected error: {other:?}"),
        }

        let generic = WinError::from_hresult(HRESULT(0x8000_4005u32 as i32));
        assert!(matches!(
            classify_shell_execute_error(generic),
            LaunchError::ShellExecute(_)
        ));
    }

    #[test]
    fn launch_elevated_validates_input_before_shell_execute() {
        let err = launch_elevated(Path::new(""), &[]).unwrap_err();
        assert!(matches!(err, LaunchError::InvalidInput(_)));

        let err = launch_elevated(Path::new("bad\0path.exe"), &[]).unwrap_err();
        assert!(matches!(err, LaunchError::InvalidInput(_)));

        let err = launch_elevated(
            Path::new("win-package-hub-helper.exe"),
            &["bad\0arg".to_owned()],
        )
        .unwrap_err();
        assert!(matches!(err, LaunchError::InvalidInput(_)));
    }
}
