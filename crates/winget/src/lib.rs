//! Read and mutation access to Windows Package Manager (winget) through its COM API.
//!
//! `wingui-winget` wraps the out-of-proc `Microsoft.Management.Deployment` COM server
//! without parsing localized CLI output. The COM bindings in `src/com/bindings.rs` are
//! generated from a pinned WinMD (`Microsoft.WindowsPackageManager.ComInterop` 1.29.380)
//! by `scripts/gen-winget-bindings.ps1`.
//!
//! Reads (`version`, `list_sources`, `search`, `search_with_options`, `details`,
//! `installed`, `upgrades`) run on a dedicated read-only COM worker thread. Mutations
//! (`install`, `uninstall`, `upgrade`) run on a separate COM worker thread created
//! lazily, with progress delivered through [`MutationContext`] and cancellation through
//! [`CancelToken`]. This keeps reads responsive while a mutation is in flight.
//!
//! [`WingetProvider`] implements the `wingui_core::PackageProvider` contract (currently
//! the read side: `status`, `search`, `details`, `installed`, `upgrades`, plus the
//! inherent `list_sources`; mutations return `Unsupported` until T3.1).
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
mod mapper;
mod mutation;
mod provider;

pub use client::WingetClient;
pub use dto::{
    InstalledHit, ListResult, PackageDetailsHit, PackageHit, SearchOptions, SourceAgreement,
    SourceInfo, SourceOrigin, UpgradeHit,
};
pub use error::WingetError;
pub use mutation::{
    CancelToken, MutationContext, MutationMode, MutationOptions, MutationOutcome, MutationPhase,
    MutationProgress, MutationScope, MutationStatus, UninstallOptions,
};
pub use provider::WingetProvider;
