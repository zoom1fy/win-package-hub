//! Named pipe transport for the helper protocol, built on
//! `tokio::net::windows::named_pipe`.
//!
//! # Names
//!
//! Win32 (and therefore Tokio) expects the full pipe path
//! `\\.\pipe\<name>`. [`resolve_pipe_path`] accepts either a short name
//! (`wingui-helper`) or an already prefixed path and returns the full path.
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
//! # Security (T0.4 spike)
//!
//! Pipe instances are created with `CreateNamedPipeW`'s default security
//! descriptor, i.e. the default DACL of the process token (the current user
//! in non-elevated tests, the elevated administrator when launched through
//! UAC). The helper does not yet restrict the pipe to the interactive user +
//! administrators, does not impersonate the client and does not verify the
//! peer's SID/signature. T4.1 will create the pipe through
//! `ServerOptions::create_with_security_attributes_raw` with an explicit
//! `SECURITY_ATTRIBUTES`/DACL and add `ImpersonateNamedPipeClient`; see the
//! `TODO(T4.1)` note in [`PipeServer::bind_with_limit`].

use std::io;
use std::time::Duration;

use helper_proto::{
    read_frame_with_limit, write_frame_with_limit, FrameError, MAX_FRAME_LEN, PIPE_NAME_PREFIX,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, PipeMode, ServerOptions,
};
use tokio::time::{sleep, timeout, Instant};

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
fn create_instance(path: &str, first_instance: bool) -> io::Result<NamedPipeServer> {
    ServerOptions::new()
        .pipe_mode(PipeMode::Byte)
        .reject_remote_clients(true)
        .first_pipe_instance(first_instance)
        .create(path)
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
}

impl PipeServer {
    /// Binds the first instance of `pipe_name` with the default frame limit
    /// [`helper_proto::MAX_FRAME_LEN`].
    ///
    /// Must be called from within a Tokio runtime with I/O enabled.
    pub fn bind(pipe_name: &str) -> io::Result<Self> {
        Self::bind_with_limit(pipe_name, MAX_FRAME_LEN)
    }

    /// Like [`PipeServer::bind`], with a custom maximum frame body length.
    pub fn bind_with_limit(pipe_name: &str, max_frame_len: u32) -> io::Result<Self> {
        let path = resolve_pipe_path(pipe_name)?;
        // TODO(T4.1): replace with `create_with_security_attributes_raw` and an
        // explicit DACL (interactive user / logon SID + Administrators +
        // SYSTEM) and verify `ImpersonateNamedPipeClient` + token SID of the
        // peer. The T0.4 spike deliberately keeps the default DACL so it runs
        // without elevation and without hand-written security descriptors.
        let pending = create_instance(&path, true)?;
        Ok(Self {
            path,
            pending,
            max_frame_len,
        })
    }

    /// Full path of the pipe (`\\.\pipe\<name>`).
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Waits for the next client to connect and returns the connected end.
    ///
    /// The next listening instance is created before the connected instance
    /// is returned, so the server can be accepted again immediately.
    ///
    /// This method is cancel-safe with respect to Tokio's `NamedPipeServer`:
    /// if the returned future is dropped before a client connects, the
    /// pending instance stays valid and a later `accept()` call can wait on
    /// it again.
    pub async fn accept(&mut self) -> io::Result<PipeConnection> {
        self.pending.connect().await?;
        // Keep a listening instance alive while the connected one is served.
        let next = create_instance(&self.path, false)?;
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
}

fn is_retryable_connect_error(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::NotFound || err.raw_os_error() == Some(ERROR_PIPE_BUSY)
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_pipe_path_accepts_short_and_full_names() {
        assert_eq!(
            resolve_pipe_path("wingui-helper").unwrap(),
            r"\\.\pipe\wingui-helper"
        );
        assert_eq!(
            resolve_pipe_path(r"\\.\pipe\wingui-helper").unwrap(),
            r"\\.\pipe\wingui-helper"
        );
        assert_eq!(
            resolve_pipe_path("wingui-test-1234-abcd").unwrap(),
            r"\\.\pipe\wingui-test-1234-abcd"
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
