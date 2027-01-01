//! Named pipe transport for the helper protocol, built on
//! `tokio::net::windows::named_pipe`.
//!
//! # Names
//!
//! Win32 (and therefore Tokio) expects the full pipe path
//! `\\.\pipe\<name>`. [`resolve_pipe_path`] accepts either a short name
//! (`win-package-hub-helper`) or an already prefixed path and returns the full path.
//! [`PipeServer::bind`] and [`PipeClient::connect`] accept both forms.
//!
//! # Sequential connections
//!
//! [`PipeServer`] follows the idiomatic Tokio pattern: it keeps one pending
//! pipe instance listening at all times. After [`PipeServer::accept`] returns
//! a connected [`PipeConnection`], the next listening instance has already
//! been created, so a client reconnecting while the previous connection is
//! still being served (or just closed) does not observe
//! `ERROR_FILE_NOT_FOUND`.
//!
//! # Security (T4.1)
//!
//! [`PipeServer::bind_for_sid`] / [`PipeServer::bind_with_security`] create
//! every pipe instance with an explicit `SECURITY_ATTRIBUTES` whose DACL is
//! built by [`PipeSecurity`]: the client user SID gets
//! `GENERIC_READ | GENERIC_WRITE`, `SYSTEM` and `Administrators` get full
//! access, and no `Everyone`/`Authenticated Users` ACE is present. The SID is
//! validated with `ConvertStringSidToSidW` before it is embedded into SDDL.
//! [`PipeServer::bind`] keeps the default process DACL for transport tests.
//!
//! After a client connects and sends its first frame, the server can inspect
//! the peer via [`PipeConnection::client_sid`]
//! (`ImpersonateNamedPipeClient` + `OpenThreadToken` + `RevertToSelf`) and
//! [`PipeConnection::client_process_id`]. Authenticode signature verification
//! of the client image is not implemented yet (T4.4/T6.1).
//!
//! # Half-duplex split
//!
//! [`PipeConnection::into_split`] and [`PipeClient::into_split`] split an
//! endpoint into independent read and write halves so a reader task can await
//! incoming frames while a writer task sends outgoing frames concurrently.

use std::io;
use std::mem::size_of;
use std::os::windows::io::AsRawHandle;
use std::time::Duration;

use helper_proto::{
    read_frame_with_limit, write_frame_with_limit, FrameError, MAX_FRAME_LEN, PIPE_NAME_PREFIX,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::{ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, PipeMode, ServerOptions,
};
use tokio::time::{sleep, timeout, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::SECURITY_ATTRIBUTES;

use crate::security::{client_process_id, impersonate_client_sid, PipeSecurity, SecurityError};

/// How long [`PipeClient::connect`] waits between attempts while the pipe is
/// missing or all instances are busy.
const CONNECT_RETRY_INTERVAL: Duration = Duration::from_millis(25);
/// `ERROR_PIPE_BUSY`: every server instance is currently serving a client.
const ERROR_PIPE_BUSY: i32 = 231;
/// Upper bound for the `<name>` part of `\\.\pipe\<name>`.
const MAX_PIPE_NAME_LEN: usize = 200;

/// Resolves a short pipe name or a full pipe path into the full
/// `\\.\pipe\<name>` path expected by Tokio's named pipe API.
///
/// The `<name>` part must be non-empty, at most 200 characters long and must
/// not contain control characters or path separators.
pub fn resolve_pipe_path(pipe_name: &str) -> io::Result<String> {
    let name = pipe_name
        .strip_prefix(PIPE_NAME_PREFIX)
        .unwrap_or(pipe_name);
    if name.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "pipe name must not be empty",
        ));
    }
    if name.len() > MAX_PIPE_NAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("pipe name is longer than {MAX_PIPE_NAME_LEN} characters"),
        ));
    }
    if name
        .chars()
        .any(|c| c.is_control() || c == '\\' || c == '/')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "pipe name must not contain control characters or path separators",
        ));
    }
    Ok(format!("{PIPE_NAME_PREFIX}{name}"))
}

/// Creates one listening instance of the named pipe.
///
/// With `security = None` the process default DACL is used; with
/// `security = Some(...)` the pipe is created through
/// `ServerOptions::create_with_security_attributes_raw` with a
/// `SECURITY_ATTRIBUTES` pointing at a freshly parsed self-relative security
/// descriptor (`bInheritHandle = false`). The descriptor is freed right after
/// `CreateNamedPipeW` returns; the kernel copies it into the pipe object.
fn create_instance(
    path: &str,
    first_instance: bool,
    security: Option<&PipeSecurity>,
) -> io::Result<NamedPipeServer> {
    let mut options = ServerOptions::new();
    options
        .pipe_mode(PipeMode::Byte)
        .reject_remote_clients(true)
        .first_pipe_instance(first_instance);
    match security {
        None => options.create(path),
        Some(security) => {
            let descriptor = security
                .to_security_descriptor()
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err.to_string()))?;
            let mut attrs = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.as_ptr(),
                bInheritHandle: windows::core::BOOL(0),
            };
            // SAFETY: `attrs` is a valid SECURITY_ATTRIBUTES whose
            // security descriptor stays alive until the call returns.
            unsafe {
                options.create_with_security_attributes_raw(
                    path,
                    (&mut attrs as *mut SECURITY_ATTRIBUTES).cast(),
                )
            }
        }
    }
}

/// Server end of the helper named pipe.
///
/// Only one `PipeServer` can own a given pipe name at a time
/// (`FILE_FLAG_FIRST_PIPE_INSTANCE` on the first instance).
#[derive(Debug)]
pub struct PipeServer {
    path: String,
    pending: NamedPipeServer,
    max_frame_len: u32,
    security: Option<PipeSecurity>,
}

impl PipeServer {
    /// Binds the first instance of `pipe_name` with the default frame limit
    /// [`helper_proto::MAX_FRAME_LEN`] and the default process DACL.
    ///
    /// Intended for transport tests and non-elevated tooling; the helper
    /// itself uses [`PipeServer::bind_for_sid`].
    ///
    /// Must be called from within a Tokio runtime with I/O enabled.
    pub fn bind(pipe_name: &str) -> io::Result<Self> {
        Self::bind_with_limit(pipe_name, MAX_FRAME_LEN)
    }

    /// Like [`PipeServer::bind`], with a custom maximum frame body length.
    pub fn bind_with_limit(pipe_name: &str, max_frame_len: u32) -> io::Result<Self> {
        let path = resolve_pipe_path(pipe_name)?;
        let pending = create_instance(&path, true, None)?;
        Ok(Self {
            path,
            pending,
            max_frame_len,
            security: None,
        })
    }

    /// Binds the first instance of `pipe_name` with a DACL restricted to
    /// `client_sid` (generic read/write), `SYSTEM` and `Administrators`.
    ///
    /// The SID is validated and canonicalized first; an invalid SID string
    /// fails with [`io::ErrorKind::InvalidInput`].
    pub fn bind_for_sid(pipe_name: &str, client_sid: &str) -> io::Result<Self> {
        Self::bind_for_sid_with_limit(pipe_name, client_sid, MAX_FRAME_LEN)
    }

    /// Like [`PipeServer::bind_for_sid`], with a custom maximum frame body
    /// length.
    pub fn bind_for_sid_with_limit(
        pipe_name: &str,
        client_sid: &str,
        max_frame_len: u32,
    ) -> io::Result<Self> {
        let security = PipeSecurity::for_client_sid(client_sid)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err.to_string()))?;
        Self::bind_with_security_and_limit(pipe_name, &security, max_frame_len)
    }

    /// Binds the first instance of `pipe_name` with a prebuilt
    /// [`PipeSecurity`] descriptor and the default frame limit.
    pub fn bind_with_security(pipe_name: &str, security: &PipeSecurity) -> io::Result<Self> {
        Self::bind_with_security_and_limit(pipe_name, security, MAX_FRAME_LEN)
    }

    /// Like [`PipeServer::bind_with_security`], with a custom maximum frame
    /// body length.
    pub fn bind_with_security_and_limit(
        pipe_name: &str,
        security: &PipeSecurity,
        max_frame_len: u32,
    ) -> io::Result<Self> {
        let path = resolve_pipe_path(pipe_name)?;
        let pending = create_instance(&path, true, Some(security))?;
        Ok(Self {
            path,
            pending,
            max_frame_len,
            security: Some(security.clone()),
        })
    }

    /// Full path of the pipe (`\\.\pipe\<name>`).
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Security descriptor used for every pipe instance, if any.
    pub fn security(&self) -> Option<&PipeSecurity> {
        self.security.as_ref()
    }

    /// Waits for the next client to connect and returns the connected end.
    ///
    /// The next listening instance (created with the same security
    /// descriptor) is created before the connected instance is returned, so
    /// the server can call `accept()` again immediately.
    ///
    /// This method is cancel-safe with respect to Tokio's `NamedPipeServer`:
    /// if the returned future is dropped before a client connects, the
    /// pending instance stays valid and a later `accept()` call can wait on
    /// it again.
    pub async fn accept(&mut self) -> io::Result<PipeConnection> {
        self.pending.connect().await?;
        // Keep a listening instance alive while the connected one is served.
        let next = create_instance(&self.path, false, self.security.as_ref())?;
        let connected = std::mem::replace(&mut self.pending, next);
        Ok(PipeConnection {
            pipe: connected,
            max_frame_len: self.max_frame_len,
        })
    }
}

/// Client end of the helper named pipe.
#[derive(Debug)]
pub struct PipeClient {
    inner: NamedPipeClient,
    max_frame_len: u32,
}

impl PipeClient {
    /// Connects to `pipe_name`, retrying until `connect_timeout` elapses.
    ///
    /// Retries while the pipe does not exist yet (`NotFound`) or all
    /// instances are busy (`ERROR_PIPE_BUSY`). On deadline expiry returns
    /// [`io::ErrorKind::TimedOut`]. Other OS errors (for example access
    /// denied) are returned immediately.
    pub async fn connect(pipe_name: &str, connect_timeout: Duration) -> io::Result<Self> {
        Self::connect_with_limit(pipe_name, connect_timeout, MAX_FRAME_LEN).await
    }

    /// Like [`PipeClient::connect`], with a custom maximum frame body length.
    pub async fn connect_with_limit(
        pipe_name: &str,
        connect_timeout: Duration,
        max_frame_len: u32,
    ) -> io::Result<Self> {
        let path = resolve_pipe_path(pipe_name)?;
        let deadline = Instant::now() + connect_timeout;
        loop {
            match ClientOptions::new().pipe_mode(PipeMode::Byte).open(&path) {
                Ok(pipe) => {
                    return Ok(Self {
                        inner: pipe,
                        max_frame_len,
                    })
                }
                Err(err) if is_retryable_connect_error(&err) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            format!("timed out connecting to {path}: {err}"),
                        ));
                    }
                    sleep(CONNECT_RETRY_INTERVAL.min(deadline - now)).await;
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// Sends one helper-proto frame.
    pub async fn send_frame<T>(&mut self, msg: &T) -> Result<(), FrameError>
    where
        T: Serialize + ?Sized,
    {
        write_frame_with_limit(&mut self.inner, msg, self.max_frame_len).await
    }

    /// Receives one helper-proto frame.
    pub async fn recv_frame<T>(&mut self) -> Result<T, FrameError>
    where
        T: DeserializeOwned,
    {
        read_frame_with_limit(&mut self.inner, self.max_frame_len).await
    }

    /// Maximum frame body length accepted on this connection.
    pub fn max_frame_len(&self) -> u32 {
        self.max_frame_len
    }

    /// Splits the client into independent read and write halves so incoming
    /// `Progress`/`LogChunk`/`Finished` frames can be received while `Ping`
    /// and `Cancel` frames are sent.
    pub fn into_split(self) -> (PipeClientReadHalf, PipeClientWriteHalf) {
        let (reader, writer) = tokio::io::split(self.inner);
        (
            PipeClientReadHalf {
                inner: reader,
                max_frame_len: self.max_frame_len,
            },
            PipeClientWriteHalf {
                inner: writer,
                max_frame_len: self.max_frame_len,
            },
        )
    }
}

fn is_retryable_connect_error(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::NotFound || err.raw_os_error() == Some(ERROR_PIPE_BUSY)
}

/// Read half of a connected helper named pipe (server side), returned by
/// [`PipeConnection::into_split`].
pub struct PipeReadHalf {
    inner: ReadHalf<NamedPipeServer>,
    max_frame_len: u32,
}

impl PipeReadHalf {
    /// Receives one helper-proto frame.
    pub async fn recv_frame<T>(&mut self) -> Result<T, FrameError>
    where
        T: DeserializeOwned,
    {
        read_frame_with_limit(&mut self.inner, self.max_frame_len).await
    }

    /// Receives one helper-proto frame, bounded by `recv_timeout`.
    ///
    /// Returns [`FrameError::Io`] with [`io::ErrorKind::TimedOut`] when no
    /// complete frame arrives in time. A timed-out read leaves the stream
    /// mid-frame, so the caller must close the connection afterwards.
    pub async fn recv_frame_timeout<T>(&mut self, recv_timeout: Duration) -> Result<T, FrameError>
    where
        T: DeserializeOwned,
    {
        match timeout(recv_timeout, self.recv_frame::<T>()).await {
            Ok(result) => result,
            Err(_) => Err(FrameError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "timed out waiting for a frame",
            ))),
        }
    }

    /// Maximum frame body length accepted on this connection.
    pub fn max_frame_len(&self) -> u32 {
        self.max_frame_len
    }
}

/// Write half of a connected helper named pipe (server side), returned by
/// [`PipeConnection::into_split`].
pub struct PipeWriteHalf {
    inner: WriteHalf<NamedPipeServer>,
    max_frame_len: u32,
}

impl PipeWriteHalf {
    /// Sends one helper-proto frame.
    pub async fn send_frame<T>(&mut self, msg: &T) -> Result<(), FrameError>
    where
        T: Serialize + ?Sized,
    {
        write_frame_with_limit(&mut self.inner, msg, self.max_frame_len).await
    }

    /// Maximum frame body length accepted on this connection.
    pub fn max_frame_len(&self) -> u32 {
        self.max_frame_len
    }
}

/// Read half of a connected helper named pipe (client side), returned by
/// [`PipeClient::into_split`].
pub struct PipeClientReadHalf {
    inner: ReadHalf<NamedPipeClient>,
    max_frame_len: u32,
}

impl PipeClientReadHalf {
    /// Receives one helper-proto frame.
    pub async fn recv_frame<T>(&mut self) -> Result<T, FrameError>
    where
        T: DeserializeOwned,
    {
        read_frame_with_limit(&mut self.inner, self.max_frame_len).await
    }

    /// Receives one helper-proto frame, bounded by `recv_timeout`.
    pub async fn recv_frame_timeout<T>(&mut self, recv_timeout: Duration) -> Result<T, FrameError>
    where
        T: DeserializeOwned,
    {
        match timeout(recv_timeout, self.recv_frame::<T>()).await {
            Ok(result) => result,
            Err(_) => Err(FrameError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "timed out waiting for a frame",
            ))),
        }
    }

    /// Maximum frame body length accepted on this connection.
    pub fn max_frame_len(&self) -> u32 {
        self.max_frame_len
    }
}

/// Write half of a connected helper named pipe (client side), returned by
/// [`PipeClient::into_split`].
pub struct PipeClientWriteHalf {
    inner: WriteHalf<NamedPipeClient>,
    max_frame_len: u32,
}

impl PipeClientWriteHalf {
    /// Sends one helper-proto frame.
    pub async fn send_frame<T>(&mut self, msg: &T) -> Result<(), FrameError>
    where
        T: Serialize + ?Sized,
    {
        write_frame_with_limit(&mut self.inner, msg, self.max_frame_len).await
    }

    /// Maximum frame body length accepted on this connection.
    pub fn max_frame_len(&self) -> u32 {
        self.max_frame_len
    }
}

/// A connected pipe endpoint on the server side, returned by
/// [`PipeServer::accept`].
///
/// Frames are read and written with the helper-proto codec. Dropping the
/// connection closes the pipe instance and lets the server accept the next
/// client.
#[derive(Debug)]
pub struct PipeConnection {
    pipe: NamedPipeServer,
    max_frame_len: u32,
}

impl PipeConnection {
    /// Sends one helper-proto frame.
    pub async fn send_frame<T>(&mut self, msg: &T) -> Result<(), FrameError>
    where
        T: Serialize + ?Sized,
    {
        write_frame_with_limit(&mut self.pipe, msg, self.max_frame_len).await
    }

    /// Receives one helper-proto frame.
    pub async fn recv_frame<T>(&mut self) -> Result<T, FrameError>
    where
        T: DeserializeOwned,
    {
        read_frame_with_limit(&mut self.pipe, self.max_frame_len).await
    }

    /// Receives one helper-proto frame, bounded by `recv_timeout`.
    ///
    /// Returns [`FrameError::Io`] with [`io::ErrorKind::TimedOut`] when no
    /// complete frame arrives in time. A timed-out read leaves the stream
    /// mid-frame, so the caller must close the connection afterwards.
    pub async fn recv_frame_timeout<T>(&mut self, recv_timeout: Duration) -> Result<T, FrameError>
    where
        T: DeserializeOwned,
    {
        match timeout(recv_timeout, self.recv_frame::<T>()).await {
            Ok(result) => result,
            Err(_) => Err(FrameError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "timed out waiting for a frame",
            ))),
        }
    }

    /// Maximum frame body length accepted on this connection.
    pub fn max_frame_len(&self) -> u32 {
        self.max_frame_len
    }

    /// Returns the user SID of the connected client.
    ///
    /// Impersonates the client on the current thread
    /// (`ImpersonateNamedPipeClient`), reads `TokenUser` from the thread token
    /// and always reverts via `RevertToSelf`. The client must have written to
    /// the pipe and the server must have read from it first (for example by
    /// receiving the `Hello` frame); otherwise the call fails with a Win32
    /// error (`ERROR_CANNOT_IMPERSONATE`, 1368).
    pub fn client_sid(&self) -> Result<String, SecurityError> {
        impersonate_client_sid(HANDLE(self.pipe.as_raw_handle()))
    }

    /// Returns the process id of the connected client.
    pub fn client_process_id(&self) -> Result<u32, SecurityError> {
        client_process_id(HANDLE(self.pipe.as_raw_handle()))
    }

    /// Splits the connection into independent read and write halves so one
    /// task can keep receiving client frames while another writes progress,
    /// log chunks and terminal messages.
    pub fn into_split(self) -> (PipeReadHalf, PipeWriteHalf) {
        let (reader, writer) = tokio::io::split(self.pipe);
        (
            PipeReadHalf {
                inner: reader,
                max_frame_len: self.max_frame_len,
            },
            PipeWriteHalf {
                inner: writer,
                max_frame_len: self.max_frame_len,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_pipe_path_accepts_short_and_full_names() {
        assert_eq!(
            resolve_pipe_path("win-package-hub-helper").unwrap(),
            r"\\.\pipe\win-package-hub-helper"
        );
        assert_eq!(
            resolve_pipe_path(r"\\.\pipe\win-package-hub-helper").unwrap(),
            r"\\.\pipe\win-package-hub-helper"
        );
        assert_eq!(
            resolve_pipe_path("win-package-hub-test-1234-abcd").unwrap(),
            r"\\.\pipe\win-package-hub-test-1234-abcd"
        );
    }

    #[test]
    fn resolve_pipe_path_rejects_invalid_names() {
        for bad in ["", r"\\.\pipe\", "a\\b", "a/b", "bad\nname", "bad\0name"] {
            let err = resolve_pipe_path(bad).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "input: {bad:?}");
        }
        let too_long = "x".repeat(MAX_PIPE_NAME_LEN + 1);
        let err = resolve_pipe_path(&too_long).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }
}
