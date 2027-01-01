//! Transport-independent handshake logic.
//!
//! The helper generates a 256-bit random nonce, passes it to the elevated
//! process on the command line and validates the first frame (`Hello`)
//! against it. The nonce binds a pipe connection to the specific launch
//! request issued by `win-package-hub.exe`: another local process that connects to the
//! pipe without knowing the nonce is rejected.
//!
//! Rules enforced by [`validate_hello`] (and
//! [`validate_hello_with_winget`]):
//!
//! 1. `hello.protocol` must equal the helper protocol version exactly.
//! 2. `expected_nonce` must be non-empty and `hello.nonce` must match it
//!    byte for byte (compared in constant time to avoid leaking a prefix via
//!    timing).
//! 3. `hello.app_version` must match the helper application version exactly
//!    (`helper_app_version`, i.e. `CARGO_PKG_VERSION` of the helper build).
//!    No prefix or semver-range matching: the protocol and both binaries ship
//!    together, so any difference means a stale/mismatched pair.
//!
//! The nonce check runs before the version check so an unauthenticated peer
//! does not learn which app version the helper expects.

use crate::message::{ClientHello, HelloAck};

/// Number of random bytes in a handshake nonce (256 bits).
pub const NONCE_BYTES: usize = 32;
/// Length of the lowercase hex encoding of a [`NONCE_BYTES`]-byte nonce.
pub const NONCE_HEX_LEN: usize = NONCE_BYTES * 2;

/// Reasons why a `Hello` was rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HandshakeError {
    /// Client and helper speak different protocol versions.
    #[error("protocol version mismatch: client speaks {client}, helper speaks {helper}")]
    ProtocolMismatch { client: u32, helper: u32 },
    /// Client and helper application versions differ.
    #[error("application version mismatch: client {client:?}, helper {helper:?}")]
    VersionMismatch { client: String, helper: String },
    /// The nonce is missing, malformed relative to the expected one, or wrong.
    #[error("handshake nonce does not match the expected nonce")]
    BadNonce,
}

impl HandshakeError {
    /// Stable machine-readable error code used in `ServerMsg::Error`.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ProtocolMismatch { .. } => "protocol_mismatch",
            Self::VersionMismatch { .. } => "version_mismatch",
            Self::BadNonce => "bad_nonce",
        }
    }
}

/// Validates a `Hello` against the helper's expectations and builds the
/// `HelloAck` reply.
///
/// `winget_version` in the returned ack is `None`; use
/// [`validate_hello_with_winget`] when the helper can report the provider
/// version.
pub fn validate_hello(
    hello: &ClientHello,
    expected_nonce: &str,
    helper_protocol: u32,
    helper_app_version: &str,
) -> Result<HelloAck, HandshakeError> {
    validate_hello_with_winget(
        hello,
        expected_nonce,
        helper_protocol,
        helper_app_version,
        None,
    )
}

/// Same as [`validate_hello`], but fills `HelloAck::winget_version` with the
/// provider version known to the helper.
pub fn validate_hello_with_winget(
    hello: &ClientHello,
    expected_nonce: &str,
    helper_protocol: u32,
    helper_app_version: &str,
    winget_version: Option<String>,
) -> Result<HelloAck, HandshakeError> {
    if hello.protocol != helper_protocol {
        return Err(HandshakeError::ProtocolMismatch {
            client: hello.protocol,
            helper: helper_protocol,
        });
    }
    if expected_nonce.is_empty()
        || !constant_time_eq(hello.nonce.as_bytes(), expected_nonce.as_bytes())
    {
        return Err(HandshakeError::BadNonce);
    }
    if hello.app_version != helper_app_version {
        return Err(HandshakeError::VersionMismatch {
            client: hello.app_version.clone(),
            helper: helper_app_version.to_owned(),
        });
    }
    Ok(HelloAck {
        protocol: helper_protocol,
        helper_version: helper_app_version.to_owned(),
        winget_version,
    })
}

/// Generates a fresh 256-bit nonce encoded as 64 lowercase hex characters.
///
/// # Panics
///
/// Panics if the operating system random number generator is unavailable.
/// That is an unrecoverable condition for the handshake security model; use
/// [`try_generate_nonce`] to handle it explicitly.
#[must_use]
pub fn generate_nonce() -> String {
    try_generate_nonce().expect("OS random number generator is unavailable")
}

/// Fallible version of [`generate_nonce`].
pub fn try_generate_nonce() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; NONCE_BYTES];
    getrandom::fill(&mut bytes)?;
    Ok(hex_encode(&bytes))
}

/// Returns `true` when `nonce` is a 64-character ASCII hex string, i.e. the
/// shape produced by [`generate_nonce`]. Both lower- and uppercase hex digits
/// are accepted.
#[must_use]
pub fn is_valid_nonce(nonce: &str) -> bool {
    nonce.len() == NONCE_HEX_LEN && nonce.bytes().all(|b| b.is_ascii_hexdigit())
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

/// Compares two byte slices without early exit on the first differing byte.
/// Length mismatch returns immediately (length is not secret: the nonce is
/// always [`NONCE_HEX_LEN`] characters).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ServerMsg;
    use crate::PROTOCOL_VERSION;

    const APP_VERSION: &str = "0.1.0";
    const NONCE: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    fn hello(protocol: u32, app_version: &str, nonce: &str) -> ClientHello {
        ClientHello {
            protocol,
            app_version: app_version.to_owned(),
            nonce: nonce.to_owned(),
        }
    }

    #[test]
    fn accepts_matching_hello_and_builds_ack() {
        let ack = validate_hello(
            &hello(PROTOCOL_VERSION, APP_VERSION, NONCE),
            NONCE,
            PROTOCOL_VERSION,
            APP_VERSION,
        )
        .unwrap();
        assert_eq!(
            ack,
            HelloAck {
                protocol: PROTOCOL_VERSION,
                helper_version: APP_VERSION.to_owned(),
                winget_version: None,
            }
        );
        // The ack must be sendable as a ServerMsg frame as-is.
        match ServerMsg::HelloAck(ack) {
            ServerMsg::HelloAck(got) => assert_eq!(got.protocol, PROTOCOL_VERSION),
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[test]
    fn ack_can_carry_winget_version() {
        let ack = validate_hello_with_winget(
            &hello(PROTOCOL_VERSION, APP_VERSION, NONCE),
            NONCE,
            PROTOCOL_VERSION,
            APP_VERSION,
            Some("1.9.25200".to_owned()),
        )
        .unwrap();
        assert_eq!(
            ack,
            HelloAck {
                protocol: PROTOCOL_VERSION,
                helper_version: APP_VERSION.to_owned(),
                winget_version: Some("1.9.25200".to_owned()),
            }
        );
    }

    #[test]
    fn rejects_protocol_mismatch() {
        let err = validate_hello(
            &hello(2, APP_VERSION, NONCE),
            NONCE,
            PROTOCOL_VERSION,
            APP_VERSION,
        )
        .unwrap_err();
        assert_eq!(
            err,
            HandshakeError::ProtocolMismatch {
                client: 2,
                helper: PROTOCOL_VERSION,
            }
        );
        assert_eq!(err.code(), "protocol_mismatch");
    }

    #[test]
    fn rejects_version_mismatch_including_prefix_only_match() {
        for client_version in ["0.2.0", "0.1", "0.1.0-rc1", ""] {
            let err = validate_hello(
                &hello(PROTOCOL_VERSION, client_version, NONCE),
                NONCE,
                PROTOCOL_VERSION,
                APP_VERSION,
            )
            .unwrap_err();
            assert_eq!(
                err,
                HandshakeError::VersionMismatch {
                    client: client_version.to_owned(),
                    helper: APP_VERSION.to_owned(),
                }
            );
            assert_eq!(err.code(), "version_mismatch");
        }
    }

    #[test]
    fn rejects_bad_nonce() {
        let wrong = format!("{}00", &NONCE[..NONCE_HEX_LEN - 2]);
        let err = validate_hello(
            &hello(PROTOCOL_VERSION, APP_VERSION, &wrong),
            NONCE,
            PROTOCOL_VERSION,
            APP_VERSION,
        )
        .unwrap_err();
        assert_eq!(err, HandshakeError::BadNonce);
        assert_eq!(err.code(), "bad_nonce");

        let err = validate_hello(
            &hello(PROTOCOL_VERSION, APP_VERSION, ""),
            NONCE,
            PROTOCOL_VERSION,
            APP_VERSION,
        )
        .unwrap_err();
        assert_eq!(err, HandshakeError::BadNonce);
    }

    #[test]
    fn rejects_empty_expected_nonce_even_if_client_sends_empty() {
        let err = validate_hello(
            &hello(PROTOCOL_VERSION, APP_VERSION, ""),
            "",
            PROTOCOL_VERSION,
            APP_VERSION,
        )
        .unwrap_err();
        assert_eq!(err, HandshakeError::BadNonce);
    }

    #[test]
    fn nonce_is_checked_before_version() {
        // An unauthenticated peer with a wrong nonce must not learn whether
        // its app_version would have matched.
        let err = validate_hello(
            &hello(PROTOCOL_VERSION, "9.9.9", "wrong"),
            NONCE,
            PROTOCOL_VERSION,
            APP_VERSION,
        )
        .unwrap_err();
        assert_eq!(err, HandshakeError::BadNonce);
    }

    #[test]
    fn generated_nonce_is_64_lowercase_hex_and_unique() {
        let a = generate_nonce();
        let b = generate_nonce();
        assert_eq!(a.len(), NONCE_HEX_LEN);
        assert!(a
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
        assert!(is_valid_nonce(&a));
        assert_ne!(a, b);
    }

    #[test]
    fn nonce_format_validation() {
        assert!(is_valid_nonce(NONCE));
        assert!(is_valid_nonce(&NONCE.to_uppercase()));
        assert!(!is_valid_nonce(""));
        assert!(!is_valid_nonce(&NONCE[..NONCE_HEX_LEN - 1]));
        assert!(!is_valid_nonce(&format!("{NONCE}0")));
        assert!(!is_valid_nonce(&format!(
            "{}zz",
            &NONCE[..NONCE_HEX_LEN - 2]
        )));
    }

    #[test]
    fn constant_time_eq_matches_equality() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(!constant_time_eq(b"", b"a"));
        assert!(constant_time_eq(b"", b""));
    }
}
