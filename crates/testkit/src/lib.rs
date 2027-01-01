//! Test support for `win-package-hub`: an in-memory fake [`wingui_core::PackageProvider`] with
//! scripted behaviours and small async test helpers.
//!
//! The crate depends only on `wingui-core` (no runtime, Tauri, COM or Windows API), so it
//! can be used as a dev-dependency of the runtime, the winget provider, the helper crates
//! and the desktop backend alike.
//!
//! ```
//! use std::sync::Arc;
//! use wingui_core::PackageProvider;
//! use wingui_testkit::FakeProvider;
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() {
//! let fake = Arc::new(FakeProvider::demo());
//! assert!(fake.status().await.is_ready());
//! assert!(!fake.upgrades().await.unwrap().is_empty());
//! # }
//! ```

#![warn(missing_docs)]

mod fake;
mod util;

pub use fake::{FakeCall, FakePackage, FakeProvider, FakeStep};
pub use util::{
    collect_broadcast, tempdir, wait_for_broadcast, wait_until, DEFAULT_WAIT_TIMEOUT,
    WAIT_POLL_INTERVAL,
};

pub use tempfile::TempDir;
