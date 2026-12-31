//! Minimal token inspection helpers: current-user SID string and elevation
//! probe.
//!
//! These are the building blocks for the T4.1 pipe authorization
//! (`ImpersonateNamedPipeClient` → `OpenThreadToken` → compare the client's
//! user SID with the expected interactive user and check its elevation).
//! Impersonation itself is intentionally not implemented in the T0.4 spike;
//! see `docs/poc-helper.md`.

use std::mem::size_of;

use windows::core::{Error as WinError, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TokenUser, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Errors returned by [`current_user_sid_string`] and
/// [`is_process_elevated`].
#[derive(Debug, thiserror::Error)]
pub enum SecurityError {
    /// A Win32 security API call failed.
    #[error("Win32 security call failed: {0}")]
    Win32(#[from] WinError),
    /// A token information buffer did not have the expected layout.
    #[error("unexpected token information layout: {0}")]
    InvalidTokenInfo(&'static str),
    /// The SID could not be converted to a string.
    #[error("failed to convert SID to string: {0}")]
    InvalidSidString(String),
}

/// Owned token handle closed on drop.
struct OwnedToken(HANDLE);

impl Drop for OwnedToken {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a token handle owned by this guard.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open_current_process_token() -> Result<OwnedToken, SecurityError> {
    let mut token = HANDLE::default();
    // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing;
    // `token` receives a real handle that is immediately wrapped in a guard.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)? };
    if token.is_invalid() {
        return Err(SecurityError::InvalidTokenInfo(
            "OpenProcessToken returned an invalid handle",
        ));
    }
    Ok(OwnedToken(token))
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

/// Returns the string form (`S-1-5-21-...`) of the current process token's
/// user SID.
pub fn current_user_sid_string() -> Result<String, SecurityError> {
    let token = open_current_process_token()?;

    // First call queries the required buffer size. It is expected to fail
    // with ERROR_INSUFFICIENT_BUFFER and report the size in `needed`.
    let mut needed = 0u32;
    // SAFETY: null buffer with length 0 is the documented size query.
    let first = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut needed) };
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
            token.0,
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

    let mut sid_string = PWSTR::null();
    // SAFETY: `sid` is a valid SID inside `buffer`; `sid_string` receives a
    // LocalAlloc-allocated UTF-16 string owned by `block`.
    unsafe { ConvertSidToStringSidW(sid, &mut sid_string)? };
    let block = LocalBlock(sid_string);
    if block.0.is_null() {
        return Err(SecurityError::InvalidSidString(
            "ConvertSidToStringSidW returned a null pointer".to_owned(),
        ));
    }
    // SAFETY: `block.0` is a NUL-terminated UTF-16 string.
    let text = unsafe { block.0.to_string() }
        .map_err(|err| SecurityError::InvalidSidString(err.to_string()))?;
    Ok(text)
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
}
