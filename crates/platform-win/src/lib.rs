//! Windows-only platform helpers for the elevated helper (architecture §7).
//!
//! Modules:
//!
//! - [`pipe`] — named pipe server/client carrying helper-proto frames;
//! - [`job_object`] — RAII Job Object with `KILL_ON_JOB_CLOSE`;
//! - [`elevation`] — `ShellExecuteExW` `runas` launcher and Windows argument
//!   quoting;
//! - [`security`] — current-user SID, elevation probe, pipe DACL builder,
//!   client impersonation (`ImpersonateNamedPipeClient` + `RevertToSelf`),
//!   client PID and process image path lookup.
//!
//! The crate intentionally builds only for Windows: the project is
//! Windows-only and the implementations call Win32 APIs directly through the
//! `windows` 0.61 crate (features are listed in `Cargo.toml`).
//!
//! # Security status (T4.1)
//!
//! `PipeServer::bind_for_sid` creates every pipe instance with an explicit
//! DACL (client SID + `SYSTEM` + `Administrators`), and
//! `PipeConnection::client_sid` / `client_process_id` let the helper verify
//! the peer after the first read. Authenticode signature verification of the
//! client executable is not implemented yet (T4.4/T6.1); see
//! `docs/poc-helper.md`.

pub mod elevation;
pub mod job_object;
pub mod pipe;
pub mod security;
