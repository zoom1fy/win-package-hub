//! Build script of `win-package-hub-helper.exe`.
//!
//! 1. Embeds `helper.manifest` (requireAdministrator, dpiAware) into
//!    `win-package-hub-helper.exe`. `embed_resource::compile` links the compiled
//!    resource only into binary targets (`cargo:rustc-link-arg-bins`), so
//!    library and integration-test binaries stay executable without elevation.
//!    `compile` also finds `rc.exe` from the Windows SDK on its own.
//! 2. Copies `Microsoft.Management.Deployment.winmd` (pinned
//!    `Microsoft.WindowsPackageManager.ComInterop` 1.29.380) next to
//!    `win-package-hub-helper.exe` in `target/<profile>/`. `WingetProvider` needs the
//!    WinMD in the executable directory for Metadata-Based Marshaling of the
//!    out-of-proc winget COM interfaces; without it COM activation fails with
//!    `0x80073D54` (`winmd_missing`).
//!
//! The T6.1 installer must ship the same WinMD next to `win-package-hub-helper.exe`
//! (and next to `win-package-hub.exe`, which also uses `WingetProvider`).

use std::env;
use std::fs;
use std::path::PathBuf;

/// Path of the pinned WinMD relative to `apps/elevated-helper`.
const WINMD_RELATIVE: &str = "../../crates/winget/third_party/microsoft.windowspackagemanager.cominterop.1.29.380/Microsoft.Management.Deployment.winmd";
/// File name expected by COM activation in the executable directory.
const WINMD_FILE_NAME: &str = "Microsoft.Management.Deployment.winmd";

fn main() {
    println!("cargo:rerun-if-changed=helper.rc");
    println!("cargo:rerun-if-changed=helper.manifest");
    println!("cargo:rerun-if-changed=../desktop/src-tauri/icons/icon.ico");
    if let Err(err) = embed_resource::compile("helper.rc", embed_resource::NONE).manifest_required()
    {
        panic!("failed to embed helper.manifest into win-package-hub-helper.exe: {err}");
    }

    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by Cargo"));
    let source = manifest_dir.join(WINMD_RELATIVE);
    println!("cargo:rerun-if-changed={}", source.display());

    // OUT_DIR lives under <target>/<profile>/build/... (the exact nesting
    // depends on Cargo's build-dir layout), so walk up until the ancestor
    // named after the active profile that contains the `build` directory.
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    let profile = env::var("PROFILE").expect("PROFILE is set by Cargo");
    let profile_dir = out_dir
        .ancestors()
        .find(|dir| {
            dir.file_name().and_then(|name| name.to_str()) == Some(profile.as_str())
                && dir.join("build").is_dir()
        })
        .or_else(|| {
            out_dir.ancestors().find(|dir| {
                dir.file_name().and_then(|name| name.to_str()) == Some(profile.as_str())
            })
        })
        .unwrap_or_else(|| panic!("unexpected OUT_DIR layout: {}", out_dir.display()))
        .to_path_buf();
    let destination = profile_dir.join(WINMD_FILE_NAME);

    fs::copy(&source, &destination).unwrap_or_else(|err| {
        panic!(
            "failed to copy WinMD {} to {}: {err}",
            source.display(),
            destination.display()
        )
    });
}
