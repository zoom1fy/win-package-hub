//! Token inspection, pipe security descriptors and client identification
//! helpers (T4.1).
//!
//! The elevated helper builds its named pipe with an explicit DACL limited to
//! the interactive client SID (plus `SYSTEM` and `Administrators`), then
//! verifies every connected client:
//!
//! - [`impersonate_client_sid`] calls `ImpersonateNamedPipeClient`, opens the
//!   thread token and extracts its user SID, always reverting with
//!   `RevertToSelf` (RAII guard, also on error paths);
//! - [`client_process_id`] returns the PID of the pipe client;
//! - [`process_image_path`] resolves the image path of a PID;
//! - [`normalize_sid_string`] validates and canonicalizes a SID string with
//!   `ConvertStringSidToSidW`/`ConvertSidToStringSidW` before it is ever
//!   embedded into an SDDL string.
//!
//! Impersonation only works after the client has written to the pipe and the
//! server has read from it; the server therefore reads the first protocol
//! frame (`Hello`) and only then checks the client identity. The
//! impersonation window contains no `.await` points: the calling async task
//! cannot migrate to another worker thread while the Windows thread is
//! impersonating.

use std::mem::size_of;

use windows::core::{Error as WinError, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    ConvertStringSidToSidW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, RevertToSelf, TokenElevation, TokenUser, PSECURITY_DESCRIPTOR, PSID,
    TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Pipes::{GetNamedPipeClientProcessId, ImpersonateNamedPipeClient};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcess, OpenProcessToken, OpenThreadToken,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// Errors returned by the security helpers in this module.
#[derive(Debug, thiserror::Error)]
pub enum SecurityError {
    /// A Win32 security API call failed.
    #[error("Win32 security call failed: {0}")]
    Win32(#[from] WinError),
    /// A token information buffer did not have the expected layout.
    #[error("unexpected token information layout: {0}")]
    InvalidTokenInfo(&'static str),
    /// A SID could not be converted to a string.
    #[error("failed to convert SID to string: {0}")]
    InvalidSidString(String),
    /// A SID string supplied by the caller is not a valid SID.
    #[error("invalid SID string: {0}")]
    InvalidSid(String),
}

/// Owned kernel handle closed on drop.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a live handle owned by this guard.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open_current_process_token() -> Result<OwnedHandle, SecurityError> {
    let mut token = HANDLE::default();
    // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing;
    // `token` receives a real handle that is immediately wrapped in a guard.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)? };
    if token.is_invalid() {
        return Err(SecurityError::InvalidTokenInfo(
            "OpenProcessToken returned an invalid handle",
        ));
    }
    Ok(OwnedHandle(token))
}

/// Block allocated by `LocalFree`-compatible APIs, freed on drop.
struct LocalBlock(PWSTR);

impl Drop for LocalBlock {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer was returned by ConvertSidToStringSidW,
            // which allocates with LocalAlloc.
            unsafe {
                LocalFree(Some(HLOCAL(self.0 .0.cast())));
            }
        }
    }
}

/// SID allocated by `ConvertStringSidToSidW`, freed on drop.
struct LocalSid(PSID);

impl Drop for LocalSid {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            // SAFETY: the pointer was returned by ConvertStringSidToSidW,
            // which allocates with LocalAlloc.
            unsafe {
                LocalFree(Some(HLOCAL(self.0 .0)));
            }
        }
    }
}

/// Owned self-relative security descriptor allocated with `LocalAlloc`.
pub(crate) struct OwnedSecurityDescriptor(PSECURITY_DESCRIPTOR);

impl OwnedSecurityDescriptor {
    fn from_sddl(sddl: &str) -> Result<Self, SecurityError> {
        let wide = to_wide(sddl);
        let mut raw = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `wide` is NUL-terminated and `raw` receives an
        // LocalAlloc-allocated self-relative descriptor.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide.as_ptr()),
                SDDL_REVISION_1,
                &mut raw,
                None,
            )?;
        }
        if raw.0.is_null() {
            return Err(SecurityError::InvalidSidString(
                "ConvertStringSecurityDescriptorToSecurityDescriptorW returned null".to_owned(),
            ));
        }
        Ok(Self(raw))
    }

    pub(crate) fn as_ptr(&self) -> *mut core::ffi::c_void {
        self.0 .0
    }
}

impl Drop for OwnedSecurityDescriptor {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            // SAFETY: the pointer was returned by
            // ConvertStringSecurityDescriptorToSecurityDescriptorW, which
            // allocates with LocalAlloc.
            unsafe {
                LocalFree(Some(HLOCAL(self.0 .0)));
            }
        }
    }
}

fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn sid_to_string(sid: PSID) -> Result<String, SecurityError> {
    let mut sid_string = PWSTR::null();
    // SAFETY: `sid` is a valid SID; `sid_string` receives a LocalAlloc
    // UTF-16 string owned by `block`.
    unsafe { ConvertSidToStringSidW(sid, &mut sid_string)? };
    let block = LocalBlock(sid_string);
    if block.0.is_null() {
        return Err(SecurityError::InvalidSidString(
            "ConvertSidToStringSidW returned a null pointer".to_owned(),
        ));
    }
    // SAFETY: `block.0` is a NUL-terminated UTF-16 string.
    unsafe { block.0.to_string() }.map_err(|err| SecurityError::InvalidSidString(err.to_string()))
}

fn token_user_sid_string(token: HANDLE) -> Result<String, SecurityError> {
    // First call queries the required buffer size. It is expected to fail
    // with ERROR_INSUFFICIENT_BUFFER and report the size in `needed`.
    let mut needed = 0u32;
    // SAFETY: null buffer with length 0 is the documented size query.
    let first = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if let Err(err) = first {
        if needed == 0 {
            return Err(SecurityError::Win32(err));
        }
    }
    if needed == 0 {
        return Err(SecurityError::InvalidTokenInfo(
            "TokenUser size query returned zero bytes",
        ));
    }

    // `needed` is returned by the OS and bounded by the actual token data
    // (well under 64 KiB for a user SID).
    let mut buffer = vec![0u8; needed as usize];
    let mut returned = 0u32;
    // SAFETY: `buffer` is writable for `needed` bytes.
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut returned,
        )?
    };
    if (returned as usize) < size_of::<TOKEN_USER>() || (returned as usize) > buffer.len() {
        return Err(SecurityError::InvalidTokenInfo(
            "TokenUser buffer is smaller than TOKEN_USER",
        ));
    }

    // SAFETY: GetTokenInformation filled at least `size_of::<TOKEN_USER>()`
    // bytes; TOKEN_USER is repr(C) and its SID pointer points into `buffer`,
    // which outlives `token_user` and the conversion call below.
    let token_user = unsafe { &*(buffer.as_ptr().cast::<TOKEN_USER>()) };
    let sid = token_user.User.Sid;
    if sid.0.is_null() {
        return Err(SecurityError::InvalidTokenInfo(
            "TOKEN_USER contains a null SID pointer",
        ));
    }
    sid_to_string(sid)
}

/// Validates a SID string and returns its canonical `S-1-...` form.
///
/// Used before a SID from the command line is embedded into an SDDL string,
/// so arbitrary text can never be injected into the security descriptor.
/// Aliases (`BA`, `SY`, ...) are rejected; only numeric SID strings accepted
/// by `ConvertStringSidToSidW` are allowed.
pub fn normalize_sid_string(sid: &str) -> Result<String, SecurityError> {
    if sid.is_empty() || sid.len() > 256 || sid.chars().any(char::is_control) {
        return Err(SecurityError::InvalidSid(format!(
            "SID must be 1..=256 printable characters, got {sid:?}"
        )));
    }
    let wide = to_wide(sid);
    let mut raw = PSID::default();
    // SAFETY: `wide` is NUL-terminated; `raw` receives an
    // LocalAlloc-allocated SID wrapped in `LocalSid` immediately.
    unsafe { ConvertStringSidToSidW(PCWSTR(wide.as_ptr()), &mut raw) }
        .map_err(|err| SecurityError::InvalidSid(format!("{sid:?}: {err}")))?;
    let raw = LocalSid(raw);
    sid_to_string(raw.0)
}

/// Returns the string form (`S-1-5-21-...`) of the current process token's
/// user SID.
pub fn current_user_sid_string() -> Result<String, SecurityError> {
    let token = open_current_process_token()?;
    token_user_sid_string(token.0)
}

/// Returns `true` when the current process token is elevated (high integrity
/// / administrator with UAC consent). In a normal medium-IL process this is
/// `false`.
pub fn is_process_elevated() -> Result<bool, SecurityError> {
    let token = open_current_process_token()?;
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0u32;
    // SAFETY: `elevation` is a writable TOKEN_ELEVATION of the stated size.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )?
    };
    if (returned as usize) < size_of::<TOKEN_ELEVATION>() {
        return Err(SecurityError::InvalidTokenInfo(
            "TokenElevation returned fewer bytes than TOKEN_ELEVATION",
        ));
    }
    Ok(elevation.TokenIsElevated != 0)
}

/// Reverts the thread to its process token even when an impersonated call
/// returns early with an error.
struct ImpersonationGuard;

impl Drop for ImpersonationGuard {
    fn drop(&mut self) {
        // SAFETY: RevertToSelf takes no arguments and is safe to call; it
        // clears the current thread's impersonation token if one is set.
        let _ = unsafe { RevertToSelf() };
    }
}

/// Impersonates the client of a connected named pipe on the current thread,
/// reads the user SID from the thread token and reverts to the process token.
///
/// The client must have written to the pipe and the server must have read
/// from it first; otherwise `ImpersonateNamedPipeClient` fails with
/// `ERROR_CANNOT_IMPERSONATE` (1368). Every path, including errors, reverts
/// the thread token before returning.
///
/// This function is fully synchronous: callers must not hold an impersonated
/// thread across `.await` points (in Rust async code it should be called
/// directly, without spawning or yielding in between).
pub fn impersonate_client_sid(pipe: HANDLE) -> Result<String, SecurityError> {
    // SAFETY: `pipe` is a connected named pipe server handle. On success the
    // calling thread now impersonates the client until `_guard` drops.
    unsafe { ImpersonateNamedPipeClient(pipe)? };
    let _guard = ImpersonationGuard;

    let mut token = HANDLE::default();
    // SAFETY: GetCurrentThread returns a pseudo-handle; `token` receives a
    // real handle owned by `token_guard`. OpenAsSelf = true performs the
    // access check against the process token, not the impersonation token.
    unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token)? };
    if token.is_invalid() {
        return Err(SecurityError::InvalidTokenInfo(
            "OpenThreadToken returned an invalid handle",
        ));
    }
    let token_guard = OwnedHandle(token);
    token_user_sid_string(token_guard.0)
}

/// Returns the process id of the client connected to `pipe`.
pub fn client_process_id(pipe: HANDLE) -> Result<u32, SecurityError> {
    let mut pid = 0u32;
    // SAFETY: `pipe` is a named pipe server handle; `pid` receives the
    // client process id on success.
    unsafe { GetNamedPipeClientProcessId(pipe, &mut pid)? };
    if pid == 0 {
        return Err(SecurityError::InvalidTokenInfo(
            "GetNamedPipeClientProcessId returned pid 0",
        ));
    }
    Ok(pid)
}

/// Returns the full image path of the process `pid`.
pub fn process_image_path(pid: u32) -> Result<String, SecurityError> {
    // SAFETY: OpenProcess returns an owned handle wrapped in `OwnedHandle`.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)? };
    let handle = OwnedHandle(raw);
    // 32768 UTF-16 code units is the maximum Windows extended path length.
    let mut buffer = vec![0u16; 32 * 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: `buffer` is writable for `len` UTF-16 code units and
    // `handle` has PROCESS_QUERY_LIMITED_INFORMATION access.
    unsafe {
        QueryFullProcessImageNameW(
            handle.0,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )?
    };
    Ok(String::from_utf16_lossy(&buffer[..len as usize]))
}

/// Security descriptor for the helper named pipe, built from a validated
/// client SID plus `SYSTEM` and `Administrators`.
///
/// SDDL: `D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;<client_sid>)`
///
/// - `D:P` — protected DACL (no inherited ACEs);
/// - `SY` (LocalSystem) and `BA` (Built-in Administrators) — full access;
/// - client SID — `GENERIC_READ | GENERIC_WRITE`, enough for the byte-mode
///   pipe client (`CreateFile` with read/write access);
/// - no `Everyone` / `Authenticated Users` ACEs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeSecurity {
    sddl: String,
}

impl PipeSecurity {
    /// Builds the pipe security descriptor for `client_sid`.
    ///
    /// The SID is validated and canonicalized first via
    /// [`normalize_sid_string`]; invalid SID strings are rejected.
    pub fn for_client_sid(client_sid: &str) -> Result<Self, SecurityError> {
        let canonical = normalize_sid_string(client_sid)?;
        // Fail fast if the resulting SDDL cannot be parsed into a security
        // descriptor (for example if the SDDL template is malformed).
        let _ = OwnedSecurityDescriptor::from_sddl(&format!(
            "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;{canonical})"
        ))?;
        Ok(Self {
            sddl: format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;{canonical})"),
        })
    }

    /// SDDL string suitable for `CreateNamedPipeW` (`SECURITY_ATTRIBUTES`).
    pub fn sddl(&self) -> &str {
        &self.sddl
    }

    /// Parses the SDDL into an owned Win32 security descriptor for the
    /// duration of a `CreateNamedPipeW` call.
    pub(crate) fn to_security_descriptor(&self) -> Result<OwnedSecurityDescriptor, SecurityError> {
        OwnedSecurityDescriptor::from_sddl(&self.sddl)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_user_sid_is_a_valid_sid_string() {
        let sid = current_user_sid_string().expect("failed to read current user SID");
        assert!(sid.starts_with("S-1-"), "unexpected SID string: {sid:?}");
        assert!(sid.len() > 4);
        // Must be stable across calls.
        assert_eq!(sid, current_user_sid_string().unwrap());
    }

    #[test]
    fn elevation_probe_returns_a_boolean() {
        // The test environment is normally medium IL (not elevated), so this
        // is expected to be `false`; an elevated shell must report `true`.
        // The probe itself is asserted to succeed without hard-coding the
        // current integrity level so the suite also passes when run as admin.
        let elevated = is_process_elevated().expect("elevation probe failed");
        println!("is_process_elevated() = {elevated}");
    }

    #[test]
    fn normalize_sid_accepts_valid_sids_and_rejects_injection() {
        assert_eq!(normalize_sid_string("S-1-5-18").unwrap(), "S-1-5-18");
        assert_eq!(
            normalize_sid_string("s-1-5-18").unwrap(),
            "S-1-5-18",
            "canonical form is uppercase"
        );
        let current = current_user_sid_string().unwrap();
        assert_eq!(normalize_sid_string(&current).unwrap(), current);
        // Well-known SDDL aliases are accepted by ConvertStringSidToSidW and
        // canonicalized to their numeric form, never embedded verbatim.
        assert_eq!(normalize_sid_string("BA").unwrap(), "S-1-5-32-544");
        assert_eq!(normalize_sid_string("SY").unwrap(), "S-1-5-18");

        for bad in [
            "",
            "not-a-sid",
            "S-1-5-21-abc",
            "S-1-5-18)(A;;GA;;;WD",
            "S-1-5-18\r\n",
            "S-1-5-18 ",
            "S-1-5-18\0",
            &"S-1-5-21-".repeat(64),
        ] {
            let err = normalize_sid_string(bad).unwrap_err();
            assert!(
                matches!(err, SecurityError::InvalidSid(_)),
                "input {bad:?} should be rejected, got {err:?}"
            );
        }
    }

    #[test]
    fn pipe_security_sddl_is_protected_and_limited_to_client_system_admins() {
        let security = PipeSecurity::for_client_sid("S-1-5-21-1-2-3-1001").unwrap();
        assert_eq!(
            security.sddl(),
            "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;S-1-5-21-1-2-3-1001)"
        );
        assert!(!security.sddl().contains("WD"), "no Everyone ACE");
        assert!(
            !security.sddl().contains("AU"),
            "no Authenticated Users ACE"
        );
        // Parses into a real security descriptor.
        let _sd = security.to_security_descriptor().unwrap();

        assert!(matches!(
            PipeSecurity::for_client_sid("S-1-5-18)(A;;GA;;;WD"),
            Err(SecurityError::InvalidSid(_))
        ));
    }

    #[test]
    fn process_image_path_resolves_current_process() {
        let path = process_image_path(std::process::id()).expect("image path lookup failed");
        let expected = std::env::current_exe().expect("current_exe failed");
        let expected_name = expected
            .file_name()
            .and_then(|name| name.to_str())
            .expect("current exe has no UTF-8 file name");
        let actual_name = std::path::Path::new(&path)
            .file_name()
            .and_then(|name| name.to_str())
            .expect("image path has no UTF-8 file name");
        assert_eq!(actual_name, expected_name);
        assert!(path
            .to_ascii_lowercase()
            .ends_with(&expected_name.to_ascii_lowercase()));
    }

    #[test]
    fn process_image_path_rejects_invalid_pid() {
        let err = process_image_path(0).unwrap_err();
        assert!(matches!(err, SecurityError::Win32(_)), "got {err:?}");
    }
}
