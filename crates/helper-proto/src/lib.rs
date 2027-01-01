//! Wire protocol of the `win-package-hub-helper` elevated helper (architecture §7).
//!
//! The crate is self-contained: it knows nothing about `wingui-core`, the
//! Windows API or the IPC transport. It provides:
//!
//! - constants shared by client and helper ([`PROTOCOL_VERSION`],
//!   [`MAX_FRAME_LEN`], [`PIPE_NAME_PREFIX`], [`DEFAULT_PIPE_NAME`]);
//! - serde wire DTOs ([`ClientMsg`], [`ServerMsg`], [`OpSpec`], ...);
//! - the length-prefixed JSON frame codec ([`codec`]);
//! - transport-independent handshake validation and nonce generation
//!   ([`handshake`]).
//!
//! # Wire format
//!
//! Every frame is a 4-byte big-endian unsigned length followed by that many
//! bytes of UTF-8 JSON. A frame body never exceeds [`MAX_FRAME_LEN`] bytes.
//! Readers check the announced length against the limit *before* allocating
//! or reading the body, so a malicious peer cannot force a large allocation.
//!
//! Enums are serialized as internally tagged JSON objects with a `"type"` field
//! in `snake_case` (`{"type":"ping"}`, `{"type":"hello","protocol":1,...}`).

pub mod codec;
pub mod handshake;
pub mod message;

pub use codec::{
    read_frame, read_frame_with_limit, write_frame, write_frame_with_limit, FrameError,
};
pub use handshake::{
    generate_nonce, is_valid_nonce, try_generate_nonce, validate_hello, validate_hello_with_winget,
    HandshakeError, NONCE_BYTES, NONCE_HEX_LEN,
};
pub use message::{
    ClientHello, ClientMsg, HelloAck, HelperError, InstallMode, OpOutcome, OpSpec, ProgressEvent,
    Scope, ServerMsg,
};

/// Version of the helper wire protocol spoken by this build.
///
/// Bump it on any incompatible change of the framing or of the message DTOs.
/// Client and helper must agree on it exactly during the handshake.
pub const PROTOCOL_VERSION: u32 = 1;

/// Maximum allowed frame body length in bytes (1 MiB, architecture §7).
pub const MAX_FRAME_LEN: u32 = 1_048_576;

/// Prefix of Windows named pipe paths. `tokio`'s named pipe API expects the
/// full path, including this prefix.
pub const PIPE_NAME_PREFIX: &str = r"\\.\pipe\";

/// Default helper pipe name (without the [`PIPE_NAME_PREFIX`] prefix).
pub const DEFAULT_PIPE_NAME: &str = "win-package-hub-helper";

/// Default helper idle timeout in seconds (10 minutes, architecture §2/§7).
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 600;
