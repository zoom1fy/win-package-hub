//! Windows-only platform helpers for the elevated helper (architecture §7).
//!
//! Modules:
//!
//! - [`pipe`] — named pipe server/client carrying helper-proto frames;
//! - [`job_object`] — RAII Job Object with `KILL_ON_JOB_CLOSE`;
//! - [`elevation`] — `ShellExecuteExW` `runas` launcher and Windows argument
//!   quoting;
//! - [`security`] — current-user SID and elevation probe.
//!
//! The crate intentionally builds only for Windows: the project is
//! Windows-only and the implementations call Win32 APIs directly through the
//! `windows` 0.61 crate (features are listed in `Cargo.toml`).
//!
//! # Security status (T0.4 spike)
//!
//! This is the transport/protocol spike without UAC automation. Named pipes
//! use the default security descriptor of the creating process, client
//! impersonation (`ImpersonateNamedPipeClient`) and peer verification are not
//! implemented yet; both are scheduled for T4.1 and described in
//! `docs/poc-helper.md`.

pub mod elevation;
pub mod job_object;
pub mod pipe;
pub mod security;
