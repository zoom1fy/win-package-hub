//! Read-only access to Windows Package Manager (winget) through its COM API.
//!
//! `wingui-winget` wraps the out-of-proc `Microsoft.Management.Deployment` COM server
//! without parsing localized CLI output. The COM bindings in `src/com/bindings.rs` are
//! generated from a pinned WinMD (`Microsoft.WindowsPackageManager.ComInterop` 1.29.380)
//! by `scripts/gen-winget-bindings.ps1`.
//!
//! # Runtime requirements
//!
//! * Desktop App Installer (winget) must be installed.
//! * `Microsoft.Management.Deployment.winmd` must be deployed next to the executable: COM
//!   uses it for Metadata-Based Marshaling of the out-of-proc winget interfaces. Without
//!   the file, typed activation fails with `0x80073D54` ("no proxy server registration
//!   found for IID ...").
//!
//! # Example
//!
//! ```no_run
//! let client = wingui_winget::WingetClient::new()?;
//! println!("winget {}", client.version()?);
//! for source in client.list_sources()? {
//!     println!("{} -> {}", source.name, source.argument);
//! }
//! let result = client.search("git", 10)?;
//! println!("{} hits, limit exceeded: {}", result.items.len(), result.limit_exceeded);
//! # Ok::<(), wingui_winget::WingetError>(())
//! ```

mod client;
mod com;
mod dto;
mod error;

pub use client::WingetClient;
pub use dto::{
    InstalledHit, ListResult, PackageHit, SourceAgreement, SourceInfo, SourceOrigin, UpgradeHit,
};
pub use error::WingetError;
