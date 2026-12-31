//! Validation helpers for identifiers, versions and requests.
//!
//! All public `validate()` methods on domain types return
//! [`ProviderError::InvalidRequest`] on failure.

use crate::error::ProviderError;

/// Maximum length (in Unicode scalar values) of package and provider identifiers.
pub const MAX_ID_LEN: usize = 256;
/// Maximum length of a source identifier.
pub const MAX_SOURCE_LEN: usize = 256;
/// Maximum length of a requested version string.
pub const MAX_VERSION_LEN: usize = 128;
/// Maximum length of an install location path.
pub const MAX_INSTALL_LOCATION_LEN: usize = 1024;
/// Maximum length of a search query text.
pub const MAX_SEARCH_TEXT_LEN: usize = 200;
/// Minimum number of search hits a query may request.
pub const MIN_SEARCH_LIMIT: u32 = 1;
/// Maximum number of search hits a query may request.
pub const MAX_SEARCH_LIMIT: u32 = 500;
/// Default number of search hits requested by [`crate::SearchQuery::new`].
pub const DEFAULT_SEARCH_LIMIT: u32 = 50;

pub(crate) fn invalid(message: impl Into<String>) -> ProviderError {
    ProviderError::InvalidRequest(message.into())
}

fn char_len(value: &str) -> usize {
    value.chars().count()
}

fn first_control_char(value: &str) -> Option<char> {
    value.chars().find(|c| c.is_control())
}

fn is_provider_id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+')
}

fn is_source_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
}

/// Provider identifiers are runtime-chosen names: strict ASCII allowlist.
pub(crate) fn validate_provider_id(field: &str, value: &str) -> Result<(), ProviderError> {
    if value.is_empty() {
        return Err(invalid(format!("{field} must not be empty")));
    }
    if char_len(value) > MAX_ID_LEN {
        return Err(invalid(format!(
            "{field} must be at most {MAX_ID_LEN} characters long"
        )));
    }
    if let Some(bad) = value.chars().find(|c| !is_provider_id_char(*c)) {
        return Err(invalid(format!(
            "{field} contains invalid character {bad:?}: only ASCII letters, digits and '.', '_', '-', '+' are allowed"
        )));
    }
    Ok(())
}

/// Package identifiers are opaque provider strings.
///
/// winget mixes catalog ids (`Publisher.Package`) with the ARP/MSIX ids of installed
/// packages (`ARP\Machine\X64\App Name_is1`, `ARP\Machine\X64\{GUID}`, `MSIX\...`), which may
/// contain inner spaces, backslashes, braces and non-ASCII letters. An id is never a path and
/// is never interpreted by a shell: it is handed verbatim to COM calls or as a single element
/// of a CLI argument vector, so any printable Unicode scalar value is accepted.
///
/// Rejected: empty ids, leading/trailing whitespace, control characters (C0/C1, including
/// NUL, TAB, CR, LF and DEL) and ids longer than [`MAX_ID_LEN`] characters.
pub(crate) fn validate_package_id(field: &str, value: &str) -> Result<(), ProviderError> {
    if value.is_empty() {
        return Err(invalid(format!("{field} must not be empty")));
    }
    if value.trim() != value {
        return Err(invalid(format!(
            "{field} must not have leading or trailing whitespace"
        )));
    }
    if char_len(value) > MAX_ID_LEN {
        return Err(invalid(format!(
            "{field} must be at most {MAX_ID_LEN} characters long"
        )));
    }
    if let Some(bad) = first_control_char(value) {
        return Err(invalid(format!(
            "{field} contains control character U+{:04X}",
            bad as u32
        )));
    }
    Ok(())
}

pub(crate) fn validate_source(field: &str, value: &str) -> Result<(), ProviderError> {
    if value.is_empty() {
        return Err(invalid(format!("{field} must not be empty")));
    }
    if char_len(value) > MAX_SOURCE_LEN {
        return Err(invalid(format!(
            "{field} must be at most {MAX_SOURCE_LEN} characters long"
        )));
    }
    if let Some(bad) = value.chars().find(|c| !is_source_char(*c)) {
        return Err(invalid(format!(
            "{field} contains invalid character {bad:?}: only ASCII letters, digits and '.', '_', '-' are allowed"
        )));
    }
    Ok(())
}

pub(crate) fn validate_version(field: &str, value: &str) -> Result<(), ProviderError> {
    if value.is_empty() {
        return Err(invalid(format!("{field} must not be empty")));
    }
    if value.trim() != value {
        return Err(invalid(format!(
            "{field} must not have leading or trailing whitespace"
        )));
    }
    if char_len(value) > MAX_VERSION_LEN {
        return Err(invalid(format!(
            "{field} must be at most {MAX_VERSION_LEN} characters long"
        )));
    }
    if let Some(bad) = first_control_char(value) {
        return Err(invalid(format!(
            "{field} contains control character U+{:04X}",
            bad as u32
        )));
    }
    Ok(())
}

pub(crate) fn validate_install_location(field: &str, value: &str) -> Result<(), ProviderError> {
    if value.is_empty() {
        return Err(invalid(format!("{field} must not be empty")));
    }
    if value.trim() != value {
        return Err(invalid(format!(
            "{field} must not have leading or trailing whitespace"
        )));
    }
    if char_len(value) > MAX_INSTALL_LOCATION_LEN {
        return Err(invalid(format!(
            "{field} must be at most {MAX_INSTALL_LOCATION_LEN} characters long"
        )));
    }
    if let Some(bad) = first_control_char(value) {
        return Err(invalid(format!(
            "{field} contains control character U+{:04X}",
            bad as u32
        )));
    }
    if !is_absolute_windows_path(value) {
        return Err(invalid(format!(
            "{field} must be an absolute Windows path (for example C:\\Apps\\Tool or \\\\server\\share\\Tool)"
        )));
    }
    if value.split(['\\', '/']).any(|part| part == "..") {
        return Err(invalid(format!(
            "{field} must not contain '..' path segments"
        )));
    }
    Ok(())
}

/// Accepts drive-absolute paths (`C:\...`, `C:/...`), UNC paths with a share
/// (`\\server\share...`) and verbatim paths (`\\?\C:\...`). Device paths (`\\.\...`) are
/// rejected.
fn is_absolute_windows_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    let drive_absolute = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    if drive_absolute {
        return true;
    }
    if value.starts_with(r"\\?\") {
        return bytes.len() > 4;
    }
    if value.starts_with(r"\\") && !value.starts_with(r"\\.\") {
        let mut parts = value[2..]
            .split(['\\', '/'])
            .filter(|part| !part.is_empty());
        return parts.next().is_some() && parts.next().is_some();
    }
    false
}

pub(crate) fn validate_search_text(field: &str, value: &str) -> Result<(), ProviderError> {
    if value.trim().is_empty() {
        return Err(invalid(format!("{field} must not be empty")));
    }
    if char_len(value) > MAX_SEARCH_TEXT_LEN {
        return Err(invalid(format!(
            "{field} must be at most {MAX_SEARCH_TEXT_LEN} characters long"
        )));
    }
    if let Some(bad) = first_control_char(value) {
        return Err(invalid(format!(
            "{field} contains control character U+{:04X}",
            bad as u32
        )));
    }
    Ok(())
}
