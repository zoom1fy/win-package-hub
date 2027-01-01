//! Build script: Tauri context plus copying the pinned `Microsoft.Management.Deployment.winmd`
//! next to `win-package-hub.exe`.
//!
//! COM uses the WinMD for Metadata-Based Marshaling of the out-of-proc winget interfaces;
//! without it next to the executable, typed activation fails with `0x80073D54`
//! (`winmd_missing`). The installer (T6.1) must ship the same WinMD next to `win-package-hub.exe` and
//! next to `win-package-hub-helper.exe`.

use std::env;
use std::fs;
use std::path::PathBuf;

const WINMD_FILE_NAME: &str = "Microsoft.Management.Deployment.winmd";
const WINMD_REL: &str = "crates/winget/third_party/microsoft.windowspackagemanager.cominterop.1.29.380/Microsoft.Management.Deployment.winmd";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tauri_build::build();
    copy_winmd_next_to_exe()
}

fn copy_winmd_next_to_exe() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or("CARGO_MANIFEST_DIR is not set")?);
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?);
    let profile = env::var("PROFILE").map_err(|_| "PROFILE is not set")?;
    // OUT_DIR layout differs between Cargo versions:
    //   <target>/<profile>/build/<package>/<hash>/out
    //   <target>/<profile>/build/<package>-<hash>/out
    // The profile directory is the ancestor named after PROFILE ("debug"/"release"/...).
    let profile_dir = out_dir
        .ancestors()
        .find(|path| path.file_name().and_then(|name| name.to_str()) == Some(profile.as_str()))
        .ok_or("cannot locate target profile directory from OUT_DIR")?;
    // `apps/desktop/src-tauri` -> workspace root.
    let workspace_root = manifest_dir
        .ancestors()
        .nth(3)
        .ok_or("cannot resolve workspace root from CARGO_MANIFEST_DIR")?;
    let source = workspace_root.join(WINMD_REL);
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rerun-if-changed=build.rs");

    let destination = profile_dir.join(WINMD_FILE_NAME);
    let source_bytes = fs::read(&source)?;
    let up_to_date = fs::read(&destination)
        .map(|existing| existing == source_bytes)
        .unwrap_or(false);
    if !up_to_date {
        fs::copy(&source, &destination)?;
    }
    Ok(())
}
