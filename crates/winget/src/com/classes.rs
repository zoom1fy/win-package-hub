//! Out-of-proc COM class activation for `Microsoft.Management.Deployment`.
//!
//! `PackageManager` and the option/filter classes are out-of-proc COM servers hosted by
//! `WindowsPackageManagerServer.exe` from the Desktop App Installer package. They are not
//! registered for normal WinRT activation (`RoGetActivationFactory`), so every class is
//! created with `CoCreateInstance(CLSID, CLSCTX_LOCAL_SERVER, typed default IID)`.
//!
//! Two deployment requirements follow from that:
//! * the calling thread must be initialized as MTA (`CoInitializeEx(nullptr, COINIT_MULTITHREADED)`);
//! * `Microsoft.Management.Deployment.winmd` must be deployed next to the executable so that
//!   COM's Metadata-Based Marshaling can marshal the winget interfaces across processes.

use crate::error::WingetError;
use windows_core::{Interface, GUID};

/// `CLSCTX_LOCAL_SERVER`: out-of-proc activation only.
pub(crate) const CLSCTX_LOCAL_SERVER: u32 = 0x4;

// Production CLSIDs from the Desktop App Installer AppxManifest.xml (`com:ExeServer`
// "Windows Package Manager Server"). Also listed in winget-cli
// `src/Microsoft.Management.Deployment.OutOfProc/Factory.cpp`.
//
// Default interface IIDs requested by `activate` (from the generated bindings):
// * PackageManager                         -> IPackageManager
//      B375E3B9-F2E0-5C93-87A7-B67497F7E593
// * FindPackagesOptions                    -> IFindPackagesOptions
//      A5270EDD-7DA7-57A3-BACE-F2593553561F
// * PackageMatchFilter                     -> IPackageMatchFilter
//      D981ECA3-4DE5-5AD7-967A-698C7D60FC3B
// * CreateCompositePackageCatalogOptions   -> ICreateCompositePackageCatalogOptions
//      21ABAA76-089D-51C5-A745-C85EEFE70116

/// `Microsoft.Management.Deployment.PackageManager`
pub(crate) const CLSID_PACKAGE_MANAGER: GUID =
    GUID::from_u128(0xc53a_4f16_787e_42a4_b304_29ef_fb4b_f597);

/// `Microsoft.Management.Deployment.FindPackagesOptions`
pub(crate) const CLSID_FIND_PACKAGES_OPTIONS: GUID =
    GUID::from_u128(0x572d_ed96_9c60_4526_8f92_ee7d_91d3_8c1a);

/// `Microsoft.Management.Deployment.PackageMatchFilter`
pub(crate) const CLSID_PACKAGE_MATCH_FILTER: GUID =
    GUID::from_u128(0xd02c_9daf_99dc_429c_b503_4e50_4e4a_b000);

/// `Microsoft.Management.Deployment.CreateCompositePackageCatalogOptions`
pub(crate) const CLSID_CREATE_COMPOSITE_PACKAGE_CATALOG_OPTIONS: GUID =
    GUID::from_u128(0x5265_34b8_7e46_47c8_8416_b168_5c32_7d37);

/// `Microsoft.Management.Deployment.InstallOptions`
/// (`1095F097-EB96-453B-B4E6-1613637F3B14`, prod CLSID from winget-cli `Factory.cpp`).
pub(crate) const CLSID_INSTALL_OPTIONS: GUID =
    GUID::from_u128(0x1095_f097_eb96_453b_b4e6_1613_637f_3b14);

/// `Microsoft.Management.Deployment.UninstallOptions`
/// (`E1D9A11E-9F85-4D87-9C17-2B93143ADB8D`, prod CLSID from winget-cli `Factory.cpp`).
pub(crate) const CLSID_UNINSTALL_OPTIONS: GUID =
    GUID::from_u128(0xe1d9_a11e_9f85_4d87_9c17_2b93_143a_db8d);

/// Activates an out-of-proc class through its CLSID and returns its default interface.
pub(crate) fn activate<T: Interface>(
    clsid: &GUID,
    operation: &'static str,
) -> Result<T, WingetError> {
    let mut raw = core::ptr::null_mut();
    let hr = unsafe {
        windows_core::imp::CoCreateInstance(
            clsid,
            core::ptr::null_mut(),
            CLSCTX_LOCAL_SERVER,
            &T::IID,
            &mut raw,
        )
    };
    hr.ok()
        .map_err(|err| super::util::com_error(operation, err))?;
    if raw.is_null() {
        return Err(WingetError::WorkerUnavailable(format!(
            "{operation} returned a null interface pointer"
        )));
    }
    // SAFETY: `CoCreateInstance` returned an owned interface pointer for `T::IID`.
    unsafe { windows_core::imp::from_abi(raw) }
        .map_err(|err| super::util::com_error(operation, err))
}
