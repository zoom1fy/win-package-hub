//! Small COM helpers shared by the session code.

use crate::error::WingetError;
use windows_collections::IVectorView;
use windows_core::RuntimeType;

/// Converts a `windows_core::Error` into [`WingetError::Com`].
pub(crate) fn com_error(operation: &'static str, err: windows_core::Error) -> WingetError {
    WingetError::Com {
        operation,
        code: err.code().0,
        message: err.message(),
    }
}

/// Unwraps a COM call result, mapping failures to [`WingetError::Com`].
pub(crate) fn check<T>(
    operation: &'static str,
    result: windows_core::Result<T>,
) -> Result<T, WingetError> {
    result.map_err(|err| com_error(operation, err))
}

/// Like [`check`], but treats a null result (`S_OK` with a null pointer, which windows-rs
/// reports as an error with a zero `HRESULT`) as `None`.
///
/// `CatalogPackage::InstalledVersion` and `CatalogPackage::DefaultInstallVersion` return
/// null when the value is not applicable.
pub(crate) fn nullable<T>(
    operation: &'static str,
    result: windows_core::Result<T>,
) -> Result<Option<T>, WingetError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.code().is_ok() => Ok(None),
        Err(err) => Err(com_error(operation, err)),
    }
}

/// Copies a WinRT `IVectorView<T>` by index.
///
/// Index access is used instead of `IntoIterator` because `IntoIterator` calls
/// `IIterable<T>::First`, which requires an extra `QueryInterface` for the parameterized
/// `IIterable<T>` interface. On the tested winget version that `QueryInterface` fails with
/// `E_NOINTERFACE` (0x80004002) and `windows-collections` panics on it, while `Size`/`GetAt`
/// on the returned `IVectorView<T>` work.
pub(crate) fn vector_items<T: RuntimeType + Clone + 'static>(
    vector: &IVectorView<T>,
    operation: &'static str,
) -> Result<Vec<T>, WingetError> {
    let size_operation = match operation {
        "SourceAgreements" => "SourceAgreements.Size",
        "Matches" => "FindPackagesResult.Matches.Size",
        _ => "IVectorView.Size",
    };
    let count = check(size_operation, vector.Size())?;
    let mut items = Vec::with_capacity(count as usize);
    for index in 0..count {
        let item_operation = match operation {
            "SourceAgreements" => "SourceAgreements.GetAt",
            "Matches" => "FindPackagesResult.Matches.GetAt",
            _ => "IVectorView.GetAt",
        };
        items.push(check(item_operation, vector.GetAt(index))?);
    }
    Ok(items)
}

/// Removes empty strings so optional DTO fields are not filled with `""`.
pub(crate) fn non_empty(value: String) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

/// Name of a `ConnectResultStatus` value.
pub(crate) fn connect_status_name(status: i32) -> &'static str {
    match status {
        0 => "Ok",
        1 => "CatalogError",
        2 => "SourceAgreementsNotAccepted",
        _ => "Unknown",
    }
}

/// Name of a `FindPackagesResultStatus` value.
pub(crate) fn find_status_name(status: i32) -> &'static str {
    match status {
        0 => "Ok",
        1 => "BlockedByPolicy",
        2 => "CatalogError",
        3 => "InternalError",
        4 => "InvalidOptions",
        5 => "AuthenticationError",
        6 => "AccessDenied",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_status_names_cover_generated_enum() {
        assert_eq!(connect_status_name(0), "Ok");
        assert_eq!(connect_status_name(1), "CatalogError");
        assert_eq!(connect_status_name(2), "SourceAgreementsNotAccepted");
        assert_eq!(connect_status_name(42), "Unknown");
    }

    #[test]
    fn find_status_names_cover_generated_enum() {
        assert_eq!(find_status_name(0), "Ok");
        assert_eq!(find_status_name(1), "BlockedByPolicy");
        assert_eq!(find_status_name(2), "CatalogError");
        assert_eq!(find_status_name(3), "InternalError");
        assert_eq!(find_status_name(4), "InvalidOptions");
        assert_eq!(find_status_name(5), "AuthenticationError");
        assert_eq!(find_status_name(6), "AccessDenied");
        assert_eq!(find_status_name(99), "Unknown");
    }

    #[test]
    fn non_empty_filters_only_empty_strings() {
        assert_eq!(non_empty(String::new()), None);
        assert_eq!(non_empty("1.0".to_owned()), Some("1.0".to_owned()));
        assert_eq!(non_empty(" ".to_owned()), Some(" ".to_owned()));
    }
}
