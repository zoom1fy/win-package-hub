//! Shared helpers for the live winget tests.

use std::fs;
use std::path::PathBuf;

const WINMD_NAME: &str = "Microsoft.Management.Deployment.winmd";
const WINMD_REL: &str =
    "third_party/microsoft.windowspackagemanager.cominterop.1.29.380/Microsoft.Management.Deployment.winmd";

/// COM needs the WinMD next to the executable for Metadata-Based Marshaling.
pub fn ensure_winmd_next_to_test_exe() -> Result<(), Box<dyn std::error::Error>> {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(WINMD_REL);
    let exe = std::env::current_exe()?;
    let exe_dir = exe
        .parent()
        .ok_or("test executable has no parent directory")?;
    let destination = exe_dir.join(WINMD_NAME);
    let source_bytes = fs::read(&source)?;
    let up_to_date = fs::read(&destination)
        .map(|existing| existing == source_bytes)
        .unwrap_or(false);
    if !up_to_date {
        fs::copy(&source, &destination)?;
    }
    Ok(())
}
